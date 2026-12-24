use super::*;
use crate::pdf::page::tests::{hello, pdf, FONT};

/// Adds the cross-reference table that `pdf` leaves out: only files with one can be edited.
pub(crate) fn whole(bytes: Vec<u8>) -> Vec<u8> {
    let text = String::from_utf8(bytes).unwrap();
    let (body, trailer) = text.split_once("trailer<<").unwrap();
    let mut at: Vec<(usize, usize)> = body
        .match_indices(" 0 obj")
        .map(|(i, _)| {
            let start = body[..i].rfind('\n').unwrap() + 1;
            (body[start..i].trim().parse().unwrap(), start)
        })
        .collect();
    at.sort();
    let size = at.len() + 1;
    let mut out = format!("{body}xref\n0 {size}\n0000000000 65535 f \n");
    for (_, offset) in at {
        out += &format!("{offset:010} 00000 n \n");
    }
    out += &format!(
        "trailer<</Size {size}{trailer}startxref\n{}\n%%EOF\n",
        body.len()
    );
    out.into_bytes()
}

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

fn editor(name: &str, bytes: &[u8]) -> (Temp, Editor) {
    let path =
        std::env::temp_dir().join(format!("vimbatim-marks-{}-{name}.pdf", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let editor = Editor::new(path.clone(), disk_stamp(&path));
    (Temp(path), editor)
}

fn marks_of(temp: &Temp) -> Vec<Mark> {
    read(&PdfFile::open(&temp.0).unwrap())
}

/// The strip over columns `from..to` of the first line.
fn strip(bytes: &[u8], from: usize, to: usize) -> (usize, Quad) {
    let text = PdfFile::from_bytes(bytes.to_vec())
        .unwrap()
        .extract(0)
        .unwrap()
        .text;
    let l = &text.lines[0];
    (0, [l.edges[from], l.y0, l.edges[to], l.y1])
}

fn yellow() -> Paint {
    Paint::Highlight("yellow".into())
}

fn paint(paint: Paint, on: bool, strip: (usize, Quad)) -> Edit {
    let strips = vec![strip];
    Edit::Paint { paint, on, strips }
}

fn runs(bytes: &[u8]) -> Vec<(String, bool, String)> {
    let file = PdfFile::from_bytes(bytes.to_vec()).unwrap();
    let texts: Vec<_> = (0..file.page_sizes().len())
        .map(|p| Some(Arc::new(file.extract(p).unwrap().text)))
        .collect();
    let at = |page, col| Pos { page, line: 0, col };
    let last = texts.len() - 1;
    let (text, runs) = formatted_text(&texts, &read(&file), at(0, 0), at(last, usize::MAX));
    assert!(runs.is_empty() || runs.iter().map(|r| r.text.as_str()).collect::<String>() == text);
    let runs = runs.into_iter();
    runs.map(|r| (r.text, r.underline, r.highlight_color))
        .collect()
}

fn run(text: &str, underline: bool, color: &str) -> (String, bool, String) {
    (text.into(), underline, color.into())
}

/// The pixel at a point of the first page.
fn pixel(bytes: &[u8], x: f32, y: f32) -> [u8; 3] {
    let b = PdfFile::from_bytes(bytes.to_vec())
        .unwrap()
        .render(0, 2.0)
        .unwrap();
    let i = ((y * 2.0) as usize * b.width as usize + (x * 2.0) as usize) * 4;
    [b.rgba[i], b.rgba[i + 1], b.rgba[i + 2]]
}

#[test]
fn a_highlight_is_appended_drawn_and_copied() {
    let source = whole(hello(0));
    let (temp, mut e) = editor("paint", &source);
    let world = strip(&source, 6, 11);
    let done = e.apply(&paint(yellow(), true, world)).unwrap().unwrap();
    let saved = std::fs::read(&temp.0).unwrap();
    assert!(saved.starts_with(&source));
    assert_eq!(done.marks, marks_of(&temp));
    assert_eq!(done.marks[0].kind, Kind::Paint(yellow()));
    let q = done.marks[0].quads[0];
    assert!(
        q.iter().zip(world.1).all(|(a, b)| (a - b).abs() < 0.1),
        "{q:?} {world:?}"
    );
    // Just above the letters.
    assert_eq!(pixel(&saved, q[0] + 2.0, q[1] + 0.8), [0xff, 0xd7, 0]);
    assert_eq!(
        runs(&saved),
        [run("Hello ", false, ""), run("world", false, "yellow")]
    );
    // OCR must not see it.
    let clean = |b: &[u8]| {
        let file = PdfFile::from_bytes(b.to_vec()).unwrap();
        file.render_unmarked(0, 1.0).unwrap().rgba
    };
    assert_eq!(clean(&saved), clean(&source));
}

#[test]
fn rotated_and_cropped_pages_are_marked_in_the_right_place() {
    for extra in [
        "/Rotate 90",
        "/Rotate 180",
        "/Rotate 270",
        "/CropBox[20 30 280 260]",
    ] {
        let source = String::from_utf8(hello(0)).unwrap();
        let source = source.replace("/Contents", &format!("{extra}/Contents"));
        let source = whole(source.into_bytes());
        let (temp, mut e) = editor("turned", &source);
        let quad = [50.0, 60.0, 90.0, 80.0];
        let done = e.apply(&paint(yellow(), true, (0, quad))).unwrap().unwrap();
        let back = done.marks[0].quads[0];
        assert!(
            back.iter().zip(quad).all(|(a, b)| (a - b).abs() < 0.1),
            "{extra} {back:?}"
        );
        let saved = std::fs::read(&temp.0).unwrap();
        assert_eq!(pixel(&saved, 52.0, 62.0), [0xff, 0xd7, 0], "{extra}");
        assert_eq!(pixel(&saved, 47.0, 62.0), [0xff; 3], "{extra}");
    }
}

#[test]
fn marks_combine_split_and_change_colour() {
    let source = whole(hello(0));
    let (temp, mut e) = editor("combine", &source);
    let mut apply = |edit| e.apply(&edit).unwrap().unwrap().marks.len();
    apply(paint(yellow(), true, strip(&source, 0, 11)));
    apply(paint(Paint::Underline, true, strip(&source, 0, 5)));
    let green = Paint::Highlight("green".into());
    apply(paint(green, true, strip(&source, 2, 5)));
    let saved = std::fs::read(&temp.0).unwrap();
    assert_eq!(
        runs(&saved),
        [
            run("He", true, "yellow"),
            run("llo", true, "green"),
            run(" world", false, "yellow")
        ]
    );
    apply(paint(yellow(), false, strip(&source, 6, 8)));
    apply(paint(Paint::Underline, false, strip(&source, 0, 11)));
    let saved = std::fs::read(&temp.0).unwrap();
    assert_eq!(
        runs(&saved),
        [
            run("He", false, "yellow"),
            run("llo", false, "green"),
            run(" ", false, "yellow"),
            run("wo", false, ""),
            run("rld", false, "yellow"),
        ]
    );
}

#[test]
fn covered_needs_the_whole_selection_in_that_colour() {
    let source = whole(hello(0));
    let (_temp, mut e) = editor("covered", &source);
    let marks = e
        .apply(&paint(yellow(), true, strip(&source, 0, 5)))
        .unwrap()
        .unwrap()
        .marks;
    let part = [strip(&source, 1, 4)];
    assert!(covered(&marks, &yellow(), &part));
    assert!(!covered(&marks, &yellow(), &[strip(&source, 1, 8)]));
    assert!(!covered(&marks, &Paint::Highlight("green".into()), &part));
    assert!(!covered(&marks, &Paint::Underline, &part));
}

#[test]
fn undo_restores_the_exact_file_and_redo_repeats() {
    let source = whole(hello(0));
    let (temp, mut e) = editor("undo", &source);
    assert!(e.apply(&Edit::Undo).unwrap().is_none());
    e.apply(&paint(yellow(), true, strip(&source, 0, 5)))
        .unwrap();
    let one = std::fs::read(&temp.0).unwrap();
    e.apply(&paint(Paint::Underline, true, strip(&source, 0, 5)))
        .unwrap();
    let two = std::fs::read(&temp.0).unwrap();
    let mut after = |edit: Edit| {
        e.apply(&edit).unwrap();
        std::fs::read(&temp.0).unwrap()
    };
    assert_eq!(after(Edit::Undo), one);
    assert_eq!(after(Edit::Undo), source);
    assert_eq!(after(Edit::Redo), one);
    assert_eq!(after(Edit::Redo), two);
    assert_eq!(after(Edit::Undo), one);
    after(Edit::Remove(marks_of(&temp)[0].id));
    assert!(marks_of(&temp).is_empty());
    assert!(e.apply(&Edit::Redo).unwrap().is_none());
}

/// Two pages saying "Hello world", as one file.
fn two_pages() -> Vec<u8> {
    let page = "6 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 300]/Rotate 90/Contents 4 0 R\
                /Resources<</Font<</F 5 0 R>>>>>>endobj\n";
    let content = "BT /F 24 Tf 40 200 Td (Hello world) Tj ET";
    let bytes = pdf(content, "/Font<</F 5 0 R>>", &format!("{FONT}{page}"));
    let text = String::from_utf8(bytes).unwrap();
    whole(
        text.replace("/Kids[3 0 R]/Count 1", "/Kids[3 0 R 6 0 R]/Count 2")
            .into_bytes(),
    )
}

#[test]
fn sections_span_pages_and_can_be_renamed_and_removed() {
    let (temp, mut e) = editor("section", &two_pages());
    let start = Spot {
        page: 0,
        x: 40.0,
        y: 95.0,
    };
    let end = Spot {
        page: 1,
        x: 120.0,
        y: 60.0,
    };
    let name = "Čapek – (warming)\\".to_string();
    e.apply(&Edit::AddSection {
        name: name.clone(),
        start,
        end,
    })
    .unwrap();
    let check = |wanted: &str| {
        let marks = marks_of(&temp);
        let Kind::Section {
            name,
            start: a,
            end: b,
        } = &marks[0].kind
        else {
            panic!("{marks:?}");
        };
        assert_eq!(name, wanted);
        assert_eq!((a.page, b.page), (0, 1));
        for (got, want) in [(a, &start), (b, &end)] {
            assert!(
                (got.x - want.x).abs() < 0.1 && (got.y - want.y).abs() < 0.1,
                "{got:?}"
            );
        }
        marks[0].id
    };
    let id = check(&name);
    e.apply(&Edit::Rename(id, "Impact".into())).unwrap();
    assert_eq!(check("Impact"), id);
    e.apply(&Edit::Remove(id)).unwrap();
    assert!(marks_of(&temp).is_empty());
}

#[test]
fn other_programs_marks_are_read_and_kept() {
    // The list is an object of its own, holds a link, and the highlight has no drawing.
    let source = String::from_utf8(hello(0)).unwrap();
    let source = source
        .replace("/Contents", "/Annots 6 0 R/Contents")
        .replace(
            "trailer",
            "6 0 obj[7 0 R 8 0 R]endobj\n\
         7 0 obj<</Type/Annot/Subtype/Link/Rect[0 0 9 9]>>endobj\n\
         8 0 obj<</Type/Annot/Subtype/Highlight/Rect[40 190 100 220]/C[1 1 0]/Contents(keep me)\
         /QuadPoints[40 220 100 220 40 195 100 195]>>endobj\ntrailer",
        );
    let source = whole(source.into_bytes());
    let (temp, mut e) = editor("foreign", &source);
    let marks = marks_of(&temp);
    assert_eq!(marks.len(), 1);
    assert_eq!(
        (marks[0].id, &marks[0].kind, marks[0].undrawn),
        ((8, 0), &Kind::Paint(yellow()), true)
    );
    e.apply(&paint(Paint::Underline, true, strip(&source, 0, 11)))
        .unwrap();
    e.apply(&paint(yellow(), false, strip(&source, 0, 2)))
        .unwrap();
    assert_eq!(marks_of(&temp).len(), 2);
    let doc = Document::load(&temp.0).unwrap();
    let page = doc.get_dictionary((3, 0)).unwrap();
    assert_eq!(page.get(b"Annots").unwrap().as_array().unwrap().len(), 3);
    let old = doc.get_dictionary((8, 0)).unwrap();
    assert_eq!(old.get(b"Contents").unwrap().as_str().unwrap(), b"keep me");
}

#[test]
fn files_that_cannot_be_marked_are_left_alone() {
    let source = whole(hello(0));
    let text = String::from_utf8(hello(0)).unwrap();
    let signed = text.replace("/Type/Catalog", "/Type/Catalog/AcroForm<</SigFlags 3>>");
    let signed = whole(signed.into_bytes());
    let nested = whole(pdf("", &format!("/A {}", "[".repeat(100_000)), ""));
    let mut cut = source.clone();
    cut.truncate(source.len() - 60);
    let why = |e: Refused| match e {
        Refused::Because(why) => why,
        Refused::Changed => "changed".into(),
    };
    for (name, bytes, reason) in [
        ("signed", signed, "signed"),
        ("no table", hello(0), "damaged"),
        ("cut short", cut, "damaged"),
        ("nested", nested, "no pages"),
    ] {
        let (temp, mut e) = editor(name, &bytes);
        let edit = paint(yellow(), true, (0, [10.0, 10.0, 50.0, 20.0]));
        let got = why(e.apply(&edit).err().expect(name));
        assert!(got.contains(reason), "{name}: {got}");
        assert!(std::fs::read(&temp.0).unwrap() == bytes, "{name}");
    }

    let (temp, mut e) = editor("changed", &source);
    std::fs::write(&temp.0, two_pages()).unwrap();
    let edit = paint(yellow(), true, strip(&source, 0, 5));
    assert_eq!(e.apply(&edit).err(), Some(Refused::Changed));
    assert_eq!(std::fs::read(&temp.0).unwrap(), two_pages());

    let (temp, mut e) = editor("readonly", &source);
    let mut rights = std::fs::metadata(&temp.0).unwrap().permissions();
    rights.set_readonly(true);
    std::fs::set_permissions(&temp.0, rights).unwrap();
    assert!(why(e.apply(&edit).err().unwrap()).contains("read-only"));
    assert_eq!(std::fs::read(&temp.0).unwrap(), source);
}

#[test]
fn many_marks_stay_quick() {
    let source = whole(hello(0));
    let (temp, mut e) = editor("many", &source);
    let start = std::time::Instant::now();
    for i in 0..120 {
        let x = 10.0 + (i % 25) as f32 * 10.0;
        let y = 10.0 + (i / 25) as f32 * 20.0;
        e.apply(&paint(yellow(), true, (0, [x, y, x + 6.0, y + 10.0])))
            .unwrap();
    }
    assert_eq!(marks_of(&temp).len(), 120);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}
