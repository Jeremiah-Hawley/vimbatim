//! Offline OCR with PaddleOCR's PP-OCRv5 English models. One model marks the pixels that belong
//! to text lines, the other reads one line at a time.

use super::page::Bitmap;
use super::text::{column_order, Line, PageText, Source};
use rten::{Model, RunOptions, ThreadPool, ValueOrView};
use rten_tensor::prelude::*;
use rten_tensor::NdTensor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Pixels per point to render a page at for `Ocr::read`. 3 was slower and no more accurate.
const OCR_SCALE: f32 = 2.0;

/// The scale to read a page of this size (in points) at.
pub fn ocr_scale((w, h): (f32, f32)) -> f32 {
    // Some scans claim a point per pixel. Reading those at full scale took 1.8 GB.
    const LONGEST: f32 = 2000.0;
    OCR_SCALE.min(LONGEST / w.max(h))
}

/// Below this a "line" is nearly always a mark in a figure or formula.
const MIN_CONFIDENCE: f32 = 0.5;
/// Height in pixels of the line images the reading model expects.
const LINE_HEIGHT: usize = 48;

pub struct Ocr {
    detect: Model,
    recognize: Model,
    /// Output class `n` is `alphabet[n - 1]`; class 0 is "nothing here".
    alphabet: Vec<String>,
}

/// A text line in pixels. `slope` is its tilt; `cy` is measured at `cx`.
struct LineBox {
    cx: f32,
    cy: f32,
    w: f32,
    h: f32,
    slope: f32,
}

fn workers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(4))
}

fn with_threads(n: usize) -> RunOptions {
    RunOptions::default().with_thread_pool(Some(Arc::new(ThreadPool::with_num_threads(n))))
}

impl Ocr {
    pub fn new() -> Result<Self, String> {
        let load = |bytes| Model::load_static_slice(bytes).map_err(|e| format!("OCR: {e}"));
        let alphabet = include_str!("../../assets/ocr/dict_en.txt").lines();
        Ok(Self {
            detect: load(include_bytes!("../../assets/ocr/det.onnx"))?,
            recognize: load(include_bytes!("../../assets/ocr/rec_en.onnx"))?,
            alphabet: alphabet.chain([" "]).map(String::from).collect(),
        })
    }

    /// Reads a page rendered at `scale` pixels per point.
    pub fn read(&self, bitmap: &Bitmap, scale: f32) -> Result<PageText, String> {
        let boxes = self.find_lines(bitmap)?;
        let next = AtomicUsize::new(0);
        let found: Mutex<Vec<Line>> = Mutex::new(Vec::new());
        let failed: Mutex<Option<String>> = Mutex::new(None);
        std::thread::scope(|scope| {
            for _ in 0..workers().min(boxes.len()) {
                scope.spawn(|| {
                    // On rten's shared pool the workers would queue behind each other.
                    let options = with_threads(1);
                    while let Some(b) = boxes.get(next.fetch_add(1, Ordering::Relaxed)) {
                        match self.read_line(bitmap, b, scale, &options) {
                            Ok(line) => found.lock().unwrap().extend(line),
                            Err(e) => *failed.lock().unwrap() = Some(e),
                        }
                    }
                });
            }
        });
        if let Some(e) = failed.into_inner().unwrap() {
            return Err(e);
        }
        Ok(PageText {
            lines: column_order(found.into_inner().unwrap()),
            source: Source::Ocr,
        })
    }

    fn find_lines(&self, bitmap: &Bitmap) -> Result<Vec<LineBox>, String> {
        // The model works on multiples of 32 pixels.
        let (w, h) = (bitmap.width / 32 * 32, bitmap.height / 32 * 32);
        if w == 0 || h == 0 {
            return Ok(Vec::new());
        }
        let (sx, sy) = (
            bitmap.width as f32 / w as f32,
            bitmap.height as f32 / h as f32,
        );
        let (w, h) = (w as usize, h as usize);
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const STD: [f32; 3] = [0.229, 0.224, 0.225];
        let input = NdTensor::<f32, 4>::from_fn([1, 3, h, w], |[_, c, y, x]| {
            (bitmap.bgr(x as f32 * sx, y as f32 * sy, c) - MEAN[c]) / STD[c]
        });
        let options = with_threads(workers());
        let output = self
            .detect
            .run_one(ValueOrView::from(input.view()), Some(options))
            .map_err(|e| format!("OCR: {e}"))?;
        let prob: NdTensor<f32, 4> = output.try_into().map_err(|e| format!("OCR: {e}"))?;
        let mut boxes = line_boxes(&prob.to_vec(), w, h);
        for b in &mut boxes {
            b.cx *= sx;
            b.w *= sx;
            b.cy *= sy;
            b.h *= sy;
            b.slope *= sy / sx;
        }
        Ok(boxes)
    }

