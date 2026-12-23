//! PDF reader: text logic, page loading and OCR (all GPUI-free), and the side-pane view.
//!
//! A PDF is never a `Tab`: tabs are autosaved, snapshotted and restored as `.docx`.

pub mod ocr;
pub mod page;
pub mod text;
pub mod view;
