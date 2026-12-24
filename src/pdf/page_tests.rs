use super::*;
use std::time::{Duration, Instant};

/// A one-page PDF, 300x300pt. `objects` are whole extra objects, numbered from 5.
pub(crate) fn pdf(content: &str, resources: &str, objects: &str) -> Vec<u8> {
    format!(
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
         2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
         3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 300]/Contents 4 0 R\
         /Resources<<{resources}>>>>endobj\n\
         4 0 obj<</Length {}>>stream\n{content}\nendstream endobj\n{objects}\n\
         trailer<</Root 1 0 R>>\n",
        content.len()
    )
    .into_bytes()
}

pub(crate) const FONT: &str = "5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n";
const IMAGE: &str = "6 0 obj<</Type/XObject/Subtype/Image/Width 1/Height 1/BitsPerComponent 8\
                     /ColorSpace/DeviceGray/Length 1>>stream\nz\nendstream endobj\n";

pub(crate) fn hello(render_mode: u8) -> Vec<u8> {
    let content = format!("BT /F 24 Tf {render_mode} Tr 40 200 Td (Hello world) Tj ET");
    pdf(&content, "/Font<</F 5 0 R>>", FONT)
}

fn open(bytes: Vec<u8>) -> PdfFile {
    PdfFile::from_bytes(bytes).unwrap()
}

fn lines(e: &Extract) -> Vec<&str> {
    e.text.lines.iter().map(|l| l.text.as_str()).collect()
}

#[test]
fn reads_text() {
    let file = open(hello(0));
    assert_eq!(file.page_sizes(), [(300.0, 300.0)]);
    let e = file.extract(0).unwrap();
    assert_eq!(lines(&e), ["Hello world"]);
    assert!(!e.needs_ocr);
    let l = &e.text.lines[0];
    assert!((l.edges[0] - 40.0).abs() < 1.0, "{:?}", l.edges);
    assert!(*l.edges.last().unwrap() > 140.0 && *l.edges.last().unwrap() < 180.0);
    // Baseline is 200 up from the bottom of a 300pt page.
    assert!(l.y0 < 100.0 && l.y1 > 100.0, "{} {}", l.y0, l.y1);
}

#[test]
fn reads_invisible_ocr_layer() {
    let content = "q 300 0 0 300 0 0 cm /I Do Q BT /F 9 Tf 3 Tr 10 200 Td (words) Tj ET";
    let many = content.replace("(words)", &format!("({})", "scanned words ".repeat(40)));
    let res = "/Font<</F 5 0 R>>/XObject<</I 6 0 R>>";
    let e = open(pdf(&many, res, &format!("{FONT}{IMAGE}")))
        .extract(0)
        .unwrap();
    assert!(lines(&e)[0].starts_with("scanned words"));
    assert!(!e.needs_ocr);
    assert_eq!(lines(&open(hello(3)).extract(0).unwrap()), ["Hello world"]);
}

#[test]
fn stamped_scan_needs_ocr() {
    let content = "q 300 0 0 300 0 0 cm /I Do Q BT /F 9 Tf 10 10 Td (Downloaded from JSTOR) Tj ET";
    let res = "/Font<</F 5 0 R>>/XObject<</I 6 0 R>>";
    let objects = format!("{FONT}{IMAGE}");
    assert!(
        open(pdf(content, res, &objects))
            .extract(0)
            .unwrap()
            .needs_ocr
    );
    // The same text beside a small figure is an ordinary page.
    let small = content.replace("300 0 0 300", "90 0 0 90");
    assert!(
        !open(pdf(&small, res, &objects))
            .extract(0)
            .unwrap()
            .needs_ocr
    );
}

#[test]
fn a_scan_stored_in_strips_needs_ocr() {
    let content = "q 300 0 0 150 0 150 cm /I Do Q q 300 0 0 150 0 0 cm /I Do Q\
                   BT /F 9 Tf 10 10 Td (Downloaded from JSTOR) Tj ET";
    let res = "/Font<</F 5 0 R>>/XObject<</I 6 0 R>>";
    let e = open(pdf(content, res, &format!("{FONT}{IMAGE}"))).extract(0);
    assert!(e.unwrap().needs_ocr);
}

/// Some old scans carry a text layer of private codes that only their own font understands.
#[test]
fn meaningless_text_needs_ocr() {
    let font = "5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica/ToUnicode 7 0 R>>endobj\n";
    let map = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
               1 begincodespacerange <00> <FF> endcodespacerange\n\
               1 beginbfrange <41> <5A> <E001> endbfrange\nendcmap end end";
    let map = format!(
        "7 0 obj<</Length {}>>stream\n{map}\nendstream endobj\n",
        map.len()
    );
    let content = "BT /F 12 Tf 10 200 Td (SOME WORDS) Tj ET";
    let e = open(pdf(content, "/Font<</F 5 0 R>>", &format!("{font}{map}")))
        .extract(0)
        .unwrap();
    assert!(lines(&e)[0].starts_with('\u{e013}'), "{:?}", lines(&e));
    assert!(e.needs_ocr);
}