    fn read_line(
        &self,
        bitmap: &Bitmap,
        b: &LineBox,
        scale: f32,
        options: &RunOptions,
    ) -> Result<Option<Line>, String> {
        let zoom = b.h / LINE_HEIGHT as f32;
        let width = ((b.w / zoom).ceil() as usize).clamp(16, 3200);
        let input = NdTensor::<f32, 4>::from_fn([1, 3, LINE_HEIGHT, width], |[_, c, y, x]| {
            let dx = (x as f32 / width as f32 - 0.5) * b.w;
            let dy = (y as f32 - LINE_HEIGHT as f32 / 2.0) * zoom;
            let v = bitmap.bgr(b.cx + dx - dy * b.slope, b.cy + dy + dx * b.slope, c);
            (v - 0.5) / 0.5
        });
        let output = self
            .recognize
            .run_one(ValueOrView::from(input.view()), Some(options.clone()))
            .map_err(|e| format!("OCR: {e}"))?;
        let probs: NdTensor<f32, 3> = output.try_into().map_err(|e| format!("OCR: {e}"))?;
        let classes = probs.shape()[2];
        let (text, edges, confidence) = ctc_decode(&probs.to_vec(), classes, &self.alphabet);
        if confidence < MIN_CONFIDENCE || text.trim().is_empty() {
            return Ok(None);
        }
        let left = b.cx - b.w / 2.0;
        // The box has room around the letters.
        let half = b.h * 0.4;
        Ok(Some(Line {
            text,
            edges: edges.iter().map(|e| (left + e * b.w) / scale).collect(),
            y0: (b.cy - half) / scale,
            y1: (b.cy + half) / scale,
            confidence,
        }))
    }
}

impl Bitmap {
    /// Channel `c` (blue, green, red) between pixels, 0..1. Points outside take the edge colour.
    fn bgr(&self, x: f32, y: f32, c: usize) -> f32 {
        let (w, h) = (self.width as usize, self.height as usize);
        let x = x.clamp(0.0, (w - 1) as f32);
        let y = y.clamp(0.0, (h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize| self.rgba[(y * w + x) * 4 + 2 - c] as f32 / 255.0;
        let top = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
        let bottom = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
        top * (1.0 - fy) + bottom * fy
    }
}

/// Boxes around the connected areas the detection model marked as text. The model marks a
/// shrunken core of each line, so boxes are grown back, by PaddleOCR's own rule.
fn line_boxes(prob: &[f32], w: usize, h: usize) -> Vec<LineBox> {
    const TEXT: f32 = 0.3;
    let mut seen: Vec<bool> = prob.iter().map(|p| *p < TEXT).collect();
    let mut boxes = Vec::new();
    for start in 0..w * h {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut area = vec![start];
        let mut i = 0;
        while let Some(&at) = area.get(i) {
            i += 1;
            let x = at % w;
            let near = [
                (x > 0).then(|| at - 1),
                (x + 1 < w).then_some(at + 1),
                at.checked_sub(w),
                (at + w < w * h).then_some(at + w),
            ];
            for n in near.into_iter().flatten() {
                if !std::mem::replace(&mut seen[n], true) {
                    area.push(n);
                }
            }
        }
        let n = area.len() as f32;
        let mean = area.iter().map(|&at| prob[at]).sum::<f32>() / n;
        if n < 12.0 || mean < 0.5 {
            continue;
        }
        let points = || area.iter().map(|&at| ((at % w) as f32, (at / w) as f32));
        let range = |values: &mut dyn Iterator<Item = f32>| {
            values.fold((f32::MAX, f32::MIN), |r, v| (r.0.min(v), r.1.max(v)))
        };
        let (x0, x1) = range(&mut points().map(|p| p.0));
        let width = x1 - x0 + 1.0;
        let slope = if width > 60.0 {
            let mx = points().map(|p| p.0).sum::<f32>() / n;
            let my = points().map(|p| p.1).sum::<f32>() / n;
            let xy = points().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f32>();
            let xx = points().map(|p| (p.0 - mx).powi(2)).sum::<f32>();
            (xy / xx.max(1.0)).clamp(-0.2, 0.2)
        } else {
            0.0
        };
        // Extent across the line, with its tilt taken out.
        let (y0, y1) = range(&mut points().map(|p| p.1 - slope * p.0));
        let height = y1 - y0 + 1.0;
        if height < 3.0 {
            continue;
        }
        let grow = 1.5 * width * height / (2.0 * (width + height));
        let cx = (x0 + x1) / 2.0;
        boxes.push(LineBox {
            cx,
            cy: (y0 + y1) / 2.0 + slope * cx,
            w: width + 2.0 * grow,
            h: height + 2.0 * grow,
            slope,
        });
    }
    boxes
}

/// Reads the model's output, one row of class probabilities per step along the line: repeats of
/// a class are one char, and class 0 separates real double letters. Returns the text, its char
/// edges as shares of the line's width, and the mean probability.
fn ctc_decode(probs: &[f32], classes: usize, alphabet: &[String]) -> (String, Vec<f32>, f32) {
    let steps = probs.len() / classes;
    let mut text = String::new();
    let mut centers = Vec::new();
    let mut total = 0.0;
    let mut last = 0;
    for (step, row) in probs.chunks_exact(classes).enumerate() {
        let (class, p) = row
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap_or((0, &0.0));
        if class != 0 && class != last {
            // Every entry is a single char, so chars and centers stay in step.
            if let Some(c) = alphabet.get(class - 1).and_then(|s| s.chars().next()) {
                text.push(c);
                centers.push((step as f32 + 0.5) / steps as f32);
                total += p;
            }
        }
        last = class;
    }
    let n = centers.len();
    if n == 0 {
        return (text, vec![0.0, 1.0], 0.0);
    }
    let half = if n > 1 {
        (centers[n - 1] - centers[0]) / (n - 1) as f32 / 2.0
    } else {
        0.5 / steps as f32
    };
    let mut edges = vec![(centers[0] - half).max(0.0)];
    edges.extend(centers.windows(2).map(|w| (w[0] + w[1]) / 2.0));
    edges.push((centers[n - 1] + half).min(1.0));
    (text, edges, total / n as f32)
}

#[cfg(test)]
#[path = "ocr_tests.rs"]
mod tests;
