use crate::docx_parser::Paragraph;

pub fn export_to_markdown(paragraphs: &[Paragraph], content: &str) -> String {
    // Markdown export: Pocket/Hat/Block/Tag become H1-H4.
    let lines = content.split('\n');
    let mut markdown = String::new();

    for (para_idx, line) in lines.enumerate() {
        if let Some(para) = paragraphs.get(para_idx) {
            match para.heading {
                1 => markdown.push_str(&format!("# {}\n", line)),
                2 => markdown.push_str(&format!("## {}\n", line)),
                3 => markdown.push_str(&format!("### {}\n", line)),
                4 => markdown.push_str(&format!("#### {}\n", line)),
                _ => markdown.push_str(&format!("{}\n", line)),
            }
        } else {
            markdown.push_str(&format!("{}\n", line));
        }
    }
    markdown
}

pub fn save_markdown_file(path: &std::path::Path, markdown: &str) -> std::io::Result<()> {
    // Saves next to the document as `.md`.
    use std::fs;

    let md_path = path.with_extension("md");
    fs::write(md_path, markdown)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docx_parser::{Alignment, Run};

    #[test]
    fn export_to_markdown_maps_heading_1_through_4_and_leaves_body_text_alone() {
        let para = |heading: u8, text: &str| Paragraph {
            list: None,
            runs: vec![Run {
                text: text.to_string(),
                ..Default::default()
            }]
            .into(),
            heading,
            alignment: Alignment::default(),
            ..Default::default()
        };
        let paragraphs = vec![
            para(1, "Case Title"),
            para(2, "Off-case Subtitle"),
            para(3, "Block heading"),
            para(4, "Tag text"),
            para(0, "plain body text"),
        ];
        let content = "Case Title\nOff-case Subtitle\nBlock heading\nTag text\nplain body text";

        let markdown = export_to_markdown(&paragraphs, content);

        assert_eq!(
            markdown,
            "# Case Title\n## Off-case Subtitle\n### Block heading\n#### Tag text\nplain body text\n"
        );
    }
}
