use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use zip::write::SimpleFileOptions;
use zip::ZipArchive;
use zip::ZipWriter;

use crate::document::NewMedia;
pub use crate::document::{
    Alignment, CardStyle, DocDefaults, Drawing, FootnoteRef, ListItem, ListKind, NewDocStyle,
    NoteKind, Paragraph, Run, TableRow, TableShell, VertAlign, OBJECT_CHAR,
};

/// Unmodelled inline content; such paragraphs are kept as raw XML. Keep narrow: harmless elements
/// like bookmarks must not match.
pub(crate) const UNSUPPORTED_INLINE_TAGS: &[&[u8]] =
    &[b"w:hyperlink", b"w:drawing", b"w:fldSimple", b"w:instrText"];

/// What save needs besides the paragraphs: the original ZIP (template) and XML around the body.
/// Immutable, shared via `Arc`.
#[derive(Debug)]
pub struct DocxOrigin {
    pub(crate) raw_zip: Vec<u8>,
    pub(crate) preamble: String,
    pub(crate) sect_pr: String,
    /// The document's own `<w:docDefaults>`.
    pub doc_defaults: DocDefaults,
    /// Footnote and endnote text by kind and id, shown read-only. The notes
    /// parts themselves are copied verbatim on save.
    pub notes: HashMap<(NoteKind, String), String>,
    /// `Author: text` of each Word comment by id, shown read-only.
    pub comments: HashMap<String, String>,
}

impl DocxOrigin {
    /// Saves `paragraphs` back to `path` as a .docx file, using this
    /// origin's preserved preamble/sectPr/raw ZIP as the template.
    pub fn save(
        &self,
        paragraphs: &[Paragraph],
        path: &Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.save_with_compression(paragraphs, path, zip::CompressionMethod::Deflated)
    }

    /// `save` for a crash-recovery snapshot.
    pub fn save_snapshot(
        &self,
        paragraphs: &[Paragraph],
        path: &Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.save_with_compression(paragraphs, path, zip::CompressionMethod::Deflated)
    }

    /// This origin with `word/styles.xml` replaced (or added with its rel and content type).
    pub fn with_styles_replaced(
        &self,
        styles_xml: &str,
    ) -> Result<DocxOrigin, Box<dyn std::error::Error>> {
        let mut archive = ZipArchive::new(std::io::Cursor::new(&self.raw_zip))?;
        let had_styles = archive.by_name("word/styles.xml").is_ok();
        let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default();
        for i in 0..archive.len() {
            let file = archive.by_index_raw(i)?;
            let name = String::from_utf8_lossy(file.name_raw()).into_owned();
            let patch = |xml: &str| match name.as_str() {
                "[Content_Types].xml" => content_types_with_override(
                    xml,
                    "/word/styles.xml",
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml",
                ),
                _ => rels_with_part(
                    xml,
                    "rIdVimbatimStyles",
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles",
                    "styles.xml",
                ),
            };
            match name.as_str() {
                "word/styles.xml" => {}
                "[Content_Types].xml" | "word/_rels/document.xml.rels" if !had_styles => {
                    drop(file);
                    let mut xml = String::new();
                    archive.by_index(i)?.read_to_string(&mut xml)?;
                    writer.start_file(&name, opts)?;
                    writer.write_all(patch(&xml).as_bytes())?;
                }
                _ => writer.raw_copy_file(file)?,
            }
        }
        writer.start_file("word/styles.xml", opts)?;
        writer.write_all(styles_xml.as_bytes())?;
        Ok(DocxOrigin {
            raw_zip: writer.finish()?.into_inner(),
            preamble: self.preamble.clone(),
            sect_pr: self.sect_pr.clone(),
            doc_defaults: parse_doc_defaults(styles_xml),
            notes: self.notes.clone(),
            comments: self.comments.clone(),
        })
    }

    fn save_with_compression(
        &self,
        paragraphs: &[Paragraph],
        path: &Path,
        method: zip::CompressionMethod,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let media = plan_media_in_zip(&self.raw_zip, paragraphs)?;
        let header = plan_header_in_zip(&self.raw_zip, &self.preamble, &self.sect_pr);
        let sect_pr = header
            .as_ref()
            .map_or(self.sect_pr.as_str(), |h| h.sect_pr.as_str());
        let numbering = plan_numbering_in_zip(&self.raw_zip, paragraphs);
        let new_xml = rebuild_document_xml_with(
            &self.preamble,
            sect_pr,
            paragraphs,
            &media,
            numbering.num_base,
        );
        write_docx(
            &self.raw_zip,
            paragraphs,
            &new_xml,
            numbering.xml.as_deref(),
            &media,
            header.as_ref().map(|h| h.xml.as_str()),
            path,
            method,
        )
    }
}

/// Returns all paragraph text joined by newlines. This is the plain-text
/// content loaded into `tab.document.content()` so the text editor can display it.
#[cfg(test)]
pub fn paragraphs_to_plain_text(paragraphs: &[Paragraph]) -> String {
    paragraphs
        .iter()
        .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn parse_docx(path: &Path) -> Result<(Vec<Paragraph>, DocxOrigin), Box<dyn std::error::Error>> {
    let raw_zip = std::fs::read(path)?;
    let cursor = std::io::Cursor::new(&raw_zip);
    let mut archive = ZipArchive::new(cursor)?;

    let document_xml = {
        let mut file = archive.by_name("word/document.xml")?;
        let mut xml = String::new();
        file.read_to_string(&mut xml)?;
        xml
    };

    let (styles, doc_defaults) = match archive.by_name("word/styles.xml") {
        Ok(mut file) => {
            let mut xml = String::new();
            file.read_to_string(&mut xml)?;
            (parse_styles_xml(&xml), parse_doc_defaults(&xml))
        }
        Err(_) => (HashMap::new(), DocDefaults::default()),
    };

    // word/numbering.xml doesn't exist for every .docx either (no lists) —
    // same "absent means empty" convention as word/styles.xml above.
    let numbering = match archive.by_name("word/numbering.xml") {
        Ok(mut file) => {
            let mut xml = String::new();
            file.read_to_string(&mut xml)?;
            parse_numbering_xml(&xml)
        }
        Err(_) => HashMap::new(),
    };

    let paragraphs = parse_document_xml(&document_xml, &styles, &numbering)?;

    // Note text for display only. A notes part that won't read just shows no
    // text: it is still copied verbatim on save.
    let mut notes = HashMap::new();
    for (name, kind) in [
        ("word/footnotes.xml", NoteKind::Footnote),
        ("word/endnotes.xml", NoteKind::Endnote),
    ] {
        let mut xml = String::new();
        if let Ok(mut file) = archive.by_name(name) {
            if file.read_to_string(&mut xml).is_ok() {
                notes.extend(
                    parse_notes_xml(&xml, kind)
                        .into_iter()
                        .map(|(id, text)| ((kind, id), text)),
                );
            }
        }
    }

    let mut comments = HashMap::new();
    if let Ok(mut file) = archive.by_name("word/comments.xml") {
        let mut xml = String::new();
        if file.read_to_string(&mut xml).is_ok() {
            comments = parse_note_bodies(&xml, b"w:comment");
        }
    }

    // Extract the fragments we need for round-trip serialisation at parse
    // time so we can discard the full XML string afterwards.
    let preamble = extract_preamble(&document_xml).unwrap_or_else(fallback_preamble);
    let sect_pr = extract_sect_pr(&document_xml).unwrap_or("").to_string();

    Ok((
        paragraphs,
        DocxOrigin {
            raw_zip,
            preamble,
            sect_pr,
            doc_defaults,
            notes,
            comments,
        },
    ))
}

/// A picture inserted in Vimbatim, with the relationship id and media part
/// it gets in the file being saved.
struct NewPart {
    media: std::sync::Arc<NewMedia>,
    rel_id: String,
    /// The zip entry, `word/media/vimbatimN.<ext>`.
    name: String,
}

/// Picks ids/part names for inserted pictures, fresh each save so resaving never duplicates. Errors
/// before writing anything.
fn plan_media(
    paragraphs: &[Paragraph],
    rels: &str,
    content_types: &str,
    names: &[String],
) -> Result<Vec<NewPart>, String> {
    let (mut rels, mut names) = (rels.to_string(), names.to_vec());
    let mut parts: Vec<NewPart> = Vec::new();
    let runs = paragraphs
        .iter()
        .filter(|p| p.unsupported_xml.is_none())
        .flat_map(|p| &p.runs);
    for media in runs.filter_map(|r| r.drawing.as_ref()?.new_media.as_ref()) {
        if parts
            .iter()
            .any(|p| std::sync::Arc::ptr_eq(&p.media, media))
        {
            continue;
        }
        let rel_id = crate::picture::next_rel_id(&rels);
        let name = crate::picture::next_media_name(&names, media.ext);
        rels = crate::picture::rels_with_image(&rels, &rel_id, &name["word/".len()..]);
        names.push(name.clone());
        parts.push(NewPart {
            media: media.clone(),
            rel_id,
            name,
        });
    }
    if !parts.is_empty()
        && (!rels.contains("</Relationships>") || !content_types.contains("<Types"))
    {
        return Err(
            "Can't add the picture: this file's package parts can't take a new entry".into(),
        );
    }
    Ok(parts)
}

/// `plan_media` against the relationships, content types and entries of
/// `raw_zip`. Reads nothing when the document has no new picture.
fn plan_media_in_zip(raw_zip: &[u8], paragraphs: &[Paragraph]) -> Result<Vec<NewPart>, String> {
    let has_new = paragraphs
        .iter()
        .flat_map(|p| &p.runs)
        .any(|r| r.drawing.as_ref().is_some_and(|d| d.new_media.is_some()));
    if !has_new {
        return Ok(Vec::new());
    }
    let mut archive = ZipArchive::new(std::io::Cursor::new(raw_zip)).map_err(|e| e.to_string())?;
    let mut read = |name: &str| {
        let mut s = String::new();
        archive.by_name(name).ok()?.read_to_string(&mut s).ok()?;
        Some(s)
    };
    // ponytail: a package with no document.xml.rels refuses the picture; write a fresh rels part if one turns up
    let rels = read("word/_rels/document.xml.rels").unwrap_or_default();
    let content_types = read("[Content_Types].xml").unwrap_or_default();
    let names: Vec<String> = file_names(&archive);
    plan_media(paragraphs, &rels, &content_types, &names)
}

fn media_mime(ext: &str) -> &'static str {
    if ext == "png" {
        "image/png"
    } else {
        "image/jpeg"
    }
}

/// `rels` with a relationship for each part of `media`.
fn rels_with_media(rels: &str, media: &[NewPart]) -> String {
    media.iter().fold(rels.to_string(), |acc, p| {
        crate::picture::rels_with_image(&acc, &p.rel_id, &p.name["word/".len()..])
    })
}

/// `content_types` with a `<Default>` for each extension in `media`.
fn content_types_with_media(content_types: &str, media: &[NewPart]) -> String {
    media.iter().fold(content_types.to_string(), |acc, p| {
        crate::picture::content_types_with_default(&acc, p.media.ext, media_mime(p.media.ext))
    })
}

/// Writes each inserted picture's bytes as its own part.
fn write_media<W: Write + std::io::Seek>(
    writer: &mut ZipWriter<W>,
    media: &[NewPart],
) -> Result<(), Box<dyn std::error::Error>> {
    for p in media {
        writer.start_file(&p.name, SimpleFileOptions::default())?;
        writer.write_all(&p.media.bytes)?;
    }
    Ok(())
}

/// Writes the package via a temp file and rename. Temp name is unique per call (panic hook and
/// snapshot task can race); recovery's sweep relies on the pid being first in the stem and the
/// `.tmp` extension.
fn tmp_write_path(path: &Path) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    path.with_extension(format!("docx.{}.{}.tmp", std::process::id(), n))
}

