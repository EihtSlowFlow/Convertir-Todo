pub mod docx;
pub mod html;
pub mod markdown;
pub mod office_bridge;
pub mod pdf;
pub mod txt;

pub use docx::DocxReader;
pub use html::HtmlReader;
pub use markdown::MarkdownReader;
pub use office_bridge::{OdtReader, RtfReader};
pub use pdf::PdfReader;
pub use txt::{TxtDocsReader, TxtRawReader};
