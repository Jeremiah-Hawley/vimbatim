//! Highlights, underlines and cut sections, kept inside the PDF as standard annotations.
//!
//! Edits are appended to the file ("incremental update"): nothing already in it changes, so
//! undoing an edit is cutting its bytes off again. Positions are points from the page's top-left
//! corner, as in `text`.

use super::page::{guard, PdfFile};
use super::text::{selected_styled, Line, PageText, Pos};
use crate::document::Run;
use crate::docx_parser::WORD_HIGHLIGHT_NAMES;
use crate::editor::color::highlight_color_hex;
use crate::file_safety::{disk_stamp, DiskStamp};
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_syntax::object::{
    Array, Dict, MaybeRef, Name, Number, Object as Read, String as Text,
};
use hayro::kurbo::{Affine, Point};
use lopdf::{dictionary, Dictionary, Document, IncrementalDocument, Object, Stream};
use std::path::PathBuf;
use std::sync::Arc;

/// An object in the file: number and generation.
pub type Id = (u32, u16);

/// `[x0, y0, x1, y1]`
pub type Quad = [f32; 4];

/// Our own entry on a section's annotation. Other viewers show the annotation as a note.
const SECTION_KEY: &str = "VimbatimSection";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub page: usize,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    /// A highlight colour as `Run` has it: Word's name, or six hex digits.
    Highlight(String),
    Underline,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Paint(Paint),
    Section {
        name: String,
        start: Spot,
        end: Spot,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub id: Id,
    pub page: usize,
    pub kind: Kind,
    /// Empty for a section.
    pub quads: Vec<Quad>,
    /// Some viewers leave drawing the mark to the reader.
    pub undrawn: bool,
}

#[derive(Clone, Debug)]
pub enum Edit {
    /// Marks the strips, or clears that kind of mark from them.
    Paint {
        paint: Paint,
        on: bool,
        strips: Vec<(usize, Quad)>,
    },
    AddSection {
        name: String,
        start: Spot,
        end: Spot,
    },
    Rename(Id, String),
    Remove(Id),
    Undo,
    Redo,
}

// ── Reading ──

/// Each page's object, and the way from its own coordinates to ours.
fn frames(file: &PdfFile) -> Vec<(Option<Id>, Affine)> {
    let pages = file.0.pages().iter();
    pages
        .map(|p| {
            let id = p.raw().obj_id();
            let id = id.and_then(|i| Some((i.obj_number, u16::try_from(i.gen_number).ok()?)));
            (id, p.initial_transform(true).to_kurbo())
        })
        .collect()
}

fn numbers(d: &Dict, key: &str) -> Vec<f64> {
    let array = d.get::<Array>(key);
    let list = array.iter().flat_map(|a| a.filter_iter::<Number>());
    list.map(|n| n.as_f64()).collect()
}

fn utf(bytes: &[u8]) -> String {
    match bytes.strip_prefix(b"\xfe\xff") {
        Some(wide) => {
            let units = wide
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]));
            String::from_utf16_lossy(&units.collect::<Vec<_>>())
        }
        None => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// The colour as `Run` has it: marks made here get their exact name back.
fn color_name(c: &[f64]) -> String {
    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let hex = match *c {
        [r, g, b] => byte(r) << 16 | byte(g) << 8 | byte(b),
        [gray] => byte(gray) * 0x010101,
        _ => return "yellow".into(),
    };
    let known = |n: &&&str| highlight_color_hex(n) == hex;
    match WORD_HIGHLIGHT_NAMES.iter().find(known) {
        Some(name) => name.to_string(),
        None if hex == 0xffff00 => "yellow".into(),
        None => format!("{hex:06x}"),
    }
}

