use super::*;
use crate::pdf::page::{tests::hello, PdfFile};

#[test]
fn reads_a_rendered_page() {
    let bitmap = PdfFile::from_bytes(hello(0))
        .unwrap()
        .render(0, OCR_SCALE)
        .unwrap();
    let page = Ocr::new().unwrap().read(&bitmap, OCR_SCALE).unwrap();
    assert!(page.source == Source::Ocr);
    assert_eq!(page.lines.len(), 1);
    let l = &page.lines[0];
    assert_eq!(l.text, "Hello world");
    assert!(l.confidence > 0.9, "{}", l.confidence);
    assert_eq!(l.edges.len(), l.text.chars().count() + 1);
    assert!(l.edges.windows(2).all(|w| w[0] <= w[1]), "{:?}", l.edges);
    // Drawn from x = 40 with its baseline 100pt from the top.
    assert!((l.edges[0] - 40.0).abs() < 6.0, "{:?}", l.edges);
    assert!(l.y0 > 70.0 && l.y0 < 95.0 && l.y1 > 95.0 && l.y1 < 115.0);
}

#[test]
fn huge_pages_are_read_at_a_lower_scale() {
    assert_eq!(ocr_scale((612.0, 792.0)), OCR_SCALE);
    // A scan whose page is as many points as it has pixels.
    assert!(3300.0 * ocr_scale((2550.0, 3300.0)) <= 2000.5);
}

#[test]
fn blank_page_has_no_lines() {
    let blank = Bitmap {
        width: 200,
        height: 100,
        rgba: vec![255; 200 * 100 * 4],
    };
    let ocr = Ocr::new().unwrap();
    assert!(ocr.read(&blank, 1.0).unwrap().lines.is_empty());
    let tiny = Bitmap {
        width: 1,
        height: 1,
        rgba: vec![255; 4],
    };
    assert!(ocr.read(&tiny, 1.0).unwrap().lines.is_empty());
}

#[test]
fn ctc_drops_blanks_and_repeats() {
    let alphabet = ["a".to_string(), "b".to_string()];
    let mut probs = Vec::new();
    for class in [1usize, 1, 0, 1, 2] {
        let mut row = [0.05f32; 3];
        row[class] = 0.9;
        probs.extend(row);
    }
    let (text, edges, confidence) = ctc_decode(&probs, 3, &alphabet);
    assert_eq!(text, "aab");
    assert_eq!(edges.len(), 4);
    assert!(edges.windows(2).all(|w| w[0] < w[1]) && edges[0] >= 0.0 && edges[3] <= 1.0);
    assert!((confidence - 0.9).abs() < 1e-5);
    assert_eq!(ctc_decode(&[0.9, 0.05, 0.05], 3, &alphabet).0, "");
}

#[test]
fn line_boxes_follow_a_tilt() {
    let (w, h) = (400usize, 60usize);
    let mut prob = vec![0.0f32; w * h];
    for x in 20..380 {
        let top = 20 + (0.02 * x as f32) as usize;
        for y in top..top + 8 {
            prob[y * w + x] = 0.9;
        }
    }
    let boxes = line_boxes(&prob, w, h);
    assert_eq!(boxes.len(), 1);
    assert!((boxes[0].slope - 0.02).abs() < 0.005, "{}", boxes[0].slope);
}

#[test]
fn alphabet_matches_the_model() {
    let ocr = Ocr::new().unwrap();
    // Blank is class 0 and not in the alphabet; space is the last entry.
    assert_eq!(ocr.alphabet.len() + 1, 438);
    assert_eq!(ocr.alphabet.last().unwrap(), " ");
}
