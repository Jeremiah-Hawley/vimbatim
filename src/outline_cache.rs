use crate::document::Paragraph;
use crate::document_ops::section_end;
use crate::docx_parser::parse_docx;
use crate::file_safety::{self, DiskStamp};
use crate::state::FileNode;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// (paragraph index, level 1-4, text) for every heading paragraph.
pub fn headings(p: &[Paragraph]) -> Vec<(usize, u8, String)> {
    p.iter()
        .enumerate()
        .filter(|(_, q)| (1..=4).contains(&q.heading))
        .map(|(i, q)| {
            (
                i,
                q.heading,
                q.runs.iter().map(|r| r.text.as_str()).collect(),
            )
        })
        .collect()
}

/// Clones of the heading's section; empty when `heading` is not a heading.
pub fn section(p: &[Paragraph], heading: usize) -> Vec<Paragraph> {
    section_end(p, heading).map_or(vec![], |e| p[heading..e].to_vec())
}

/// Every document's path in tree order, depth first; PDFs have no outline. No I/O.
pub fn flatten_files(tree: &[FileNode]) -> Vec<PathBuf> {
    tree.iter()
        .flat_map(|n| match n {
            FileNode::File { path, .. } if crate::state::is_pdf(path) => vec![],
            FileNode::File { path, .. } => vec![path.clone()],
            FileNode::Dir { children, .. } => flatten_files(children),
        })
        .collect()
}

#[derive(Default)]
pub struct OutlineCache {
    entries: HashMap<PathBuf, (Option<DiskStamp>, Arc<Vec<Paragraph>>)>,
}

impl OutlineCache {
    /// The cached file, if it hasn't changed on disk since.
    pub fn get(&self, path: &Path, stamp: Option<DiskStamp>) -> Option<Arc<Vec<Paragraph>>> {
        let (at, paragraphs) = self.entries.get(path)?;
        (*at == stamp).then(|| paragraphs.clone())
    }

    pub fn get_or_parse_with(
        &mut self,
        path: &Path,
        stamp: Option<DiskStamp>,
        parse: impl FnOnce(&Path) -> Result<Vec<Paragraph>, String>,
    ) -> Result<Arc<Vec<Paragraph>>, String> {
        if let Some(v) = self.get(path, stamp) {
            return Ok(v);
        }
        let v = Arc::new(parse(path)?);
        self.entries.insert(path.to_path_buf(), (stamp, v.clone()));
        Ok(v)
    }

    pub fn get_or_parse(&mut self, path: &Path) -> Result<Arc<Vec<Paragraph>>, String> {
        self.get_or_parse_with(path, file_safety::disk_stamp(path), |p| {
            parse_docx(p)
                .map(|(paras, _)| paras)
                .map_err(|e| e.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn para(text: &str, heading: u8) -> Paragraph {
        Paragraph {
            runs: vec![crate::document::Run {
                text: text.into(),
                ..Default::default()
            }]
            .into(),
            heading,
            ..Default::default()
        }
    }

    #[test]
    fn headings_and_section_follow_section_end() {
        let p = vec![para("B", 3), para("T1", 4), para("b1", 0), para("T2", 4)];
        assert_eq!(
            headings(&p),
            [
                (0, 3, "B".to_string()),
                (1, 4, "T1".to_string()),
                (3, 4, "T2".to_string())
            ]
        );
        let s = section(&p, 1);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].runs[0].text, "b1");
        assert!(section(&p, 2).is_empty()); // body line, not a heading
    }

    #[test]
    fn cache_reparses_only_when_the_stamp_changes() {
        let t = std::time::SystemTime::UNIX_EPOCH;
        let calls = std::cell::Cell::new(0);
        let mut c = OutlineCache::default();
        let parse = |_: &Path| {
            calls.set(calls.get() + 1);
            Ok(vec![para("x", 0)])
        };
        c.get_or_parse_with(Path::new("/a.docx"), Some((t, 10)), parse)
            .unwrap();
        c.get_or_parse_with(Path::new("/a.docx"), Some((t, 10)), parse)
            .unwrap();
        assert_eq!(calls.get(), 1);
        c.get_or_parse_with(Path::new("/a.docx"), Some((t, 11)), parse) // new length
            .unwrap();
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn flatten_files_walks_the_tree_without_io() {
        let tree = vec![
            FileNode::Dir {
                name: "d".into(),
                path: "/d".into(),
                expanded: false,
                children: vec![FileNode::File {
                    name: "a.docx".into(),
                    path: "/d/a.docx".into(),
                }],
            },
            FileNode::File {
                name: "b.docx".into(),
                path: "/b.docx".into(),
            },
        ];
        assert_eq!(
            flatten_files(&tree),
            [PathBuf::from("/d/a.docx"), PathBuf::from("/b.docx")]
        );
    }
}