fn read_mark(d: &Dict, id: Id, page: usize, to_screen: Affine) -> Option<Mark> {
    let kind = d.get::<Name>("Subtype")?;
    let kind = match kind.as_str() {
        "Highlight" => Kind::Paint(Paint::Highlight(color_name(&numbers(d, "C")))),
        "Underline" => Kind::Paint(Paint::Underline),
        "Text" => {
            let &[x0, y0, pages, x1, y1] = numbers(d, SECTION_KEY).as_slice() else {
                return None;
            };
            let name = d.get::<Text>("Contents");
            let (a, b) = (to_screen * Point::new(x0, y0), Point::new(x1, y1));
            Kind::Section {
                name: name.map(|n| utf(n.as_bytes())).unwrap_or_default(),
                start: Spot {
                    page,
                    x: a.x as f32,
                    y: a.y as f32,
                },
                // Still in its own page's coordinates: see `marks`.
                end: Spot {
                    page: page + pages.clamp(0.0, 1e6) as usize,
                    x: b.x as f32,
                    y: b.y as f32,
                },
            }
        }
        _ => return None,
    };
    let quads = numbers(d, "QuadPoints");
    let quads = quads.chunks_exact(8).map(|q| {
        let mut out = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in q.chunks_exact(2) {
            let p = to_screen * Point::new(p[0], p[1]);
            let (x, y) = (p.x as f32, p.y as f32);
            out = [out[0].min(x), out[1].min(y), out[2].max(x), out[3].max(y)];
        }
        out
    });
    Some(Mark {
        id,
        page,
        kind,
        quads: quads.collect(),
        undrawn: !d.contains_key("AP"),
    })
}

/// Every highlight, underline and cut section, page by page; other programs' too.
pub fn read(file: &PdfFile) -> Vec<Mark> {
    let find = || {
        let frames = frames(file);
        let mut out = Vec::new();
        for (n, page) in file.0.pages().iter().enumerate() {
            let Some(annots) = page.raw().get::<Array>("Annots") else {
                continue;
            };
            for item in annots.raw_iter() {
                // One written straight into the list has no number to edit it by.
                let MaybeRef::<Read>::Ref(r) = item else {
                    continue;
                };
                let Ok(gen) = u16::try_from(r.gen_number) else {
                    continue;
                };
                let Some(dict) = file.0.xref().get::<Dict>(r.into()) else {
                    continue;
                };
                let id = (r.obj_number, gen);
                let Some(mut mark) = read_mark(&dict, id, n, frames[n].1) else {
                    continue;
                };
                if let Kind::Section { end, .. } = &mut mark.kind {
                    // The rest of the section's pages may have been taken out since.
                    let Some((_, to_screen)) = frames.get(end.page) else {
                        continue;
                    };
                    let p = *to_screen * Point::new(end.x.into(), end.y.into());
                    (end.x, end.y) = (p.x as f32, p.y as f32);
                }
                out.push(mark);
            }
        }
        Ok(out)
    };
    guard(find).unwrap_or_default()
}

// ── Marks and text ──

/// What is left of `quad` once the parts of its line under `cuts` are taken out.
fn subtract(quad: Quad, cuts: &[Quad]) -> Vec<Quad> {
    let mut left = vec![quad];
    for c in cuts {
        let middle = (c[1] + c[3]) / 2.0;
        let own = (quad[1] + quad[3]) / 2.0;
        let same_line = quad[1] < middle && middle < quad[3] || c[1] < own && own < c[3];
        if !same_line {
            continue;
        }
        left = left
            .into_iter()
            .flat_map(|q| {
                let before = [q[0], q[1], q[2].min(c[0]), q[3]];
                let after = [q[0].max(c[2]), q[1], q[2], q[3]];
                [before, after]
            })
            // Narrower than any letter.
            .filter(|q| q[2] - q[0] > 0.5)
            .collect();
    }
    left
}

/// Whether all of `strips` already carry this mark.
pub fn covered(marks: &[Mark], paint: &Paint, strips: &[(usize, Quad)]) -> bool {
    strips.iter().all(|(page, strip)| {
        let same = marks
            .iter()
            .filter(|m| m.page == *page && matches!(&m.kind, Kind::Paint(p) if p == paint));
        let quads: Vec<Quad> = same.flat_map(|m| m.quads.iter().copied()).collect();
        subtract(*strip, &quads).is_empty()
    })
}

