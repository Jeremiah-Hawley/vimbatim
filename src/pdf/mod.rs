//! PDF reader: text logic, page loading, OCR and marks (all GPUI-free), and the side-pane view.
//!
//! A PDF is never a `Tab`: tabs are autosaved, snapshotted and restored as `.docx`.

pub mod marks;
pub mod ocr;
pub mod page;
pub mod text;
pub mod view;