fn write_docx(
    raw_zip: &[u8],
    paragraphs: &[Paragraph],
    new_xml: &str,
    numbering_xml: Option<&str>,
    media: &[NewPart],
    header: Option<&str>,
    path: &Path,
    document_compression: zip::CompressionMethod,
) -> Result<(), Box<dyn std::error::Error>> {
    // Regenerates document.xml and numbering.xml, patches rels/content types; other entries are
    // raw-copied.
    let cursor = std::io::Cursor::new(raw_zip);
    let mut archive = ZipArchive::new(cursor)?;

    let tmp_path = tmp_write_path(path);
    let tmp_file = std::fs::File::create(&tmp_path)?;
    let mut writer = ZipWriter::new(tmp_file);

    let mut wrote_numbering = false;
    // ponytail: a package with no styles.xml gets none; the runs' direct
    // formatting still carries the look. Add the part if that file type shows up.
    let uses_undertag = paragraphs
        .iter()
        .flat_map(|p| &p.runs)
        .any(|r| r.style == Some(CardStyle::Undertag));
    for i in 0..archive.len() {
        let file = archive.by_index_raw(i)?;
        let name = String::from_utf8_lossy(file.name_raw()).into_owned();
        match name.as_str() {
            "word/document.xml" => {
                drop(file);
                let options = SimpleFileOptions::default().compression_method(document_compression);
                writer.start_file(&name, options)?;
                writer.write_all(new_xml.as_bytes())?;
            }
            "word/numbering.xml" => {
                drop(file);
                if let Some(xml) = numbering_xml {
                    writer.start_file(&name, SimpleFileOptions::default())?;
                    writer.write_all(xml.as_bytes())?;
                    wrote_numbering = true;
                }
                // No list left: drop the source's numbering.xml.
            }
            "[Content_Types].xml"
                if numbering_xml.is_some() || !media.is_empty() || header.is_some() =>
            {
                // `by_index_raw` yields compressed bytes; re-open to read the text.
                drop(file);
                let mut content = String::new();
                std::io::Read::read_to_string(&mut archive.by_index(i)?, &mut content)?;
                if numbering_xml.is_some() && !content.contains("wordprocessingml.numbering+xml") {
                    content = content.replace(
                        "</Types>",
                        "<Override PartName=\"/word/numbering.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml\"/></Types>",
                    );
                }
                let mut content = content_types_with_media(&content, media);
                if header.is_some() {
                    content = content_types_with_override(
                        &content,
                        HEADER_PART_NAME,
                        HEADER_CONTENT_TYPE,
                    );
                }
                writer.start_file(&name, SimpleFileOptions::default())?;
                writer.write_all(content.as_bytes())?;
            }
            "word/_rels/document.xml.rels"
                if numbering_xml.is_some() || !media.is_empty() || header.is_some() =>
            {
                drop(file);
                let mut content = String::new();
                std::io::Read::read_to_string(&mut archive.by_index(i)?, &mut content)?;
                if numbering_xml.is_some() && !content.contains("relationships/numbering") {
                    content = content.replace(
                        "</Relationships>",
                        "<Relationship Id=\"rIdVimbatimNumbering\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering\" Target=\"numbering.xml\"/></Relationships>",
                    );
                }
                let mut content = rels_with_media(&content, media);
                if header.is_some() {
                    content =
                        rels_with_part(&content, HEADER_REL_ID, HEADER_REL_TYPE, "header1.xml");
                }
                writer.start_file(&name, SimpleFileOptions::default())?;
                writer.write_all(content.as_bytes())?;
            }
            // Undertag's style definitions go in only when a run uses it, so a
            // file without one keeps its styles.xml byte-identical.
            "word/styles.xml" if uses_undertag => {
                drop(file);
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut archive.by_index(i)?, &mut bytes)?;
                // A styles part that isn't UTF-8 is copied as it was.
                let bytes = match String::from_utf8(bytes) {
                    Ok(xml) => ensure_styles(&xml, &UNDERTAG_STYLE_DEFS).into_bytes(),
                    Err(e) => e.into_bytes(),
                };
                writer.start_file(&name, SimpleFileOptions::default())?;
                writer.write_all(&bytes)?;
            }
            _ => {
                writer.raw_copy_file(file)?;
            }
        }
    }

    // Source never had word/numbering.xml at all, but the current document
    // needs one (a brand-new list added to a file that never had any).
    if let Some(xml) = numbering_xml {
        if !wrote_numbering {
            writer.start_file("word/numbering.xml", SimpleFileOptions::default())?;
            writer.write_all(xml.as_bytes())?;
        }
    }
    write_media(&mut writer, media)?;
    // `plan_header` only plans one for a package without word/header1.xml.
    if let Some(xml) = header {
        writer.start_file("word/header1.xml", SimpleFileOptions::default())?;
        writer.write_all(xml.as_bytes())?;
    }

    writer.finish()?;
    std::fs::rename(&tmp_path, path)?;
    Ok(())
}

/// Formatting from a referenced style, applied as defaults under direct formatting.
#[derive(Debug, Default, Clone)]
struct StyleDefaults {
    alignment: Option<Alignment>,
    box_format: bool,
    bold: bool,
    size: u16,
    underline: bool,
    double_underline: bool,
    emphasis_boxed: bool,
}