/// The selection as clean text, with its marks as formatting. No runs when nothing is marked.
pub fn formatted_text(
    texts: &[Option<Arc<PageText>>],
    marks: &[Mark],
    a: Pos,
    b: Pos,
) -> (String, Vec<Run>) {
    let mut known = vec![(false, None)];
    for m in marks {
        if let Kind::Paint(Paint::Highlight(color)) = &m.kind {
            for underline in [false, true] {
                let style = (underline, Some(color.as_str()));
                if !known.contains(&style) {
                    known.push(style);
                }
            }
        }
    }
    known.push((true, None));
    let on_line = |page: usize, line: &Line| -> Vec<usize> {
        let middle = (line.y0 + line.y1) / 2.0;
        let here: Vec<(&Paint, &Quad)> = marks
            .iter()
            .filter(|m| m.page == page)
            .filter_map(|m| match &m.kind {
                Kind::Paint(p) => Some(m.quads.iter().map(move |q| (p, q))),
                Kind::Section { .. } => None,
            })
            .flatten()
            .filter(|(_, q)| q[1] < middle && middle < q[3])
            .collect();
        if here.is_empty() {
            return Vec::new();
        }
        let style = |x: f32| {
            let mut style = (false, None);
            for (paint, _) in here.iter().filter(|(_, q)| q[0] < x && x < q[2]) {
                match paint {
                    Paint::Underline => style.0 = true,
                    Paint::Highlight(color) => style.1 = Some(color.as_str()),
                }
            }
            known.iter().position(|k| *k == style).unwrap_or(0)
        };
        line.edges
            .windows(2)
            .map(|e| style((e[0] + e[1]) / 2.0))
            .collect()
    };
    let (text, styles) = selected_styled(texts, a, b, on_line);
    if styles.iter().all(|s| *s == 0) {
        return (text, Vec::new());
    }
    let mut runs: Vec<(usize, Run)> = Vec::new();
    for (i, c) in text.char_indices() {
        match runs.last_mut() {
            Some((style, run)) if *style == styles[i] => run.text.push(c),
            _ => {
                let (underline, color) = known[styles[i]];
                let run = Run {
                    text: c.into(),
                    underline,
                    highlight: color.is_some(),
                    highlight_color: color.unwrap_or_default().into(),
                    ..Run::default()
                };
                runs.push((styles[i], run));
            }
        }
    }
    (text, runs.into_iter().map(|(_, r)| r).collect())
}

// ── Writing ──

fn corners(q: &Quad, to_pdf: Affine) -> [Point; 4] {
    // Top left, top right, bottom left, bottom right: the order viewers expect in `QuadPoints`.
    let at = |x: f32, y: f32| to_pdf * Point::new(x.into(), y.into());
    [
        at(q[0], q[1]),
        at(q[2], q[1]),
        at(q[0], q[3]),
        at(q[2], q[3]),
    ]
}

fn reals(values: impl IntoIterator<Item = f64>) -> Object {
    Object::Array(values.into_iter().map(|v| Object::Real(v as f32)).collect())
}

