/// Pixel size of a PNG or JPEG, read from its header. `None` for anything else.
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        let be = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        return Some((be(16)?, be(20)?));
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        // ponytail: standalone markers (RSTn, TEM) before the first SOF are not skipped
        let mut i = 2;
        while i + 4 <= bytes.len() {
            let marker = bytes[i + 1];
            if (0xC0..=0xC2).contains(&marker) {
                if i + 9 > bytes.len() {
                    return None;
                }
                let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]);
                let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]);
                return Some((w as u32, h as u32));
            }
            i += 2 + u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        }
    }
    None
}

/// `"png"` or `"jpeg"` by magic bytes. `None` for any other format.
pub fn image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpeg")
    } else {
        None
    }
}

/// Word's minimal inline picture markup, pointing at relationship `rel_id`.
/// It declares its own `wp:` and `r:` prefixes: a document Vimbatim created
/// declares only `w:` on its root (`fallback_preamble`).
pub fn drawing_xml(rel_id: &str, cx_emu: u64, cy_emu: u64, doc_pr_id: u32) -> String {
    let name = format!("Picture {doc_pr_id}");
    format!(
        r#"<w:drawing xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx_emu}" cy="{cy_emu}"/><wp:docPr id="{doc_pr_id}" name="{name}"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="0" name="{name}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rel_id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx_emu}" cy="{cy_emu}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#
    )
}

/// EMU size of a picture at 96 DPI, scaled down (never up) to `max_width_px` wide.
pub fn capped_extent(w_px: u32, h_px: u32, max_width_px: f32) -> (u64, u64) {
    let (w, h) = (w_px as f32, h_px as f32);
    let scale = if w > max_width_px {
        max_width_px / w
    } else {
        1.0
    };
    let emu = |px: f32| (px * scale * 9525.0).round() as u64;
    (emu(w), emu(h))
}

/// The smallest `rIdVimbatimN` (N from 1) not already an `Id` in `rels_xml`.
pub fn next_rel_id(rels_xml: &str) -> String {
    (1..)
        .map(|n| format!("rIdVimbatim{n}"))
        .find(|id| !rels_xml.contains(&format!("Id=\"{id}\"")))
        .unwrap()
}

/// The smallest `word/media/vimbatimN.<ext>` (N from 1) not in `existing`.
pub fn next_media_name(existing: &[String], ext: &str) -> String {
    (1..)
        .map(|n| format!("word/media/vimbatim{n}.{ext}"))
        .find(|name| !existing.contains(name))
        .unwrap()
}

/// `rels_xml` with an image relationship added before `</Relationships>`.
/// `target` is written as given, so it is relative to `word/`.
pub fn rels_with_image(rels_xml: &str, rel_id: &str, target: &str) -> String {
    rels_xml.replace(
        "</Relationships>",
        &format!(
            r#"<Relationship Id="{rel_id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="{target}"/></Relationships>"#
        ),
    )
}

/// `ct_xml` with a `<Default>` for `ext` added right after `<Types ...>`, unless
/// an entry for `ext` (ASCII case-insensitive) is already there.
pub fn content_types_with_default(ct_xml: &str, ext: &str, mime: &str) -> String {
    if ct_xml
        .to_ascii_lowercase()
        .contains(&format!("extension=\"{}\"", ext.to_ascii_lowercase()))
    {
        return ct_xml.to_string();
    }
    let Some(end) = ct_xml
        .find("<Types")
        .and_then(|s| ct_xml[s..].find('>').map(|g| s + g + 1))
    else {
        return ct_xml.to_string();
    };
    format!(
        r#"{}<Default Extension="{ext}" ContentType="{mime}"/>{}"#,
        &ct_xml[..end],
        &ct_xml[end..]
    )
}

/// The largest `<wp:docPr id>` in `xml`, 0 if none; a new picture takes the next.
pub fn max_doc_pr_id(xml: &str) -> u32 {
    xml.split("docPr id=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next()?.parse().ok())
        .max()
        .unwrap_or(0)
}

/// A header-only PNG: signature and IHDR size, enough for `image_size`.
#[cfg(test)]
pub(crate) fn tests_tiny_png(w: u32, h: u32) -> Vec<u8> {
    let mut b = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_png(w: u32, h: u32) -> Vec<u8> {
        tests_tiny_png(w, h)
    }

    #[test]
    fn image_size_reads_png_and_jpeg() {
        assert_eq!(image_size(&tiny_png(30, 20)), Some((30, 20)));
        // SOI, then SOF0: FFC0, length 17, precision 8, height 20, width 30
        let jpeg = [0xFF, 0xD8, 0xFF, 0xC0, 0, 17, 8, 0, 20, 0, 30, 3];
        assert_eq!(image_size(&jpeg), Some((30, 20)));
        assert_eq!(image_size(b"not an image"), None);
        assert_eq!(image_ext(&tiny_png(1, 1)), Some("png"));
        assert_eq!(image_ext(&jpeg), Some("jpeg"));
    }

    #[test]
    fn capped_extent_scales_down_only() {
        assert_eq!(capped_extent(100, 50, 400.0), (100 * 9525, 50 * 9525));
        assert_eq!(capped_extent(800, 400, 400.0), (400 * 9525, 200 * 9525));
    }

    #[test]
    fn rel_and_media_names_skip_taken_ones() {
        let rels =
            "<Relationships><Relationship Id=\"rIdVimbatim1\" Target=\"x\"/></Relationships>";
        assert_eq!(next_rel_id(rels), "rIdVimbatim2");
        assert_eq!(next_rel_id("<Relationships/>"), "rIdVimbatim1");
        let have = vec!["word/media/vimbatim1.png".to_string()];
        assert_eq!(next_media_name(&have, "png"), "word/media/vimbatim2.png");
    }

    #[test]
    fn package_xml_helpers_add_once() {
        let rels = rels_with_image(
            "<Relationships></Relationships>",
            "rIdVimbatim1",
            "media/vimbatim1.png",
        );
        assert!(
            rels.contains("Id=\"rIdVimbatim1\"") && rels.contains("Target=\"media/vimbatim1.png\"")
        );
        let ct = "<Types xmlns=\"x\"><Default Extension=\"xml\" ContentType=\"a\"/></Types>";
        let once = content_types_with_default(ct, "png", "image/png");
        assert!(once.contains("Extension=\"png\""));
        assert_eq!(content_types_with_default(&once, "PNG", "image/png"), once);
    }

    #[test]
    fn drawing_xml_embeds_the_relationship_and_size() {
        let x = drawing_xml("rIdVimbatim1", 9525, 19050, 3);
        assert!(
            x.contains("r:embed=\"rIdVimbatim1\"")
                && x.contains("<wp:extent cx=\"9525\" cy=\"19050\"/>")
        );
    }

    /// The picture declares its own `wp:` and `r:` prefixes, so it is valid
    /// even in a document whose root declares only `w:` (`fallback_preamble`).
    #[test]
    fn drawing_xml_declares_its_namespaces() {
        let x = drawing_xml("rIdVimbatim1", 1, 1, 1);
        assert!(x.contains("xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\""), "{x}");
        assert!(
            x.contains(
                "xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\""
            ),
            "{x}"
        );
    }

    #[test]
    fn max_doc_pr_id_finds_the_largest() {
        assert_eq!(
            max_doc_pr_id("<wp:docPr id=\"3\" name=\"a\"/><wp:docPr id=\"12\"/>"),
            12
        );
        assert_eq!(max_doc_pr_id("none"), 0);
    }
}