/// Font and size from `<w:docDefaults>`; separate pass because it sits outside every `<w:style>`.
pub fn parse_doc_defaults(xml: &str) -> DocDefaults {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut out = DocDefaults::default();
    let mut in_defaults = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) if e.name().as_ref() == b"w:rPrDefault" => in_defaults = true,
            Ok(Event::End(ref e)) if e.name().as_ref() == b"w:rPrDefault" => break,
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) if in_defaults => {
                match e.name().as_ref() {
                    b"w:rFonts" => out.font = rfonts_name(e),
                    b"w:sz" => {
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"w:val" {
                                out.size = attr_value(&attr).parse().unwrap_or(0);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

/// One `<w:style>` as written, before its `basedOn` parents are applied.
#[derive(Default)]
struct RawStyle {
    based_on: Option<String>,
    is_default: bool,
    alignment: Option<Alignment>,
    box_format: bool,
    run_props: Vec<BytesStart<'static>>,
}

fn attr_named(e: &BytesStart, name: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == name)
        .map(|a| attr_value(&a))
}

fn parse_styles_xml(xml: &str) -> HashMap<String, StyleDefaults> {
    let mut raw: HashMap<String, RawStyle> = HashMap::new();
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut current: Option<(String, RawStyle)> = None;
    let mut in_ppr = false;
    let mut in_rpr = false;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => match e.name().as_ref() {
                b"w:style" => {
                    current = attr_named(e, b"w:styleId").map(|id| {
                        let is_default = matches!(
                            attr_named(e, b"w:default").as_deref(),
                            Some("1" | "true" | "on")
                        );
                        let style = RawStyle {
                            is_default,
                            ..RawStyle::default()
                        };
                        (id, style)
                    });
                }
                b"w:pPr" => in_ppr = true,
                b"w:rPr" => in_rpr = true,
                name => {
                    if let Some((_, style)) = current.as_mut() {
                        match name {
                            b"w:basedOn" => style.based_on = attr_named(e, b"w:val"),
                            b"w:jc" if in_ppr => {
                                let mut para = Paragraph::default();
                                apply_para_alignment(e, &mut para);
                                style.alignment = Some(para.alignment);
                            }
                            b"w:pBdr" if in_ppr => style.box_format = true,
                            _ if in_rpr => style.run_props.push(e.to_owned()),
                            _ => {}
                        }
                    }
                }
            },
            Ok(Event::End(ref e)) => match e.name().as_ref() {
                b"w:pPr" => in_ppr = false,
                b"w:rPr" => in_rpr = false,
                b"w:style" => raw.extend(current.take()),
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    raw.keys()
        .map(|id| (id.clone(), resolve_style(id, &raw)))
        .collect()
}

/// Applies a style's `basedOn` chain from the root down, so a child can also switch a parent's
/// formatting off. The chain stops at the default style (Normal): unstyled paragraphs don't take
/// its formatting either, so inheriting it would make styled text look different from its neighbours.
fn resolve_style(id: &str, raw: &HashMap<String, RawStyle>) -> StyleDefaults {
    let mut chain: Vec<(&str, &RawStyle)> = Vec::new();
    let mut next = raw.get_key_value(id);
    while let Some((name, style)) = next {
        let seen = chain.iter().any(|(n, _)| n == name); // a cycle, in a broken file
        if seen || (style.is_default && !chain.is_empty()) {
            break;
        }
        chain.push((name, style));
        next = style.based_on.as_ref().and_then(|p| raw.get_key_value(p));
    }
    let mut out = StyleDefaults::default();
    let mut run = Run::default();
    for (_, style) in chain.iter().rev() {
        out.alignment = style.alignment.or(out.alignment);
        out.box_format |= style.box_format;
        for prop in &style.run_props {
            apply_run_prop(prop, &mut run);
        }
    }
    out.bold = run.bold;
    out.size = run.size;
    out.underline = run.underline;
    out.double_underline = run.double_underline;
    out.emphasis_boxed = run.emphasis_boxed;
    out
}

/// `(numId, level) -> (numFmt, lvlText, font)`, with the level's own number written `%1`.
type Numbering = HashMap<(u32, u8), (String, String, Option<String>)>;

fn parse_numbering_xml(xml: &str) -> Numbering {
    let mut abstract_defs = Numbering::new();
    let mut overrides = Numbering::new();
    let mut num_to_abstract: Vec<(u32, u32)> = Vec::new();

    let mut reader = Reader::from_str(xml);
    let num = |e: &BytesStart, name: &[u8]| attr_named(e, name).and_then(|v| v.parse::<u32>().ok());
    let mut abstract_id = None;
    let mut num_id = None;
    let mut level = 0u8;
    let mut def = (String::new(), String::new(), None);

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => match e.name().as_ref() {
                b"w:abstractNum" => abstract_id = num(e, b"w:abstractNumId"),
                b"w:num" => num_id = num(e, b"w:numId"),
                b"w:abstractNumId" => {
                    num_to_abstract.extend(num_id.zip(num(e, b"w:val")));
                }
                b"w:lvl" => {
                    level = num(e, b"w:ilvl").unwrap_or(0).min(8) as u8;
                    def = Default::default();
                }
                b"w:numFmt" => def.0 = attr_named(e, b"w:val").unwrap_or_default(),
                b"w:lvlText" => {
                    let text = attr_named(e, b"w:val").unwrap_or_default();
                    def.1 = text.replace(&format!("%{}", level + 1), "%1");
                }
                b"w:rFonts" => def.2 = rfonts_name(e),
                _ => {}
            },
            Ok(Event::End(ref e)) => match e.name().as_ref() {
                // Inside `<w:num>` it is a `<w:lvlOverride>`.
                b"w:lvl" => match (num_id, abstract_id) {
                    (Some(id), _) => drop(overrides.insert((id, level), def.clone())),
                    (_, Some(id)) => drop(abstract_defs.insert((id, level), def.clone())),
                    _ => {}
                },
                b"w:abstractNum" => abstract_id = None,
                b"w:num" => num_id = None,
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    let mut out = Numbering::new();
    for (num_id, abs_id) in num_to_abstract {
        for level in 0..=8 {
            if let Some(def) = abstract_defs.get(&(abs_id, level)) {
                out.insert((num_id, level), def.clone());
            }
        }
    }
    out.extend(overrides);
    out
}

/// The list item for a paragraph's `<w:numPr>`; `None` when the list isn't defined.
fn list_item(numbering: &Numbering, num_id: u32, level: u8) -> Option<ListItem> {
    let classify = |level| {
        let (fmt, text, font) = numbering.get(&(num_id, level))?;
        Some(ListKind::classify(fmt, text, font.as_deref()))
    };
    let own = classify(level);
    let kind = classify(0).or(own)?;
    Some(ListItem {
        kind,
        level,
        marker: own.filter(|own| *own != kind.at_level(level)),
    })
}

/// Bytes of the picture `embed` names, from the original package. `None` for external links;
/// nothing is fetched.
pub fn image_bytes(raw_zip: &[u8], embed: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut archive = ZipArchive::new(std::io::Cursor::new(raw_zip)).ok()?;
    let mut rels = String::new();
    archive
        .by_name("word/_rels/document.xml.rels")
        .ok()?
        .read_to_string(&mut rels)
        .ok()?;

    let mut reader = Reader::from_str(&rels);
    let target = loop {
        match reader.read_event().ok()? {
            Event::Empty(e) | Event::Start(e) if e.name().as_ref() == b"Relationship" => {
                let attr = |key: &[u8]| {
                    e.attributes()
                        .flatten()
                        .find(|a| a.key.as_ref() == key)
                        .map(|a| attr_value(&a))
                };
                if attr(b"Id").as_deref() == Some(embed) {
                    if attr(b"TargetMode").as_deref() == Some("External") {
                        return None;
                    }
                    break attr(b"Target")?;
                }
            }
            Event::Eof => return None,
            _ => {}
        }
    };
    let part = match target.strip_prefix('/') {
        Some(absolute) => absolute.to_string(),
        None => format!("word/{target}"),
    };
    let mut bytes = Vec::new();
    archive.by_name(&part).ok()?.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Note bodies by id, from `word/footnotes.xml` or `word/endnotes.xml`. Each
/// note's `<w:t>` text, paragraphs joined by a space. Separator notes are skipped.
pub fn parse_notes_xml(xml: &str, kind: NoteKind) -> HashMap<String, String> {
    let note_tag: &[u8] = match kind {
        NoteKind::Footnote => b"w:footnote",
        NoteKind::Endnote => b"w:endnote",
    };
    parse_note_bodies(xml, note_tag)
}

/// Also reads comments, whose text gets the author in front.
fn parse_note_bodies(xml: &str, note_tag: &[u8]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut reader = Reader::from_str(xml);
    let mut current: Option<(String, String)> = None; // (id, text) of the open note
    let mut in_t = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) if e.name().as_ref() == note_tag => {
                let attr = |key: &[u8]| {
                    e.attributes()
                        .flatten()
                        .find(|a| a.key.as_ref() == key)
                        .map(|a| attr_value(&a))
                };
                let skip = matches!(
                    attr(b"w:type").as_deref(),
                    Some("separator" | "continuationSeparator")
                );
                if !skip {
                    let author = attr(b"w:author").map_or(String::new(), |a| format!("{a}: "));
                    current = Some((attr(b"w:id").unwrap_or_default(), author));
                }
            }
            Ok(Event::Start(ref e)) if e.name().as_ref() == b"w:t" => in_t = true,
            Ok(Event::End(ref e)) if e.name().as_ref() == b"w:t" => in_t = false,
            Ok(Event::End(ref e)) if e.name().as_ref() == b"w:p" => {
                if let Some((_, text)) = current.as_mut() {
                    text.push(' ');
                }
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == note_tag => {
                if let Some((id, text)) = current.take() {
                    out.insert(id, text.trim().to_string());
                }
            }
            Ok(Event::Text(ref e)) if in_t => {
                if let (Some((_, text)), Ok(t)) = (current.as_mut(), e.decode()) {
                    text.push_str(&t);
                }
            }
            Ok(Event::GeneralRef(ref e)) if in_t => {
                if let Some((_, text)) = current.as_mut() {
                    if let Ok(Some(ch)) = e.resolve_char_ref() {
                        text.push(ch);
                    } else if let Ok(name) = e.decode() {
                        if let Some(v) = quick_xml::escape::resolve_xml_entity(&name) {
                            text.push_str(v);
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// XML for a note-reference run; the note's character style applies unless the run has its own.
pub fn note_reference_xml(r: &FootnoteRef, props: &str) -> String {
    let (style, tag) = match r.kind {
        NoteKind::Footnote => ("FootnoteReference", "footnoteReference"),
        NoteKind::Endnote => ("EndnoteReference", "endnoteReference"),
    };
    // ponytail: also kept beside direct props, since a run read through this
    // style inherits its size but not its superscript (StyleDefaults has no vertAlign).
    let rstyle = match props.starts_with("<w:rStyle") {
        true => String::new(),
        false => format!(r#"<w:rStyle w:val="{style}"/>"#),
    };
    format!(
        r#"<w:r><w:rPr>{rstyle}{props}</w:rPr><w:{tag} w:id="{}"/></w:r>"#,
        escape_xml_attr(&r.id)
    )
}

/// Reads what Vimbatim uses from inside a `<w:drawing>`: its display size
/// (`<wp:extent>`) and the picture's relationship id (`<a:blip r:embed>`).
fn read_drawing_attrs(e: &BytesStart, drawing: &mut Drawing) {
    let attr = |key: &[u8]| {
        e.attributes()
            .flatten()
            .find(|a| a.key.as_ref() == key)
            .map(|a| attr_value(&a))
    };
    match e.name().as_ref() {
        b"wp:extent" => {
            drawing.cx = attr(b"cx").and_then(|v| v.parse().ok()).unwrap_or(0);
            drawing.cy = attr(b"cy").and_then(|v| v.parse().ok()).unwrap_or(0);
        }
        b"a:blip" if drawing.embed.is_none() => drawing.embed = attr(b"r:embed"),
        _ => {}
    }
}

/// Adds a picture/note reference as its own `OBJECT_CHAR` run, after any text already collected.
fn push_object_run(para: &mut Paragraph, run: &mut Run, set: impl FnOnce(&mut Run)) {
    if !run.text.is_empty() {
        para.runs.push(run.clone());
        run.text.clear();
    }
    let mut object = Run {
        text: OBJECT_CHAR.to_string(),
        ..run.clone()
    };
    set(&mut object);
    para.runs.push(object);
}

/// `None` for a custom mark: that paragraph stays raw XML.
fn note_ref(e: &BytesStart) -> Option<FootnoteRef> {
    let kind = match e.name().as_ref() {
        b"w:footnoteReference" => NoteKind::Footnote,
        b"w:endnoteReference" => NoteKind::Endnote,
        _ => return None,
    };
    let mut id = None;
    for a in e.attributes().flatten() {
        match a.key.as_ref() {
            b"w:id" => id = Some(attr_value(&a)),
            b"w:customMarkFollows" => return None,
            _ => {}
        }
    }
    Some(FootnoteRef { kind, id: id? })
}

/// A `<w:tbl>` being read. Its paragraphs collect as usual and are joined into one per row at the
/// end. Rows are cut at the table's direct children, so each piece is well-formed XML by itself.
struct OpenTable {
    start: usize,
    first_para: usize,
    depth: usize,
    /// Where the direct child being read starts.
    child_start: usize,
    child_has_row: bool,
    /// (XML range, one past its last paragraph) of each row.
    rows: Vec<(std::ops::Range<usize>, usize)>,
    /// Paragraph counts at each cell end.
    cell_ends: Vec<usize>,
}

impl OpenTable {
    fn new(start: usize, first_para: usize) -> Self {
        OpenTable {
            start,
            first_para,
            depth: 0,
            child_start: 0,
            child_has_row: false,
            rows: Vec::new(),
            cell_ends: Vec::new(),
        }
    }

    /// Follows an event inside the table, `at` being its range in the XML. True at `</w:tbl>`.
    fn read(&mut self, event: &Event, at: std::ops::Range<usize>, paragraphs: usize) -> bool {
        match event {
            Event::Start(e) => {
                if self.depth == 0 {
                    self.child_start = at.start;
                    self.child_has_row = false;
                }
                self.depth += 1;
                self.child_has_row |= e.name().as_ref() == b"w:tr";
            }
            Event::End(_) if self.depth == 0 => return true,
            Event::End(e) => {
                self.depth -= 1;
                if e.name().as_ref() == b"w:tc" {
                    self.cell_ends.push(paragraphs);
                }
                if self.depth == 0 && self.child_has_row {
                    let from = self.rows.last().map_or(self.child_start, |(r, _)| r.end);
                    self.rows.push((from..at.end, paragraphs));
                }
            }
            _ => {}
        }
        false
    }

    /// Replaces the table's paragraphs with one per row: cells split by tabs, their paragraphs by
    /// spaces.
    fn finish(self, xml: &str, end: usize, paragraphs: &mut Vec<Paragraph>) {
        let mut cells = paragraphs.split_off(self.first_para).into_iter();
        let mut at = self.first_para;
        let (first, last) = match (self.rows.first(), self.rows.last()) {
            (Some((first, _)), Some((last, _))) => (first.start, last.end),
            _ => (end, end),
        };
        let shell = std::sync::Arc::new(TableShell {
            open: xml[self.start..first].to_string(),
            close: xml[last..end].to_string(),
        });
        let rows = if self.rows.is_empty() {
            vec![(end..end, at)]
        } else {
            self.rows
        };
        for (range, para_end) in rows {
            let mut runs: Vec<Run> = Vec::new();
            for para in cells.by_ref().take(para_end - at) {
                if !runs.is_empty() {
                    let cell_done = self.cell_ends.contains(&at);
                    runs.push(Run {
                        text: if cell_done { "\t" } else { " " }.to_string(),
                        ..Run::default()
                    });
                }
                at += 1;
                runs.extend(para.runs.into_iter().map(|run| Run {
                    box_format: false,
                    ..run
                }));
            }
            crate::document::normalize::merge_adjacent_same_format_runs(&mut runs);
            if runs.is_empty() {
                runs.push(Run::default());
            }
            paragraphs.push(Paragraph {
                runs: runs.into(),
                table: Some(TableRow {
                    table: shell.clone(),
                    xml: xml[range].into(),
                }),
                ..Paragraph::default()
            });
        }
    }
}

/// Which comments cover the text being read.
#[derive(Default)]
struct CommentReader {
    open: Vec<String>,
    /// Comments that already have text of their own.
    placed: std::collections::HashSet<String>,
    /// Comments with no text, waiting for the paragraph's first run.
    points: Vec<String>,
}

impl CommentReader {
    fn read(&mut self, e: &BytesStart, para: Option<&mut Paragraph>) {
        let name = e.name();
        if !name.as_ref().starts_with(b"w:comment") {
            return;
        }
        let Some(id) = attr_named(e, b"w:id") else {
            return;
        };
        match name.as_ref() {
            b"w:commentRangeStart" => self.open.push(id),
            b"w:commentRangeEnd" => self.open.retain(|open| *open != id),
            b"w:commentReference" => {
                self.open.retain(|open| *open != id);
                if self.placed.insert(id.clone()) {
                    // Nothing was selected: hang it on the character before.
                    let runs = para.map(|p| &mut p.runs);
                    match runs.filter(|r| r.iter().any(|r| !r.text.is_empty())) {
                        Some(runs) => mark_last_char(runs, id),
                        None => self.points.push(id),
                    }
                }
            }
            _ => {}
        }
    }

    fn placed_on(&mut self, run: &Run) {
        if !run.text.is_empty() {
            self.placed.extend(run.comments.iter().cloned());
        }
    }
}

fn mark_last_char(runs: &mut Vec<Run>, id: String) {
    runs.retain(|r| !r.text.is_empty());
    let Some(run) = runs.last_mut() else { return };
    let at = run.text.char_indices().last().map_or(0, |(i, _)| i);
    if at == 0 {
        run.comments.push(id);
        return;
    }
    let mut last = run.clone();
    last.text = run.text.split_off(at);
    last.comments.push(id);
    runs.push(last);
}

fn parse_document_xml(
    xml: &str,
    styles: &HashMap<String, StyleDefaults>,
    numbering: &Numbering,
) -> Result<Vec<Paragraph>, Box<dyn std::error::Error>> {
    // `buf` is reused. Properties arrive as Start or Empty events.
    let mut reader = Reader::from_str(xml);
    // Do not trim whitespace — leading/trailing spaces in <w:t> are significant.
    reader.config_mut().trim_text(false);

    let mut paragraphs: Vec<Paragraph> = Vec::new();
    let mut current_para: Option<Paragraph> = None;
    let mut current_run: Option<Run> = None;

    let mut in_ppr = false; // inside <w:pPr>
    let mut in_rpr = false; // inside <w:rPr>
    let mut in_text = false; // inside <w:t>
                             // Any paragraph border means a full box; `<w:pPr>` precedes every run.
    let mut para_has_box_border = false;
    let mut in_numpr = false;
    // The current paragraph's <w:numPr><w:numId>/<w:ilvl>, if any — resolved
    // against `numbering` into `Paragraph.list` when the paragraph ends.
    let mut current_para_num_id: Option<u32> = None;
    let mut current_para_ilvl: u8 = 0;
    // Seeds each run of this paragraph from its named style.
    let mut current_style_defaults: Option<StyleDefaults> = None;
    // The card style a `<w:pStyle>` of `Undertag` or `Analytic` (CardMirror's
    // paragraph ids) gives every run of the paragraph with no marker of its own.
    let mut para_style: Option<CardStyle> = None;
    // Position right after `<w:p...>`, the start of the inner content.
    let mut para_start_pos: usize = 0;
    let mut para_has_unsupported_content = false;
    // The `<w:drawing>` being read, if any: where its opening tag starts in
    // `xml`, and what's been read from inside it so far.
    let mut open_drawing: Option<(usize, Drawing)> = None;
    let mut open_table: Option<OpenTable> = None;
    let mut comments = CommentReader::default();

    let mut buf = Vec::new();

    loop {
        // Where the next event starts in `xml` — a drawing's opening tag
        // position, so the whole element can be sliced out verbatim.
        let event_start = reader.buffer_position() as usize;
        let event = reader.read_event_into(&mut buf)?;
        let event_end = reader.buffer_position() as usize;

        if let Some(table) = open_table.as_mut() {
            if table.read(&event, event_start..event_end, paragraphs.len()) {
                let table = open_table.take().expect("checked above");
                table.finish(xml, event_end, &mut paragraphs);
                buf.clear();
                continue;
            }
        } else if let (Event::Start(e), None) = (&event, &open_drawing) {
            if e.name().as_ref() == b"w:tbl" {
                open_table = Some(OpenTable::new(event_start, paragraphs.len()));
            }
        }

        // Inside a drawing nothing is document content (text boxes contain their own `<w:p>`).
        if open_drawing.is_some() {
            match &event {
                Event::Start(e) | Event::Empty(e) => {
                    if let Some((_, drawing)) = open_drawing.as_mut() {
                        read_drawing_attrs(e, drawing);
                    }
                }
                Event::End(e) if e.name().as_ref() == b"w:drawing" => {
                    let (start, mut drawing) = open_drawing.take().expect("checked is_some above");
                    drawing.xml = xml[start..reader.buffer_position() as usize].into();
                    if let (Some(run), Some(para)) = (current_run.as_mut(), current_para.as_mut()) {
                        push_object_run(para, run, |r| r.drawing = Some(drawing));
                        comments.placed.extend(run.comments.iter().cloned());
                    }
                }
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
            continue;
        }
        if let Event::Start(e) = &event {
            if e.name().as_ref() == b"w:drawing" {
                para_has_unsupported_content = true;
                open_drawing = Some((
                    event_start,
                    Drawing {
                        xml: "".into(),
                        embed: None,
                        cx: 0,
                        cy: 0,
                        new_media: None,
                    },
                ));
                buf.clear();
                continue;
            }
        }

        if let Event::Start(e) | Event::Empty(e) = &event {
            comments.read(e, current_para.as_mut());
        }

        match event {
            Event::Start(ref e) => {
                match e.name().as_ref() {
                    b"w:p" => {
                        current_para = Some(Paragraph {
                            list: None,
                            runs: Vec::new().into(),
                            heading: 0,
                            alignment: Alignment::default(),
                            ..Default::default()
                        });
                        para_has_box_border = false;
                        para_style = None;
                        current_style_defaults = None;
                        para_has_unsupported_content = false;
                        current_para_num_id = None;
                        current_para_ilvl = 0;
                        para_start_pos = reader.buffer_position() as usize;
                    }
                    b"w:pPr" => {
                        in_ppr = true;
                    }
                    b"w:numPr" if in_ppr => {
                        in_numpr = true;
                    }
                    b"w:pStyle" if in_ppr => {
                        if let Some(para) = current_para.as_mut() {
                            para_style = apply_para_style(e, para);
                            current_style_defaults = apply_paragraph_style_defaults(
                                e,
                                para,
                                styles,
                                &mut para_has_box_border,
                            );
                        }
                    }
                    b"w:jc" if in_ppr => {
                        if let Some(para) = current_para.as_mut() {
                            apply_para_alignment(e, para);
                        }
                    }
                    b"w:pBdr" if in_ppr => {
                        para_has_box_border = true;
                    }
                    b"w:r" => {
                        let mut run = Run {
                            box_format: para_has_box_border,
                            comments: comments.open.clone(),
                            ..Run::default()
                        };
                        if let Some(defaults) = &current_style_defaults {
                            run.bold = defaults.bold;
                            run.size = defaults.size;
                            run.underline = defaults.underline;
                            run.double_underline = defaults.double_underline;
                        }
                        current_run = Some(run);
                    }
                    b"w:rPr" => {
                        in_rpr = true;
                    }
                    b"w:t" => {
                        in_text = true;
                        // Detect xml:space="preserve" so whitespace is kept.
                        if let Some(run) = current_run.as_mut() {
                            for attr in e.attributes().flatten() {
                                if attr.key.as_ref() == b"xml:space"
                                    && attr.value.as_ref() == b"preserve"
                                {
                                    run.whitespace_preserve = true;
                                }
                            }
                        }
                    }
                    // Must be matched before the generic in_rpr arm.
                    b"w:rStyle" if in_rpr => {
                        if let Some(run) = current_run.as_mut() {
                            // Our marker ids aren't in styles.xml, so read them off the id.
                            apply_run_style_marker(e, run);
                            apply_run_character_style(e, run, styles);
                        }
                    }
                    // A note reference becomes its own run (`push_object_run`),
                    // so editing the paragraph keeps it.
                    b"w:footnoteReference" | b"w:endnoteReference" => {
                        match (note_ref(e), current_run.as_mut(), current_para.as_mut()) {
                            (Some(note), Some(run), Some(para)) => {
                                push_object_run(para, run, |r| r.footnote = Some(note))
                            }
                            _ => para_has_unsupported_content = true,
                        }
                    }
                    // Catch-all for run-property elements (w:b, w:u, etc.).
                    _ if in_rpr => {
                        if let Some(run) = current_run.as_mut() {
                            apply_run_prop(e, run);
                        }
                    }
                    other if UNSUPPORTED_INLINE_TAGS.contains(&other) => {
                        para_has_unsupported_content = true;
                    }
                    _ => {}
                }
            }
            Event::Empty(ref e) => {
                // Self-closing property tags — same logic as the Start arm for
                // pStyle and run properties; no end event follows.
                match e.name().as_ref() {
                    // `<w:p/>` (bare blank line) has no End event; without this arm blank lines are
                    // lost.
                    b"w:p" => {
                        paragraphs.push(Paragraph {
                            list: None,
                            runs: vec![Run::default()].into(),
                            heading: 0,
                            alignment: Alignment::default(),
                            ..Default::default()
                        });
                    }
                    b"w:pStyle" if in_ppr => {
                        if let Some(para) = current_para.as_mut() {
                            para_style = apply_para_style(e, para);
                            current_style_defaults = apply_paragraph_style_defaults(
                                e,
                                para,
                                styles,
                                &mut para_has_box_border,
                            );
                        }
                    }
                    b"w:jc" if in_ppr => {
                        if let Some(para) = current_para.as_mut() {
                            apply_para_alignment(e, para);
                        }
                    }
                    b"w:pBdr" if in_ppr => {
                        para_has_box_border = true;
                    }
                    b"w:ilvl" if in_numpr => {
                        if let Some(v) = e
                            .attributes()
                            .flatten()
                            .find_map(|a| {
                                (a.key.as_ref() == b"w:val")
                                    .then(|| std::str::from_utf8(&a.value).ok()?.parse().ok())
                            })
                            .flatten()
                        {
                            current_para_ilvl = v;
                        }
                    }
                    b"w:numId" if in_numpr => {
                        current_para_num_id = e
                            .attributes()
                            .flatten()
                            .find_map(|a| {
                                (a.key.as_ref() == b"w:val")
                                    .then(|| std::str::from_utf8(&a.value).ok()?.parse().ok())
                            })
                            .flatten();
                    }
                    b"w:rStyle" if in_rpr => {
                        if let Some(run) = current_run.as_mut() {
                            // Our marker ids aren't in styles.xml, so read them off the id.
                            apply_run_style_marker(e, run);
                            apply_run_character_style(e, run, styles);
                        }
                    }
                    // A note reference becomes its own run (`push_object_run`),
                    // so editing the paragraph keeps it.
                    b"w:footnoteReference" | b"w:endnoteReference" => {
                        match (note_ref(e), current_run.as_mut(), current_para.as_mut()) {
                            (Some(note), Some(run), Some(para)) => {
                                push_object_run(para, run, |r| r.footnote = Some(note))
                            }
                            _ => para_has_unsupported_content = true,
                        }
                    }
                    _ if in_rpr => {
                        if let Some(run) = current_run.as_mut() {
                            apply_run_prop(e, run);
                        }
                    }
                    other if UNSUPPORTED_INLINE_TAGS.contains(&other) => {
                        para_has_unsupported_content = true;
                    }
                    _ => {}
                }
            }
            Event::Text(ref e) => {
                if in_text {
                    if let Some(run) = current_run.as_mut() {
                        run.text.push_str(&e.decode()?);
                    }
                }
            }
            Event::GeneralRef(ref e) if in_text => {
                if let Some(run) = current_run.as_mut() {
                    if let Some(ch) = e.resolve_char_ref()? {
                        run.text.push(ch);
                    } else {
                        let name = e.decode()?;
                        let value =
                            quick_xml::escape::resolve_xml_entity(&name).ok_or_else(|| {
                                std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    format!("unknown XML entity: &{name};"),
                                )
                            })?;
                        run.text.push_str(value);
                    }
                }
            }
            Event::End(ref e) => {
                match e.name().as_ref() {
                    b"w:p" => {
                        if let Some(mut para) = current_para.take() {
                            if para_has_unsupported_content {
                                // Exclude the 6 bytes of `</w:p>`.
                                let para_end_pos = reader.buffer_position() as usize - 6;
                                para.unsupported_xml =
                                    Some(xml[para_start_pos..para_end_pos].to_string());
                            }
                            // Merge fragmented runs once at parse (keeps edits cheap), and derive
                            // card markers from heading levels for foreign documents.
                            if let Some(style) =
                                CardStyle::from_heading(para.heading).or(para_style)
                            {
                                for run in &mut para.runs {
                                    // Mark whitespace runs too, or the line can't merge back into
                                    // one run.
                                    if run.style.is_none() {
                                        run.style = Some(style);
                                    }
                                }
                            }
                            if let Some(num_id) = current_para_num_id {
                                para.list = list_item(numbering, num_id, current_para_ilvl);
                            }
                            crate::document::normalize::merge_adjacent_same_format_runs(
                                &mut para.runs,
                            );
                            // Every paragraph needs at least one run.
                            if para.runs.is_empty() {
                                para.runs.push(Run::default());
                            }
                            para.runs[0].comments.append(&mut comments.points);
                            paragraphs.push(para);
                        }
                        in_ppr = false;
                    }
                    b"w:pPr" => {
                        in_ppr = false;
                    }
                    b"w:numPr" => {
                        in_numpr = false;
                    }
                    b"w:r" => {
                        // Flush the completed run into the current paragraph.
                        if let (Some(run), Some(para)) = (current_run.take(), current_para.as_mut())
                        {
                            comments.placed_on(&run);
                            para.runs.push(run);
                        }
                        in_rpr = false;
                        in_text = false;
                    }
                    b"w:rPr" => {
                        in_rpr = false;
                    }
                    b"w:t" => {
                        in_text = false;
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    // A document needs at least one paragraph.
    if paragraphs.is_empty() {
        paragraphs.push(Paragraph {
            list: None,
            runs: vec![Run::default()].into(),
            heading: 0,
            alignment: Alignment::default(),
            ..Default::default()
        });
    }

    Ok(paragraphs)
}

/// Style alignment/box/run properties are defaults; direct formatting overrides them.
fn apply_paragraph_style_defaults(
    e: &BytesStart,
    para: &mut Paragraph,
    styles: &HashMap<String, StyleDefaults>,
    para_has_box_border: &mut bool,
) -> Option<StyleDefaults> {
    let style_id = e.attributes().flatten().find_map(|attr| {
        (attr.key.as_ref() == b"w:val").then(|| String::from_utf8_lossy(&attr.value).into_owned())
    })?;
    let defaults = styles.get(&style_id)?.clone();
    if let Some(alignment) = defaults.alignment {
        para.alignment = alignment;
    }
    if defaults.box_format {
        *para_has_box_border = true;
    }
    Some(defaults)
}

/// Sets `heading` from the style name; returns the card style for `Undertag`/`Analytic`.
fn apply_para_style(e: &BytesStart, para: &mut Paragraph) -> Option<CardStyle> {
    // Casing of style names varies.
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == b"w:val" {
            let val = String::from_utf8_lossy(&attr.value).to_lowercase();
            if val.starts_with("heading") {
                // The digit suffix is the heading level (1–9).
                if let Some(n) = val.chars().last().and_then(|c| c.to_digit(10)) {
                    para.heading = n as u8;
                }
            }
            match attr.value.as_ref() {
                b"Undertag" => return Some(CardStyle::Undertag),
                b"Analytic" => return Some(CardStyle::Analytic),
                _ => {}
            }
        }
    }
    None
}

/// OOXML spells justify as `"both"`.
fn apply_para_alignment(e: &BytesStart, para: &mut Paragraph) {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == b"w:val" {
            para.alignment = match attr.value.as_ref() {
                b"center" => Alignment::Center,
                b"right" => Alignment::Right,
                b"both" => Alignment::Justify,
                _ => Alignment::Left,
            };
        }
    }
}

/// OOXML toggle: absent `w:val` means on; "0"/"false"/"none" turn an inherited property off.
fn on_off_attr_is_true(e: &BytesStart) -> bool {
    !e.attributes().flatten().any(|attr| {
        attr.key.as_ref() == b"w:val" && matches!(attr.value.as_ref(), b"0" | b"false" | b"none")
    })
}

fn apply_run_style_marker(e: &BytesStart, run: &mut Run) {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == b"w:val" {
            if let Ok(val) = std::str::from_utf8(attr.value.as_ref()) {
                if let Some(style) = CardStyle::from_style_id(val) {
                    run.style = Some(style);
                }
            }
        }
    }
}

/// Character-style formatting as the run's baseline; later direct properties win. `box_format` is
/// OR'd to keep a paragraph border.
fn apply_run_character_style(
    e: &BytesStart,
    run: &mut Run,
    styles: &HashMap<String, StyleDefaults>,
) {
    let Some(style_id) = e.attributes().flatten().find_map(|attr| {
        (attr.key.as_ref() == b"w:val").then(|| String::from_utf8_lossy(&attr.value).into_owned())
    }) else {
        return;
    };
    let Some(defaults) = styles.get(&style_id) else {
        return;
    };
    run.bold = defaults.bold;
    run.size = defaults.size;
    run.underline = defaults.underline;
    run.double_underline = defaults.double_underline;
    run.box_format = run.box_format || defaults.box_format;
    if defaults.emphasis_boxed {
        run.emphasis_boxed = true;
        run.emphasis = true;
    }
    // Read off the id: an unboxed Emphasis is still Emphasis.
    if style_id == "Emphasis" {
        run.emphasis = true;
    }
}

/// The only `w:highlight` values Word accepts (ST_HighlightColor); others are written as shading.
/// Must match `highlight_color_hex`.
pub(crate) const WORD_HIGHLIGHT_NAMES: [&str; 16] = [
    "yellow",
    "green",
    "cyan",
    "magenta",
    "blue",
    "red",
    "darkBlue",
    "darkCyan",
    "darkGreen",
    "darkMagenta",
    "darkRed",
    "darkYellow",
    "darkGray",
    "lightGray",
    "black",
    "white",
];

/// The `<w:rPr>` inner XML for one run. Split out of `write_docx` so the
/// highlight-vs-shading branch below can be tested directly.
fn run_props_xml(run: &Run) -> String {
    let mut out = String::new();
    // A run gets one `<w:rStyle>`, first in `<w:rPr>`; a card marker beats Emphasis, whose look is
    // in the direct properties.
    let rstyle = run
        .style
        .and_then(|s| s.docx_rstyle_id())
        .or(run.emphasis.then_some("Emphasis"));
    if let Some(style) = rstyle {
        out.push_str(&format!("<w:rStyle w:val=\"{style}\"/>",));
    }
    if run.bold {
        out.push_str("<w:b/>");
    }
    if run.italic {
        out.push_str("<w:i/>");
    }
    if run.strikethrough {
        out.push_str("<w:strike/>");
    }
    if run.double_underline {
        out.push_str("<w:u w:val=\"double\"/>");
    } else if run.underline {
        out.push_str("<w:u w:val=\"single\"/>");
    }
    if run.emphasis_boxed {
        // `<w:bdr>` must precede `<w:shd>` (CT_RPr order) or Word drops it. Values match Verbatim's
        // Emphasis.
        out.push_str("<w:bdr w:val=\"single\" w:sz=\"12\" w:space=\"0\" w:color=\"auto\"/>");
    }
    if run.highlight {
        // Other colors go out as shading; `w:highlight` would be dropped.
        if WORD_HIGHLIGHT_NAMES.contains(&run.highlight_color.as_str()) {
            out.push_str(&format!(
                "<w:highlight w:val=\"{}\"/>",
                escape_xml_attr(&run.highlight_color)
            ));
        } else {
            out.push_str(&format!(
                "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>",
                escape_xml_attr(&run.highlight_color),
            ));
        }
    }
    if run.size > 0 {
        out.push_str(&format!("<w:sz w:val=\"{}\"/>", run.size));
    }
    // After `<w:sz>` (and `<w:shd>`), per CT_RPr's order.
    if let Some(v) = run.vert_align.docx_val() {
        out.push_str(&format!("<w:vertAlign w:val=\"{v}\"/>"));
    }
    if let Some(font) = &run.font {
        // Both, or Word leaves accented letters and curly quotes in the default font.
        let font = escape_xml_attr(font);
        out.push_str(&format!(
            "<w:rFonts w:ascii=\"{font}\" w:hAnsi=\"{font}\"/>"
        ));
    }
    if let Some(color) = &run.color {
        out.push_str(&format!("<w:color w:val=\"{}\"/>", escape_xml_attr(color)));
    }
    // Custom markers (ignored by Word) keep emphasis flags when the rStyle slot is taken.
    if run.emphasis {
        out.push_str("<w:vimbatimEmphasis/>");
    }
    if run.emphasis_boxed {
        out.push_str("<w:vimbatimEmphasisBox/>");
    }
    out
}

/// Attribute value with entities resolved; the writer escapes, so raw text would double-escape on
/// every save.
fn attr_value(attr: &quick_xml::events::attributes::Attribute) -> String {
    attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
        .map(|v| v.into_owned())
        .unwrap_or_else(|_| String::from_utf8_lossy(&attr.value).into_owned())
}

/// The font for Latin text: `w:ascii`, or `w:hAnsi` when that is all the file gives.
/// ponytail: theme fonts (`w:asciiTheme`) read as "no font"; resolve them through theme1.xml if the
/// app's own body font shouldn't win in those documents.
fn rfonts_name(e: &BytesStart) -> Option<String> {
    attr_named(e, b"w:ascii").or_else(|| attr_named(e, b"w:hAnsi"))
}

fn apply_run_prop(e: &BytesStart, run: &mut Run) {
    match e.name().as_ref() {
        b"w:b" => {
            run.bold = on_off_attr_is_true(e);
        }
        b"w:i" => {
            run.italic = on_off_attr_is_true(e);
        }
        b"w:strike" => {
            run.strikethrough = on_off_attr_is_true(e);
        }
        b"w:u" => {
            if !on_off_attr_is_true(e) {
                run.underline = false;
                run.double_underline = false;
            } else {
                let is_double = e
                    .attributes()
                    .flatten()
                    .any(|attr| attr.key.as_ref() == b"w:val" && attr.value.as_ref() == b"double");
                run.double_underline = is_double;
                run.underline = !is_double;
            }
        }
        b"w:highlight" => {
            run.highlight = true;
            for attr in e.attributes().flatten() {
                if attr.key.as_ref() == b"w:val" {
                    run.highlight_color = attr_value(&attr);
                }
            }
        }
        // Shading as highlight; `auto` and non-hex fills are ignored.
        b"w:shd" => {
            for attr in e.attributes().flatten() {
                if attr.key.as_ref() == b"w:fill" {
                    let fill = attr_value(&attr);
                    if fill.len() == 6 && fill.chars().all(|c| c.is_ascii_hexdigit()) {
                        run.highlight = true;
                        run.highlight_color = fill.to_lowercase();
                    }
                }
            }
        }
        b"w:sz" => {
            for attr in e.attributes().flatten() {
                if attr.key.as_ref() == b"w:val" {
                    if let Ok(s) = std::str::from_utf8(&attr.value) {
                        run.size = s.parse().unwrap_or(0);
                    }
                }
            }
        }
        b"w:rFonts" => run.font = rfonts_name(e).or(run.font.take()),
        // `w:val="auto"` means "inherit the default" — treated the same as
        // the attribute being absent, so `color` stays `None`.
        b"w:color" => {
            for attr in e.attributes().flatten() {
                if attr.key.as_ref() == b"w:val" {
                    let val = attr_value(&attr);
                    if val != "auto" {
                        run.color = Some(val);
                    }
                }
            }
        }
        b"w:vertAlign" => {
            for attr in e.attributes().flatten() {
                if attr.key.as_ref() == b"w:val" {
                    run.vert_align = VertAlign::from_docx_val(&attr_value(&attr));
                }
            }
        }
        b"w:vimbatimEmphasis" => {
            run.emphasis = true;
        }
        b"w:vimbatimEmphasisBox" => {
            run.emphasis_boxed = true;
        }
        b"w:bdr" => {
            // OOXML: w:val="none" or w:val="nil" explicitly cancels an inherited border.
            // Otherwise, the border is present and we set emphasis_boxed/emphasis.
            let mut has_cancel_value = false;
            for attr in e.attributes().flatten() {
                if attr.key.as_ref() == b"w:val" {
                    let val = String::from_utf8_lossy(&attr.value);
                    if val == "none" || val == "nil" {
                        has_cancel_value = true;
                    }
                    break;
                }
            }
            if has_cancel_value {
                // Explicit cancellation: clear the box
                run.emphasis_boxed = false;
                run.emphasis = false;
            } else {
                // Border is present (no w:val attribute, or w:val is not "none"/"nil")
                run.emphasis_boxed = true;
                run.emphasis = true;
            }
        }
        _ => {}
    }
}

/// (kind, numFmt, lvlText, font) in `abstractNumId` order 0-12; order must stay stable across
/// saves.
pub(crate) const LIST_KIND_TABLE: [(ListKind, &str, &str, Option<&str>); 13] = [
    (ListKind::BulletSolid, "bullet", "\u{f0b7}", Some("Symbol")),
    (ListKind::BulletHollow, "bullet", "o", Some("Courier New")),
    (
        ListKind::BulletSolidBox,
        "bullet",
        "\u{f0a7}",
        Some("Wingdings"),
    ),
    (
        ListKind::BulletDiamond,
        "bullet",
        "\u{f076}",
        Some("Wingdings"),
    ),
    (
        ListKind::BulletArrow,
        "bullet",
        "\u{f0d8}",
        Some("Wingdings"),
    ),
    (
        ListKind::BulletCheckmark,
        "bullet",
        "\u{f0fc}",
        Some("Wingdings"),
    ),
    (ListKind::NumberDecimalDot, "decimal", "%1.", None),
    (ListKind::NumberDecimalParen, "decimal", "%1)", None),
    (ListKind::NumberUpperRoman, "upperRoman", "%1.", None),
    (ListKind::NumberUpperLetter, "upperLetter", "%1.", None),
    (ListKind::NumberLowerLetterParen, "lowerLetter", "%1)", None),
    (ListKind::NumberLowerLetterDot, "lowerLetter", "%1.", None),
    (ListKind::NumberLowerRoman, "lowerRoman", "%1.", None),
];

fn abstract_num_id_for(kind: ListKind) -> u32 {
    LIST_KIND_TABLE
        .iter()
        .position(|(k, ..)| *k == kind)
        .unwrap() as u32
}

/// `ind_left`/`ind_hanging` are twips (1/20 pt).
fn build_lvl_xml(
    ilvl: u8,
    num_fmt: &str,
    lvl_text: &str,
    font: Option<&str>,
    ind_left: u32,
    ind_hanging: u32,
) -> String {
    let font_xml = match font {
        Some(f) => {
            let f = escape_xml_attr(f);
            format!("<w:rFonts w:ascii=\"{f}\" w:hAnsi=\"{f}\"/>")
        }
        None => String::new(),
    };
    format!(
        "<w:lvl w:ilvl=\"{ilvl}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{num_fmt}\"/><w:lvlText w:val=\"{lvl_text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{ind_left}\" w:hanging=\"{ind_hanging}\"/></w:pPr><w:rPr>{font_xml}</w:rPr></w:lvl>",
    )
}

/// Levels 1-8 of every list style (from Word's own files): bullets cycle `o`, U+F0A7, U+F0B7;
/// numbers cycle lowerLetter, lowerRoman, decimal, regardless of level 0. Hanging is 360, but 180
/// at lowerRoman.
fn cascade_level_xml(ilvl: u8, is_bullet: bool) -> String {
    let ind_left = 720 * (ilvl as u32 + 1);
    let cascade_pos = (ilvl - 1) % 3; // ilvl 1,4,7 -> 0; 2,5,8 -> 1; 3,6 -> 2
    if is_bullet {
        let (lvl_text, font) = match cascade_pos {
            0 => ("o", "Courier New"),
            1 => ("\u{f0a7}", "Wingdings"),
            _ => ("\u{f0b7}", "Symbol"),
        };
        build_lvl_xml(ilvl, "bullet", lvl_text, Some(font), ind_left, 360)
    } else {
        let (num_fmt, hanging) = match cascade_pos {
            0 => ("lowerLetter", 360),
            1 => ("lowerRoman", 180),
            _ => ("decimal", 360),
        };
        build_lvl_xml(
            ilvl,
            num_fmt,
            &format!("%{}.", ilvl + 1),
            None,
            ind_left,
            hanging,
        )
    }
}

fn build_abstract_num_xml(
    id: u32,
    kind: ListKind,
    num_fmt: &str,
    lvl_text: &str,
    font: Option<&str>,
) -> String {
    let mut out = format!("<w:abstractNum w:abstractNumId=\"{id}\">");
    out.push_str(&build_lvl_xml(0, num_fmt, lvl_text, font, 720, 360));
    for ilvl in 1..=8u8 {
        out.push_str(&cascade_level_xml(ilvl, kind.is_bullet()));
    }
    out.push_str("</w:abstractNum>");
    out
}

/// One `numId` per contiguous run of the same `ListKind`, as Word does; a shared id would collapse
/// different styles. Used by both numbering.xml and document.xml.
fn assign_list_num_ids(paragraphs: &[Paragraph]) -> HashMap<usize, u32> {
    let mut assignment = HashMap::new();
    let mut next_num_id = 1u32;
    let mut i = 0;
    while i < paragraphs.len() {
        let Some(item) = paragraphs[i].list else {
            i += 1;
            continue;
        };
        while i < paragraphs.len()
            && paragraphs[i].list.map(|current| current.kind) == Some(item.kind)
        {
            assignment.insert(i, next_num_id);
            i += 1;
        }
        next_num_id += 1;
    }
    assignment
}

/// styles.xml for a new file: Normal plus Heading1-4 aliased Pocket/Hat/Block/Tag, modelled on
/// Verbatim's, without theme references a minimal package can't resolve.
impl NewDocStyle {
    /// Built from user settings, not Verbatim's numbers. No rFonts: the app has no default font.
    /// `w:line` is in 240ths.
    fn doc_defaults_xml(&self) -> String {
        let line = (self.line_spacing * 240.0).round().max(1.0) as u32;
        format!(
            "<w:docDefaults>\
<w:rPrDefault><w:rPr><w:sz w:val=\"{sz}\"/><w:szCs w:val=\"{sz}\"/></w:rPr></w:rPrDefault>\
<w:pPrDefault><w:pPr><w:spacing w:after=\"0\" w:line=\"{line}\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault>\
</w:docDefaults>",
            sz = self.normal_size,
        )
    }
}

/// Always written: the resave path can't add styles.xml later, and without it Word ignores the
/// heading styles.
fn build_new_doc_styles_xml(style: NewDocStyle) -> String {
    // `<w:docDefaults>` must lead `<w:styles>`.
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
{doc_defaults}\
<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>\
<w:style w:type=\"character\" w:default=\"1\" w:styleId=\"DefaultParagraphFont\">\
<w:name w:val=\"Default Paragraph Font\"/><w:semiHidden/><w:unhideWhenUsed/></w:style>",
        doc_defaults = style.doc_defaults_xml(),
    );
    // (alias, level, size in half-points, centered, underline, page break). Page breaks mirror
    // Verbatim.
    let kinds: [(&str, u8, u16, bool, Option<&str>, bool, u16); 4] = [
        ("Pocket", 1, style.pocket_size, true, None, true, 240),
        ("Hat", 2, style.hat_size, true, Some("double"), true, 40),
        ("Block", 3, style.block_size, true, Some("single"), true, 40),
        ("Tag", 4, style.tag_size, false, None, false, 40),
    ];
    for (alias, level, size, centered, underline, page_break, space_before) in kinds {
        let mut ppr = String::from("<w:keepNext/><w:keepLines/>");
        if page_break {
            ppr.push_str("<w:pageBreakBefore/>");
        }
        if alias == "Pocket" {
            ppr.push_str(
                // CT_PBdr order is top, left, bottom, right; Word drops out-of-order borders.
                "<w:pBdr>\
                <w:top w:val=\"single\" w:sz=\"24\" w:space=\"1\" w:color=\"auto\"/>\
                <w:left w:val=\"single\" w:sz=\"24\" w:space=\"4\" w:color=\"auto\"/>\
                <w:bottom w:val=\"single\" w:sz=\"24\" w:space=\"1\" w:color=\"auto\"/>\
                <w:right w:val=\"single\" w:sz=\"24\" w:space=\"4\" w:color=\"auto\"/>\
                </w:pBdr>",
            );
        }
        // `w:after="0"` with a small `w:before`, as Verbatim has it: card
        // styles sit tight against the text they head.
        ppr.push_str(&format!(
            "<w:spacing w:before=\"{space_before}\" w:after=\"0\"/>"
        ));
        if centered {
            ppr.push_str("<w:jc w:val=\"center\"/>");
        }
        ppr.push_str(&format!("<w:outlineLvl w:val=\"{}\"/>", level - 1));

        let mut rpr = format!("<w:b/><w:sz w:val=\"{size}\"/>");
        if let Some(u) = underline {
            rpr.push_str(&format!("<w:u w:val=\"{u}\"/>"));
        }

        // `<w:link>` must name an existing style, so each `HeadingNChar` is emitted too.
        out.push_str(&format!(
            "<w:style w:type=\"paragraph\" w:styleId=\"Heading{level}\">\
            <w:name w:val=\"heading {level}\"/><w:aliases w:val=\"{alias}\"/>\
            <w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/>\
            <w:link w:val=\"Heading{level}Char\"/><w:qFormat/>\
            <w:pPr>{ppr}</w:pPr><w:rPr>{rpr}</w:rPr></w:style>\
            <w:style w:type=\"character\" w:styleId=\"Heading{level}Char\">\
            <w:name w:val=\"Heading {level} Char\"/><w:aliases w:val=\"{alias} Char\"/>\
            <w:basedOn w:val=\"DefaultParagraphFont\"/><w:link w:val=\"Heading{level}\"/>\
            <w:rPr>{rpr}</w:rPr></w:style>",
        ));
    }

    // Verbatim's Cite id; explicitly not underlined.
    out.push_str(&format!(
        "<w:style w:type=\"character\" w:styleId=\"Style13ptBold\">\
        <w:name w:val=\"Style 13 pt Bold\"/><w:aliases w:val=\"Cite\"/>\
        <w:basedOn w:val=\"DefaultParagraphFont\"/><w:qFormat/>\
        <w:rPr><w:b/><w:bCs/><w:sz w:val=\"{cite}\"/><w:u w:val=\"none\"/></w:rPr></w:style>",
        cite = style.cite_size,
    ));

    // Verbatim's Emphasis id, defined from this app's Emphasis settings.
    let mut emphasis_rpr = String::new();
    if style.emphasis_bold {
        emphasis_rpr.push_str("<w:b/>");
    }
    if style.emphasis_underline {
        emphasis_rpr.push_str("<w:u w:val=\"single\"/>");
    }
    if let Some(size) = style.emphasis_size {
        emphasis_rpr.push_str(&format!("<w:sz w:val=\"{size}\"/>"));
    }
    if style.emphasis_box {
        // Same run border Verbatim's own Emphasis style carries, and the same
        // one `run_props_xml` writes directly onto the run.
        emphasis_rpr
            .push_str("<w:bdr w:val=\"single\" w:sz=\"12\" w:space=\"0\" w:color=\"auto\"/>");
    }
    out.push_str(&format!(
        "<w:style w:type=\"character\" w:styleId=\"Emphasis\">\
        <w:name w:val=\"Emphasis\"/><w:basedOn w:val=\"DefaultParagraphFont\"/><w:qFormat/>\
        <w:rPr>{emphasis_rpr}</w:rPr></w:style>",
    ));

    // App-specific id, so it must be defined here. Colour stays in direct formatting.
    out.push_str(&format!(
        "<w:style w:type=\"character\" w:styleId=\"VimbatimAnalytic\">\
        <w:name w:val=\"Analytic\"/><w:basedOn w:val=\"DefaultParagraphFont\"/><w:qFormat/>\
        <w:rPr><w:b/><w:sz w:val=\"{tag}\"/></w:rPr></w:style>",
        tag = style.tag_size,
    ));

    out.push_str("</w:styles>");
    out
}

/// `None` when there is no list, and the part is then omitted.
#[cfg(test)]
fn build_numbering_xml(paragraphs: &[Paragraph]) -> Option<String> {
    plan_numbering(paragraphs, None).xml
}

/// numbering.xml for a save, and the id the document's own lists count up from.
#[derive(Default)]
struct NumberingPlan {
    xml: Option<String>,
    num_base: u32,
}

/// XML written back verbatim, whose list ids point into the source's numbering.xml.
pub(crate) fn raw_xml(para: &Paragraph) -> Option<&str> {
    let row = para.table.as_ref().map(|row| &*row.xml);
    row.or(para.unsupported_xml.as_deref())
}

/// Where each comment's range starts and ends: its first and last (paragraph, run).
struct CommentWriter<'p> {
    spans: HashMap<&'p str, ((usize, usize), (usize, usize))>,
    /// Preserved XML that carries comment elements of its own.
    raw: Vec<&'p str>,
    /// Comments whose last text is in a table; closed in the next paragraph.
    unclosed: Vec<&'p str>,
}

impl<'p> CommentWriter<'p> {
    fn new(paragraphs: &'p [Paragraph]) -> Self {
        let mut spans = HashMap::new();
        for (p, para) in paragraphs.iter().enumerate() {
            for (r, run) in para.runs.iter().enumerate() {
                for id in &run.comments {
                    spans
                        .entry(id.as_str())
                        .and_modify(|(_, last)| *last = (p, r))
                        .or_insert(((p, r), (p, r)));
                }
            }
        }
        let raw = paragraphs.iter().filter_map(raw_xml);
        CommentWriter {
            spans,
            raw: raw.filter(|xml| xml.contains("<w:comment")).collect(),
            unclosed: Vec::new(),
        }
    }

    fn in_raw(&self, tag: &str, id: &str) -> bool {
        let element = format!("<w:{tag} w:id=\"{}\"", escape_xml_attr(id));
        self.raw.iter().any(|xml| xml.contains(&element))
    }

    fn start(&self, out: &mut String, run: &Run, at: (usize, usize)) {
        for id in &run.comments {
            if self.spans[id.as_str()].0 == at && !self.in_raw("commentRangeStart", id) {
                let id = escape_xml_attr(id);
                out.push_str(&format!("<w:commentRangeStart w:id=\"{id}\"/>"));
            }
        }
    }

    fn close(&self, out: &mut String, id: &str) {
        let attr = escape_xml_attr(id);
        if !self.in_raw("commentRangeEnd", id) {
            out.push_str(&format!("<w:commentRangeEnd w:id=\"{attr}\"/>"));
        }
        if !self.in_raw("commentReference", id) {
            out.push_str(&format!(
                "<w:r><w:rPr><w:rStyle w:val=\"CommentReference\"/></w:rPr><w:commentReference w:id=\"{attr}\"/></w:r>"
            ));
        }
    }

    fn end(&self, out: &mut String, run: &Run, at: (usize, usize)) {
        for id in &run.comments {
            if self.spans[id.as_str()].1 == at {
                self.close(out, id);
            }
        }
    }

    fn close_leftover(&mut self, out: &mut String) {
        for id in std::mem::take(&mut self.unclosed) {
            self.close(out, id);
        }
    }
}

fn plan_numbering_in_zip(raw_zip: &[u8], paragraphs: &[Paragraph]) -> NumberingPlan {
    let raw_lists = paragraphs
        .iter()
        .filter_map(raw_xml)
        .any(|xml| xml.contains("<w:numId "));
    let source = raw_lists
        .then(|| {
            let mut archive = ZipArchive::new(std::io::Cursor::new(raw_zip)).ok()?;
            let mut xml = String::new();
            let mut part = archive.by_name("word/numbering.xml").ok()?;
            part.read_to_string(&mut xml).ok()?;
            Some(xml)
        })
        .flatten();
    plan_numbering(paragraphs, source.as_deref())
}

/// `source` is the original numbering.xml, kept (with ours appended under fresh ids) when raw XML
/// still refers to it.
/// ponytail: each open-and-save of such a file adds the used lists again; prune unreferenced
/// `<w:num>`s if that ever adds up.
fn plan_numbering(paragraphs: &[Paragraph], source: Option<&str>) -> NumberingPlan {
    let source = source.filter(|xml| xml.contains("</w:numbering>"));
    let has_lists = paragraphs.iter().any(|p| p.list.is_some());
    if !has_lists {
        return NumberingPlan {
            xml: source.map(str::to_string),
            num_base: 0,
        };
    }
    let next_free = |attr: &str| {
        let ids = source.into_iter().flat_map(|xml| xml.split(attr).skip(1));
        ids.filter_map(|rest| rest.split('"').next()?.parse::<u32>().ok())
            .max()
            .map_or(0, |id| id + 1)
    };
    let abstract_base = next_free("w:abstractNumId=\"");
    // Ours start at base + 1.
    let num_base = next_free("w:numId=\"").saturating_sub(1);

    // Each numId's kind, plus the first differing marker seen at each level.
    // ponytail: two lists that touch and differ only below level 0 share the first one's markers.
    let mut nums: std::collections::BTreeMap<u32, (ListKind, [Option<ListKind>; 9])> =
        Default::default();
    let assigned = assign_list_num_ids(paragraphs);
    for (i, item) in paragraphs
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((i, p.list?)))
    {
        let (_, markers) = nums.entry(assigned[&i]).or_insert((item.kind, [None; 9]));
        let slot = &mut markers[usize::from(item.level.min(8))];
        *slot = slot.or(item.marker);
    }

    let mut abstracts = String::new();
    for (id, (kind, num_fmt, lvl_text, font)) in LIST_KIND_TABLE.iter().enumerate() {
        if source.is_none() || nums.values().any(|(k, _)| k == kind) {
            let id = abstract_base + id as u32;
            abstracts.push_str(&build_abstract_num_xml(id, *kind, num_fmt, lvl_text, *font));
        }
    }
    let mut num_xml = String::new();
    for (id, (kind, markers)) in nums {
        num_xml.push_str(&format!(
            "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"{}\"/>",
            num_base + id,
            abstract_base + abstract_num_id_for(kind),
        ));
        for (level, marker) in markers.into_iter().enumerate() {
            let Some(marker) = marker else { continue };
            let (_, num_fmt, lvl_text, font) =
                LIST_KIND_TABLE[abstract_num_id_for(marker) as usize];
            let text = lvl_text.replace("%1", &format!("%{}", level + 1));
            let left = 720 * (level as u32 + 1);
            num_xml.push_str(&format!(
                "<w:lvlOverride w:ilvl=\"{level}\">{}</w:lvlOverride>",
                build_lvl_xml(level as u8, num_fmt, &text, font, left, 360),
            ));
        }
        num_xml.push_str("</w:num>");
    }

    let xml = match source {
        None => format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:numbering xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">{abstracts}{num_xml}</w:numbering>",
        ),
        Some(source) => {
            // The schema wants every abstractNum before the first num.
            let end = source.rfind("</w:numbering>").expect("filtered above");
            let nums_end = source.find("<w:numIdMacAtCleanup").unwrap_or(end);
            let first_num = source.find("<w:num ").unwrap_or(nums_end);
            format!(
                "{}{abstracts}{}{num_xml}{}",
                &source[..first_num],
                &source[first_num..nums_end],
                &source[nums_end..],
            )
        }
    };
    NumberingPlan {
        xml: Some(xml),
        num_base,
    }
}

#[cfg(test)]
fn rebuild_document_xml(preamble: &str, sect_pr: &str, paragraphs: &[Paragraph]) -> String {
    rebuild_document_xml_with(preamble, sect_pr, paragraphs, &[], 0)
}

/// `rebuild_document_xml`, with each inserted picture pointing at the
/// relationship `media` gives it.
fn rebuild_document_xml_with(
    preamble: &str,
    sect_pr: &str,
    paragraphs: &[Paragraph],
    media: &[NewPart],
    num_base: u32,
) -> String {
    let mut out = String::with_capacity(preamble.len() + sect_pr.len() + paragraphs.len() * 200);
    out.push_str(preamble);
    out.push_str("<w:body>");

    let list_num_ids = assign_list_num_ids(paragraphs);
    let mut comments = CommentWriter::new(paragraphs);
    let mut open_table: Option<&std::sync::Arc<TableShell>> = None;
    for (para_index, para) in paragraphs.iter().enumerate() {
        let table = para.table.as_ref().map(|row| &row.table);
        let same_table = match (open_table, table) {
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same_table {
            out.push_str(open_table.map_or("", |t| &t.close));
            out.push_str(table.map_or("", |t| &t.open));
            open_table = table;
        }
        if let Some(raw) = raw_xml(para) {
            for (r, run) in para.runs.iter().enumerate() {
                comments.start(&mut out, run, (para_index, r));
            }
            if table.is_some() {
                out.push_str(raw);
                for (r, run) in para.runs.iter().enumerate() {
                    for id in &run.comments {
                        if comments.spans[id.as_str()].1 == (para_index, r) {
                            comments.unclosed.push(id);
                        }
                    }
                }
                continue;
            }
            out.push_str("<w:p>");
            out.push_str(raw);
            comments.close_leftover(&mut out);
            for (r, run) in para.runs.iter().enumerate() {
                comments.end(&mut out, run, (para_index, r));
            }
            out.push_str("</w:p>");
            continue;
        }
        out.push_str("<w:p>");
        let mut ppr = String::new();
        if para.heading != 0 {
            // styleId matching is case-sensitive: "heading1" silently falls back to Normal.
            ppr.push_str(&format!("<w:pStyle w:val=\"Heading{}\"/>", para.heading));
        }
        // ponytail: a list item keeps its ListParagraph pStyle (only one is
        // allowed); its undertag look still comes from the runs' UndertagChar.
        else if para.list.is_none() && is_undertag(para) {
            ppr.push_str("<w:pStyle w:val=\"Undertag\"/>");
        }
        match para.alignment {
            Alignment::Center => ppr.push_str("<w:jc w:val=\"center\"/>"),
            Alignment::Right => ppr.push_str("<w:jc w:val=\"right\"/>"),
            Alignment::Justify => ppr.push_str("<w:jc w:val=\"both\"/>"),
            Alignment::Left => {}
        }
        if para.runs.iter().any(|r| r.box_format) {
            // Matches Verbatim's Pocket box: sz in eighths of a point (24 = 3pt), space 1
            // top/bottom and 4 left/right, CT_PBdr child order, `auto` color.
            ppr.push_str(
                "<w:pBdr>\
                <w:top w:val=\"single\" w:sz=\"24\" w:space=\"1\" w:color=\"auto\"/>\
                <w:left w:val=\"single\" w:sz=\"24\" w:space=\"4\" w:color=\"auto\"/>\
                <w:bottom w:val=\"single\" w:sz=\"24\" w:space=\"1\" w:color=\"auto\"/>\
                <w:right w:val=\"single\" w:sz=\"24\" w:space=\"4\" w:color=\"auto\"/>\
                </w:pBdr>",
            );
        }
        // `<w:pStyle>` isn't repeatable, so a heading wins over a list.
        if para.heading == 0 {
            if let Some(item) = para.list {
                if let Some(num_id) = list_num_ids.get(&para_index) {
                    // Matches Lists.docx exactly, where every list-item
                    // paragraph carries both — not <w:numPr> alone.
                    ppr.push_str("<w:pStyle w:val=\"ListParagraph\"/>");
                    ppr.push_str(&format!(
                        "<w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{}\"/></w:numPr>",
                        item.level,
                        num_base + num_id,
                    ));
                }
            }
        }
        if !ppr.is_empty() {
            out.push_str("<w:pPr>");
            out.push_str(&ppr);
            out.push_str("</w:pPr>");
        }
        comments.close_leftover(&mut out);
        for (run_index, run) in para.runs.iter().enumerate() {
            comments.start(&mut out, run, (para_index, run_index));
            let has_props = run.bold || run.italic || run.underline || run.double_underline
                || run.strikethrough || run.highlight || run.size > 0 || run.font.is_some()
                || run.color.is_some()
                || run.vert_align != VertAlign::Baseline
                // A style marker alone needs `<w:rPr>` only if it emits an rStyle.
                || run.style.and_then(|s| s.docx_rstyle_id()).is_some()
                || run.emphasis || run.emphasis_boxed;
            let props = if has_props {
                run_props_xml(run)
            } else {
                String::new()
            };
            let rpr = if has_props {
                format!("<w:rPr>{props}</w:rPr>")
            } else {
                String::new()
            };
            // A note reference is its own run; text typed into it goes in plain runs around it.
            if let Some(note) = &run.footnote {
                for (i, piece) in run.text.split(OBJECT_CHAR).enumerate() {
                    if i > 0 {
                        out.push_str(&note_reference_xml(note, &props));
                    }
                    if !piece.is_empty() {
                        out.push_str("<w:r>");
                        out.push_str(&rpr);
                        push_run_text(&mut out, piece);
                        out.push_str("</w:r>");
                    }
                }
                comments.end(&mut out, run, (para_index, run_index));
                continue;
            }
            out.push_str("<w:r>");
            out.push_str(&rpr);
            match &run.drawing {
                // A picture writes its original `<w:drawing>` where its
                // object character sits.
                Some(drawing) => {
                    // An inserted picture's template has an empty `r:embed`
                    // until this save gives it its relationship.
                    let new_rel = drawing
                        .new_media
                        .as_ref()
                        .and_then(|m| media.iter().find(|p| std::sync::Arc::ptr_eq(&p.media, m)));
                    let xml = match new_rel {
                        Some(p) => drawing
                            .xml
                            .replace("r:embed=\"\"", &format!("r:embed=\"{}\"", p.rel_id))
                            .into(),
                        None => std::borrow::Cow::Borrowed(&*drawing.xml),
                    };
                    for (i, piece) in run.text.split(OBJECT_CHAR).enumerate() {
                        if i > 0 {
                            out.push_str(&xml);
                        }
                        if !piece.is_empty() {
                            push_run_text(&mut out, piece);
                        }
                    }
                }
                // An object character with no picture behind it (pasted from
                // outside) has nothing to write.
                None if run.text.contains(OBJECT_CHAR) => {
                    push_run_text(&mut out, &run.text.replace(OBJECT_CHAR, ""));
                }
                None => push_run_text(&mut out, &run.text),
            }
            out.push_str("</w:r>");
            comments.end(&mut out, run, (para_index, run_index));
        }
        out.push_str("</w:p>");
    }
    // Word wants a paragraph after a table.
    if let Some(table) = open_table {
        out.push_str(&table.close);
        out.push_str("<w:p>");
        comments.close_leftover(&mut out);
        out.push_str("</w:p>");
    }

    if !sect_pr.is_empty() {
        out.push_str(sect_pr);
    }
    out.push_str("</w:body></w:document>");
    out
}

/// `xml:space` is derived from the text, not the parse-time `whitespace_preserve` flag, which edits
/// don't update.
fn push_run_text(out: &mut String, text: &str) {
    let needs_preserve =
        text.starts_with(char::is_whitespace) || text.ends_with(char::is_whitespace);
    out.push_str(if needs_preserve {
        "<w:t xml:space=\"preserve\">"
    } else {
        "<w:t>"
    });
    out.push_str(&escape_xml_text(text));
    out.push_str("</w:t>");
}

fn extract_preamble(xml: &str) -> Option<String> {
    let pos = xml.find("<w:body")?;
    Some(xml[..pos].to_string())
}

fn extract_sect_pr(xml: &str) -> Option<&str> {
    // `rfind`: the document-level sectPr is last.
    let start = xml.rfind("<w:sectPr")?;
    let end_tag = "</w:sectPr>";
    let end = xml[start..].find(end_tag)? + start + end_tag.len();
    Some(&xml[start..end])
}

/// Last resort: declares only `w:`.
fn fallback_preamble() -> String {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">"
        .to_string()
}

/// New .docx with no template ZIP.
pub fn create_new_docx(
    paragraphs: &[Paragraph],
    path: &Path,
    style: NewDocStyle,
) -> Result<(), Box<dyn std::error::Error>> {
    // Tables and comments point into the package they came from.
    let foreign =
        |p: &Paragraph| p.table.is_some() || p.runs.iter().any(|r| !r.comments.is_empty());
    let mut stripped = Vec::new();
    let paragraphs = if paragraphs.iter().any(foreign) {
        stripped.extend_from_slice(paragraphs);
        crate::document_ops::strip_source_refs(&mut stripped);
        &stripped
    } else {
        paragraphs
    };
    let preamble = fallback_preamble();
    // rId2 is reserved for numbering (below, when present) — styles always
    // gets rId3 regardless, so the two can never collide.
    let numbering_xml = plan_numbering(paragraphs, None).xml;
    let rels_numbering = if numbering_xml.is_some() {
        "<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering\" Target=\"numbering.xml\"/>"
    } else {
        ""
    };
    let rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId3\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>\
<Relationship Id=\"rId4\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings\" Target=\"settings.xml\"/>\
{rels_numbering}</Relationships>"
    );
    let media = plan_media(paragraphs, &rels, "<Types", &[])?;
    let header = plan_header(&rels, "</Types>", &[], &preamble, "");
    let rels = match &header {
        Some(_) => rels_with_part(&rels, HEADER_REL_ID, HEADER_REL_TYPE, "header1.xml"),
        None => rels,
    };
    let sect_pr = header.as_ref().map_or("", |h| h.sect_pr.as_str());
    let document_xml = rebuild_document_xml_with(&preamble, sect_pr, paragraphs, &media, 0);
    // Always built: the resave path can't add it later.
    let styles_xml = ensure_styles(&build_new_doc_styles_xml(style), &UNDERTAG_STYLE_DEFS);

    let tmp_path = tmp_write_path(path);
    let tmp_file = std::fs::File::create(&tmp_path)?;
    let mut writer = ZipWriter::new(tmp_file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let content_types_numbering_override = if numbering_xml.is_some() {
        "<Override PartName=\"/word/numbering.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml\"/>"
    } else {
        ""
    };
    let content_types_header_override = match header {
        Some(_) => format!(
            "<Override PartName=\"{HEADER_PART_NAME}\" ContentType=\"{HEADER_CONTENT_TYPE}\"/>"
        ),
        None => String::new(),
    };
    writer.start_file("[Content_Types].xml", opts)?;
    writer.write_all(content_types_with_media(&format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
<Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/>\
<Override PartName=\"/word/settings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml\"/>\
<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>\
<Override PartName=\"/docProps/app.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.extended-properties+xml\"/>\
{content_types_numbering_override}\
{content_types_header_override}\
</Types>"
    ), &media).as_bytes())?;

    writer.start_file("_rels/.rels", opts)?;
    writer.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" \
Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" \
Target=\"word/document.xml\"/>\
<Relationship Id=\"rIdCore\" \
Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" \
Target=\"docProps/core.xml\"/>\
<Relationship Id=\"rIdApp\" \
Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties\" \
Target=\"docProps/app.xml\"/>\
</Relationships>",
    )?;

    writer.start_file("word/_rels/document.xml.rels", opts)?;
    writer.write_all(rels_with_media(&rels, &media).as_bytes())?;
    write_media(&mut writer, &media)?;

    // Optional parts real documents carry. No theme/fontTable/notes parts: nothing references them.
    writer.start_file("word/settings.xml", opts)?;
    writer.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:settings xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
<w:defaultTabStop w:val=\"720\"/>\
</w:settings>",
    )?;

    writer.start_file("docProps/core.xml", opts)?;
    writer.write_all(
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<cp:coreProperties \
xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
xmlns:dcterms=\"http://purl.org/dc/terms/\" \
xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">\
<dc:title>{title}</dc:title>\
<cp:revision>1</cp:revision>\
</cp:coreProperties>",
            // The file's own name, escaped: it is the only title this app knows,
            // and an unescaped `&` in a filename would produce a part Word rejects.
            title = escape_xml_text(
                path.file_stem()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Untitled"),
            ),
        )
        .as_bytes(),
    )?;

    writer.start_file("docProps/app.xml", opts)?;
    writer.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Properties \
xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\" \
xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\">\
<Application>Vimbatim</Application>\
</Properties>",
    )?;

    writer.start_file("word/document.xml", opts)?;
    writer.write_all(document_xml.as_bytes())?;

    writer.start_file("word/styles.xml", opts)?;
    writer.write_all(styles_xml.as_bytes())?;

    if let Some(numbering_xml) = &numbering_xml {
        writer.start_file("word/numbering.xml", opts)?;
        writer.write_all(numbering_xml.as_bytes())?;
    }

    if let Some(h) = &header {
        writer.start_file("word/header1.xml", opts)?;
        writer.write_all(h.xml.as_bytes())?;
    }

    writer.finish()?;
    std::fs::rename(&tmp_path, path)?;
    Ok(())
}

/// Undertag's paragraph and character style definitions, copied from
/// CardMirror's `src/ooxml/styles.ts`. Written into `styles.xml` when missing.
pub const UNDERTAG_STYLE_DEFS: [(&str, &str); 2] = [
    (
        "Undertag",
        r#"<w:style w:type="paragraph" w:customStyle="1" w:styleId="Undertag"><w:name w:val="Undertag"/><w:basedOn w:val="Normal"/><w:link w:val="UndertagChar"/><w:uiPriority w:val="5"/><w:qFormat/><w:pPr><w:spacing w:after="0"/></w:pPr><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:i/><w:iCs/><w:color w:val="385623"/><w:sz w:val="24"/></w:rPr></w:style>"#,
    ),
    (
        "UndertagChar",
        r#"<w:style w:type="character" w:customStyle="1" w:styleId="UndertagChar"><w:name w:val="Undertag Char"/><w:basedOn w:val="DefaultParagraphFont"/><w:link w:val="Undertag"/><w:uiPriority w:val="5"/><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:i/><w:iCs/><w:color w:val="385623"/><w:sz w:val="24"/></w:rPr></w:style>"#,
    ),
];

/// Inserts each `(style_id, xml)` before `</w:styles>` when its id is absent.
// ponytail: plain substring check for the id, no XML parse; fine for the ids we write.
pub fn ensure_styles(styles_xml: &str, defs: &[(&str, &str)]) -> String {
    let Some(close) = styles_xml.find("</w:styles>") else {
        return styles_xml.to_string();
    };
    let missing: String = defs
        .iter()
        .filter(|(id, _)| !styles_xml.contains(&format!("w:styleId=\"{id}\"")))
        .map(|(_, xml)| *xml)
        .collect();
    format!(
        "{}{}{}",
        &styles_xml[..close],
        missing,
        &styles_xml[close..]
    )
}

/// True when the paragraph has text and all of its text is Undertag.
pub fn is_undertag(p: &Paragraph) -> bool {
    let mut texted = p.runs.iter().filter(|r| !r.text.is_empty()).peekable();
    texted.peek().is_some() && texted.all(|r| r.style == Some(CardStyle::Undertag))
}

/// Also escapes quotes; a font name with `"` would make the file unopenable. Pairs with
/// `attr_value`.
fn escape_xml_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn escape_xml_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Debater name and school for the print header, `None` when it is off.
// ponytail: a process-global because `NewDocStyle` is `Copy` and is the only
// extra argument `DocumentStore::save_document` carries. Upgrade path: a
// `SaveOptions` argument threaded through `save_document`, `prepare_save` and
// the recovery snapshot writer, if a second save-time option appears.
#[cfg(not(test))]
pub static PRINT_HEADER: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

/// Per-thread in tests so parallel saves don't see each other's header.
#[cfg(test)]
pub static PRINT_HEADER: PerThreadHeader = PerThreadHeader;

#[cfg(test)]
pub struct PerThreadHeader;

#[cfg(test)]
impl PerThreadHeader {
    pub fn lock(
        &self,
    ) -> std::sync::LockResult<std::sync::MutexGuard<'static, Option<(String, String)>>> {
        thread_local! {
            static SLOT: &'static std::sync::Mutex<Option<(String, String)>> =
                Box::leak(Box::new(std::sync::Mutex::new(None)));
        }
        SLOT.with(|m| m.lock())
    }
}

const HEADER_REL_ID: &str = "rIdHdr1";
const HEADER_PART_NAME: &str = "/word/header1.xml";
const HEADER_REL_TYPE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
const HEADER_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml";

/// The header part to add and the `sectPr` that points at it.
struct HeaderPlan {
    xml: String,
    sect_pr: String,
}

/// Adds only when the header is set and the file has none of its own, so resaving never duplicates.
fn plan_header(
    rels: &str,
    content_types: &str,
    names: &[String],
    preamble: &str,
    sect_pr: &str,
) -> Option<HeaderPlan> {
    let (name, school) = PRINT_HEADER.lock().ok()?.clone()?;
    let with_ref = sect_pr_with_header(sect_pr, HEADER_REL_ID);
    if (name.is_empty() && school.is_empty())
        || with_ref == sect_pr
        || names.iter().any(|n| n == "word/header1.xml")
        || !rels.contains("</Relationships>")
        || rels.contains(&format!("Id=\"{HEADER_REL_ID}\""))
        || !content_types.contains("</Types>")
    {
        return None;
    }
    // `r:id` needs the `r` prefix bound; a preamble without it (our fallback
    // one) gets the binding on the sectPr itself.
    let sect_pr = if preamble.contains("xmlns:r=") || with_ref.contains("xmlns:r=") {
        with_ref
    } else {
        with_ref.replacen(
            "<w:sectPr",
            "<w:sectPr xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"",
            1,
        )
    };
    Some(HeaderPlan {
        xml: header_xml(&name, &school),
        sect_pr,
    })
}

/// `plan_header` against the parts of `raw_zip`. Reads nothing when the
/// header is off.
fn plan_header_in_zip(raw_zip: &[u8], preamble: &str, sect_pr: &str) -> Option<HeaderPlan> {
    PRINT_HEADER.lock().ok()?.as_ref()?;
    let mut archive = ZipArchive::new(std::io::Cursor::new(raw_zip)).ok()?;
    let mut read = |name: &str| {
        let mut s = String::new();
        archive.by_name(name).ok()?.read_to_string(&mut s).ok()?;
        Some(s)
    };
    let rels = read("word/_rels/document.xml.rels")?;
    let content_types = read("[Content_Types].xml")?;
    let names: Vec<String> = file_names(&archive);
    plan_header(&rels, &content_types, &names, preamble, sect_pr)
}

/// Decoded leniently: one part with a badly encoded name mustn't block a save.
fn file_names<R: Read + std::io::Seek>(archive: &ZipArchive<R>) -> Vec<String> {
    archive
        .file_names_raw()
        .map(|n| String::from_utf8_lossy(n).into_owned())
        .collect()
}

/// Copies each `.docx` in `dir` into `dir/cleaned/` with styles reset; never writes outside it.
pub fn clean_folder(dir: &Path, style: NewDocStyle) -> (usize, Vec<String>) {
    let styles = ensure_styles(&build_new_doc_styles_xml(style), &UNDERTAG_STYLE_DEFS);
    let mut errors = Vec::new();
    let mut count = 0;
    for file in crate::file_safety::docx_files_in(dir) {
        // ponytail: the copy is the reset package's bytes, not `origin.save`:
        // a save rewrites document.xml from the model and would drop tables.
        let result = parse_docx(&file)
            .and_then(|(_, origin)| origin.with_styles_replaced(&styles))
            .and_then(|reset| {
                let out = crate::file_safety::cleaned_path(dir, &file);
                std::fs::create_dir_all(out.parent().unwrap_or(dir))?;
                std::fs::write(out, reset.raw_zip)?;
                Ok(())
            });
        match result {
            Ok(()) => count += 1,
            Err(e) => errors.push(format!(
                "{}: {e}",
                file.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }
    (count, errors)
}

/// The `<w:styles>` part a new document of this style gets.
pub fn default_styles_xml(style: NewDocStyle) -> String {
    build_new_doc_styles_xml(style)
}

/// A complete `<w:hdr>` part: one right-aligned 10pt paragraph reading
/// `name – school`, with an empty one left out.
pub fn header_xml(name: &str, school: &str) -> String {
    let text = [name, school]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" – ");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:hdr xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\
<w:p><w:pPr><w:jc w:val=\"right\"/></w:pPr><w:r><w:rPr><w:sz w:val=\"20\"/></w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p></w:hdr>",
        escape_xml_text(&text)
    )
}

/// Adds a default header reference unless `sect_pr` already has one.
pub fn sect_pr_with_header(sect_pr: &str, rel_id: &str) -> String {
    let header_ref = format!(
        "<w:headerReference w:type=\"default\" r:id=\"{}\"/>",
        escape_xml_attr(rel_id)
    );
    if sect_pr.is_empty() {
        return format!("<w:sectPr>{header_ref}</w:sectPr>");
    }
    let has_default = sect_pr.split("<w:headerReference").skip(1).any(|t| {
        t.split('>')
            .next()
            .unwrap_or("")
            .contains("w:type=\"default\"")
    });
    if has_default {
        return sect_pr.to_string();
    }
    let at = sect_pr.find('>').map_or(0, |i| i + 1);
    format!("{}{header_ref}{}", &sect_pr[..at], &sect_pr[at..])
}

/// `rels_xml` with a relationship `rel_id` appended, unless that id is already there.
pub fn rels_with_part(rels_xml: &str, rel_id: &str, rel_type: &str, target: &str) -> String {
    if rels_xml.contains(&format!("Id=\"{rel_id}\"")) {
        return rels_xml.to_string();
    }
    let rel = format!(
        "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\"/>",
        escape_xml_attr(rel_id),
        escape_xml_attr(rel_type),
        escape_xml_attr(target)
    );
    rels_xml.replace("</Relationships>", &format!("{rel}</Relationships>"))
}

/// `ct_xml` with an `<Override>` for `part_name` appended, unless that part is already listed.
pub fn content_types_with_override(ct_xml: &str, part_name: &str, content_type: &str) -> String {
    if ct_xml.contains(&format!("PartName=\"{part_name}\"")) {
        return ct_xml.to_string();
    }
    let ov = format!(
        "<Override PartName=\"{}\" ContentType=\"{}\"/>",
        escape_xml_attr(part_name),
        escape_xml_attr(content_type)
    );
    ct_xml.replace("</Types>", &format!("{ov}</Types>"))
}

#[cfg(test)]
#[path = "docx_parser_tests.rs"]
mod tests;