/// Gives an annotation its place, and a drawing of its own: not every viewer makes one up.
fn place(doc: &mut Document, d: &mut Dictionary, paint: &Paint, quads: &[Quad], to_pdf: Affine) {
    let shapes: Vec<[Point; 4]> = quads.iter().map(|q| corners(q, to_pdf)).collect();
    let points = || shapes.iter().flatten();
    let low = |f: fn(&Point) -> f64| points().map(f).fold(f64::MAX, f64::min) - 1.0;
    let high = |f: fn(&Point) -> f64| points().map(f).fold(f64::MIN, f64::max) + 1.0;
    let rect = [low(|p| p.x), low(|p| p.y), high(|p| p.x), high(|p| p.y)];
    let mut draw = String::from("/G gs\n");
    let color = match paint {
        Paint::Highlight(name) => {
            let hex = highlight_color_hex(name);
            [16, 8, 0].map(|shift| f64::from(hex >> shift & 0xff) / 255.0)
        }
        Paint::Underline => [0.0; 3],
    };
    let [r, g, b] = color;
    draw += &format!("{r:.4} {g:.4} {b:.4} rg {r:.4} {g:.4} {b:.4} RG\n");
    for (shape, q) in shapes.iter().zip(quads) {
        let [tl, tr, bl, br] = shape.map(|p| format!("{:.3} {:.3}", p.x, p.y));
        match paint {
            Paint::Highlight(_) => draw += &format!("{tl} m {tr} l {br} l {bl} l h f\n"),
            Paint::Underline => {
                let width = (q[3] - q[1]) * 0.06;
                draw += &format!("{width:.3} w {bl} m {br} l S\n");
            }
        }
    }
    let blend = match paint {
        Paint::Highlight(_) => "Multiply",
        Paint::Underline => "Normal",
    };
    let look = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => reals(rect),
            "Resources" => dictionary! {
                "ExtGState" => dictionary! { "G" => dictionary! { "BM" => blend } },
            },
        },
        draw.into_bytes(),
    ));
    d.set("Rect", reals(rect));
    d.set("QuadPoints", reals(points().flat_map(|p| [p.x, p.y])));
    d.set("AP", dictionary! { "N" => look });
}

/// Signing covers the bytes of the file, so adding to it breaks the signature.
fn refusal(doc: &Document) -> Option<&'static str> {
    if doc.is_encrypted() || doc.was_encrypted() {
        return Some("This PDF is locked, so it can't be marked");
    }
    let form = doc.catalog().ok().and_then(|c| c.get(b"AcroForm").ok());
    let form = form.and_then(|f| doc.dereference(f).ok()?.1.as_dict().ok());
    let flags = form.and_then(|f| f.get(b"SigFlags").ok()?.as_i64().ok());
    (flags.unwrap_or(0) & 1 != 0).then_some("This PDF is signed, and marking it would break that")
}

const DAMAGED: &str = "This PDF is damaged or unusual, so it can't be marked";