#[test]
fn outlined_text_is_not_doubled() {
    assert_eq!(lines(&open(hello(2)).extract(0).unwrap()), ["Hello world"]);
}

#[test]
fn sideways_text_is_skipped() {
    let content = "BT /F 12 Tf 40 200 Td (body) Tj ET BT /F 12 Tf 0 1 -1 0 20 20 Tm (stamp) Tj ET";
    let e = open(pdf(content, "/Font<</F 5 0 R>>", FONT))
        .extract(0)
        .unwrap();
    assert_eq!(lines(&e), ["body"]);
}

#[test]
fn unreadable_files_are_errors() {
    let err = |b: &[u8]| match PdfFile::from_bytes(b.to_vec()) {
        Ok(file) => format!("opened with pages {:?}", file.page_sizes()),
        Err(e) => e,
    };
    assert_eq!(err(b""), "Couldn't read this PDF");
    assert_eq!(err(b"%PDF-1.4\njunk junk junk"), "Couldn't read this PDF");
    let empty = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
                  2 0 obj<</Type/Pages/Kids[]/Count 0>>endobj\ntrailer<</Root 1 0 R>>\n";
    assert_eq!(err(empty), "This PDF has no pages");
    // Encryption is only noticed in a file with a real cross-reference table.
    let mut locked = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n".to_vec();
    let table = locked.len();
    let key = "11".repeat(32);
    locked.extend(
        format!(
            "xref\n0 2\n0000000000 65535 f \n0000000009 00000 n \ntrailer<</Size 2/Root 1 0 R\
             /ID[<00><00>]/Encrypt<</Filter/Standard/V 1/R 2/P -4/O<{key}>/U<{key}>>>>>\n\
             startxref\n{table}\n%%EOF\n"
        )
        .into_bytes(),
    );
    assert_eq!(err(&locked), "This PDF is password-protected");
    let missing = PdfFile::open(Path::new("/no/such/file.pdf")).err().unwrap();
    assert_eq!(missing, "Couldn't open this file");
}

#[test]
fn a_missing_page_is_an_error() {
    let file = open(hello(0));
    assert!(file.extract(5).is_err());
    assert!(file.render(5, 1.0).is_err());
}

#[test]
fn render_size_is_capped() {
    let b = open(hello(0)).render(0, 1000.0).unwrap();
    assert!(b.width <= MAX_SIDE && b.height <= MAX_SIDE);
    assert!(b.width > MAX_SIDE - 10);
    assert_eq!(b.rgba.len(), (b.width * b.height * 4) as usize);
}

#[test]
fn render_has_ink() {
    let b = open(hello(0)).render(0, 1.0).unwrap();
    assert_eq!((b.width, b.height), (300, 300));
    assert_eq!(&b.rgba[..4], [255, 255, 255, 255]);
    let dark = b.rgba.as_chunks::<4>().0.iter().filter(|p| p[0] < 80);
    assert!(dark.count() > 100);
}

/// A stack overflow can't be caught, so one here aborts the whole test run. That is the point.
#[test]
fn hostile_files_return() {
    let form = "5 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 300 300]\
                /Resources<</XObject<</X 5 0 R>>>>/Length 5>>stream\n/X Do\nendstream endobj";
    let paint = "/Pattern cs /P scn 0 0 300 300 re f";
    let tile = format!(
        "5 0 obj<</Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 50 50]\
         /XStep 50/YStep 50/Resources<</Pattern<</P 5 0 R>>>>/Length {}>>stream\n{paint}\n\
         endstream endobj",
        paint.len()
    );
    let huge = IMAGE
        .replace("/Width 1/Height 1", "/Width 60000/Height 60000")
        .replace("6 0 obj", "5 0 obj");
    let page_loop = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
        2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
        3 0 obj<</Type/Pages/Parent 2 0 R/Kids[2 0 R]/Count 1>>endobj\ntrailer<</Root 1 0 R>>\n";
    let files = [
        ("page loop", page_loop.to_vec()),
        ("form in itself", pdf("/X Do", "/XObject<</X 5 0 R>>", form)),
        ("tile in itself", pdf(paint, "/Pattern<</P 5 0 R>>", &tile)),
        ("nested arrays", pdf(&"[".repeat(200_000), "", "")),
        (
            "nested resources",
            pdf("", &format!("/A {}", "[".repeat(200_000)), ""),
        ),
        ("huge image", pdf("/I Do", "/XObject<</I 5 0 R>>", &huge)),
    ];
    for (name, bytes) in files {
        let start = Instant::now();
        if let Ok(file) = PdfFile::from_bytes(bytes) {
            let _ = file.extract(0);
            let _ = file.render(0, 1.0);
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{name}");
    }
}