/// The file's bytes with `edit` appended.
fn append(bytes: &[u8], file: &PdfFile, edit: &Edit) -> Result<Vec<u8>, String> {
    let marks = read(file);
    let frames = frames(file);
    let doc = Document::load_mem(bytes).map_err(|_| DAMAGED)?;
    // lopdf makes up a missing table of contents; what we append would then point at nothing.
    let table = bytes.get(doc.xref_start..).unwrap_or_default();
    if doc.xref_start == 0
        || !table.starts_with(b"xref") && !table.first().is_some_and(u8::is_ascii_digit)
    {
        return Err(DAMAGED.into());
    }
    if let Some(why) = refusal(&doc) {
        return Err(why.into());
    }
    let mut inc = IncrementalDocument::create_from(bytes.to_vec(), doc);
    // Per page, the annotations to take out and to put in.
    let mut lists: Vec<(usize, Vec<Id>, Vec<Id>)> = Vec::new();
    match edit {
        Edit::Paint { paint, on, strips } => {
            let mut pages: Vec<usize> = strips.iter().map(|s| s.0).collect();
            pages.dedup();
            for page in pages {
                let strips: Vec<Quad> =
                    strips.iter().filter(|s| s.0 == page).map(|s| s.1).collect();
                let to_pdf = frames.get(page).ok_or(DAMAGED)?.1.inverse();
                let mut gone = Vec::new();
                for m in marks.iter().filter(|m| m.page == page) {
                    let Kind::Paint(old) = &m.kind else { continue };
                    if std::mem::discriminant(old) != std::mem::discriminant(paint) {
                        continue;
                    }
                    let left: Vec<Quad> =
                        m.quads.iter().flat_map(|q| subtract(*q, &strips)).collect();
                    if left == m.quads {
                        continue;
                    }
                    if left.is_empty() {
                        gone.push(m.id);
                        continue;
                    }
                    let old_dict = inc.get_prev_documents().get_dictionary(m.id);
                    let mut d = old_dict.map_err(|_| DAMAGED)?.clone();
                    place(&mut inc.new_document, &mut d, old, &left, to_pdf);
                    inc.new_document.set_object(m.id, d);
                }
                let mut new = Vec::new();
                if *on {
                    let mut d = dictionary! { "Type" => "Annot", "F" => 4 };
                    let color = match paint {
                        Paint::Highlight(name) => {
                            d.set("Subtype", "Highlight");
                            highlight_color_hex(name)
                        }
                        Paint::Underline => {
                            d.set("Subtype", "Underline");
                            0
                        }
                    };
                    let part = |shift: u32| f64::from(color >> shift & 0xff) / 255.0;
                    d.set("C", reals([part(16), part(8), part(0)]));
                    place(&mut inc.new_document, &mut d, paint, &strips, to_pdf);
                    new.push(inc.new_document.add_object(d));
                }
                lists.push((page, gone, new));
            }
        }
        Edit::AddSection { name, start, end } => {
            let frame = |page: usize| Ok::<_, String>(frames.get(page).ok_or(DAMAGED)?.1.inverse());
            let at = |s: &Spot, frame: Affine| frame * Point::new(s.x.into(), s.y.into());
            let (a, b) = (at(start, frame(start.page)?), at(end, frame(end.page)?));
            let pages = (end.page - start.page) as f64;
            // In the margin, where a note doesn't hide the text.
            let icon = Spot {
                x: (start.x - 24.0).max(2.0),
                ..*start
            };
            let icon = at(&icon, frame(start.page)?);
            let id = inc.new_document.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Text",
                "Name" => "Note",
                "Rect" => reals([icon.x, icon.y - 9.0, icon.x + 18.0, icon.y + 9.0]),
                "C" => reals([0.96, 0.62, 0.04]),
                "F" => 28, // Print, and keep its size and direction.
                "T" => lopdf::text_string("Cut section"),
                "Contents" => lopdf::text_string(name),
                SECTION_KEY => reals([a.x, a.y, pages, b.x, b.y]),
            });
            lists.push((start.page, Vec::new(), vec![id]));
        }
        Edit::Rename(id, name) => {
            let old = inc.get_prev_documents().get_dictionary(*id);
            let mut d = old.map_err(|_| DAMAGED)?.clone();
            d.set("Contents", lopdf::text_string(name));
            inc.new_document.set_object(*id, d);
        }
        Edit::Remove(id) => {
            let mark = marks.iter().find(|m| m.id == *id).ok_or(DAMAGED)?;
            lists.push((mark.page, vec![*id], Vec::new()));
        }
        Edit::Undo | Edit::Redo => {}
    }
    for (page, gone, new) in lists {
        let page = frames[page].0.ok_or(DAMAGED)?;
        let doc = inc.get_prev_documents();
        let old = doc.get_dictionary(page).map_err(|_| DAMAGED)?;
        let mut list = match old.get(b"Annots") {
            Ok(list) => {
                let (_, list) = doc.dereference(list).map_err(|_| DAMAGED)?;
                list.as_array().map_err(|_| DAMAGED)?.clone()
            }
            Err(_) => Vec::new(),
        };
        list.retain(|o| !o.as_reference().is_ok_and(|id| gone.contains(&id)));
        list.extend(new.into_iter().map(Object::Reference));
        let mut d = old.clone();
        d.set("Annots", list);
        inc.new_document.set_object(page, d);
    }
    let mut out = Vec::new();
    inc.save_to(&mut out).map_err(|_| DAMAGED)?;
    // Two readers must agree before the file is replaced.
    let pages = frames.len();
    let reread = Document::load_mem(&out).map(|d| d.get_pages().len());
    let intact = out.starts_with(bytes) && reread.is_ok_and(|n| n == pages);
    match intact {
        true => Ok(out),
        false => Err(DAMAGED.into()),
    }
}

/// One open PDF's edits. Every edit is saved at once.
pub struct Editor {
    path: PathBuf,
    /// The file as we last saw it.
    stamp: Option<DiskStamp>,
    /// Read on the first edit.
    bytes: Option<Arc<Vec<u8>>>,
    /// The file's length before each edit.
    undo: Vec<usize>,
    /// What each undo cut off.
    redo: Vec<Vec<u8>>,
}

#[derive(Debug, PartialEq)]
pub enum Refused {
    /// Another program saved the file: read it again before editing.
    Changed,
    Because(String),
}

impl From<&str> for Refused {
    fn from(why: &str) -> Self {
        Refused::Because(why.into())
    }
}

pub struct Edited {
    pub file: PdfFile,
    pub marks: Vec<Mark>,
    pub stamp: Option<DiskStamp>,
}

impl Editor {
    pub fn new(path: PathBuf, stamp: Option<DiskStamp>) -> Self {
        Self {
            path,
            stamp,
            bytes: None,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// `None` when there is nothing to undo or redo.
    pub fn apply(&mut self, edit: &Edit) -> Result<Option<Edited>, Refused> {
        if self.stamp.is_none() || disk_stamp(&self.path) != self.stamp {
            return Err(Refused::Changed);
        }
        let bytes = match &self.bytes {
            Some(bytes) => bytes.clone(),
            None => Arc::new(std::fs::read(&self.path).map_err(|_| "Couldn't read this PDF")?),
        };
        let next = match edit {
            Edit::Undo => match self.undo.last() {
                Some(len) => bytes[..*len].to_vec(),
                None => return Ok(None),
            },
            Edit::Redo => match self.redo.last() {
                Some(tail) => [&bytes[..], &tail[..]].concat(),
                None => return Ok(None),
            },
            _ => {
                let file = PdfFile::from_shared(bytes.clone()).map_err(Refused::Because)?;
                guard(|| append(&bytes, &file, edit)).map_err(Refused::Because)?
            }
        };
        let next = Arc::new(next);
        let file = PdfFile::from_shared(next.clone()).map_err(Refused::Because)?;
        self.save(&next)?;
        match edit {
            Edit::Undo => {
                self.undo.pop();
                self.redo.push(bytes[next.len()..].to_vec());
            }
            Edit::Redo => {
                self.redo.pop();
                self.undo.push(bytes.len());
            }
            _ => {
                self.undo.push(bytes.len());
                self.redo.clear();
            }
        }
        self.bytes = Some(next);
        self.stamp = disk_stamp(&self.path);
        Ok(Some(Edited {
            marks: read(&file),
            file,
            stamp: self.stamp,
        }))
    }

    /// Replaces the file in one step, so a crash leaves the old one or the new one.
    fn save(&self, bytes: &[u8]) -> Result<(), Refused> {
        const FAILED: &str = "Couldn't save this PDF";
        // A link stays a link.
        let path = self.path.canonicalize().map_err(|_| FAILED)?;
        let rights = std::fs::metadata(&path).map_err(|_| FAILED)?.permissions();
        if rights.readonly() {
            return Err("This PDF is read-only, so it can't be marked".into());
        }
        let temp = path.with_extension(format!("pdf.{}.tmp", std::process::id()));
        let written = std::fs::File::create(&temp)
            .and_then(|mut f| {
                std::io::Write::write_all(&mut f, bytes)?;
                f.sync_all()
            })
            .and_then(|()| std::fs::set_permissions(&temp, rights))
            .and_then(|()| std::fs::rename(&temp, &path));
        written.map_err(|_| {
            let _ = std::fs::remove_file(&temp);
            FAILED.into()
        })
    }
}

#[cfg(test)]
#[path = "marks_tests.rs"]
pub(crate) mod tests;
