use crate::bridges::{convert_via_libreoffice, convert_via_pandoc, external_tool_status};
use crate::ir::Document;
use crate::pipeline::{ConversionError, ConversionOptions, DocumentWriter};
use crate::writers::{DocxWriter, MarkdownWriter};

/// Writes OpenDocument Text (`.odt`) via isolated Pandoc or LibreOffice bridge.
pub struct OdtWriter;

/// Writes Rich Text Format (`.rtf`) via isolated Pandoc or LibreOffice bridge.
pub struct RtfWriter;

impl DocumentWriter for OdtWriter {
    fn format_id(&self) -> &'static str {
        "odt"
    }

    fn mime_type(&self) -> &'static str {
        "application/vnd.oasis.opendocument.text"
    }

    fn file_extension(&self) -> &'static str {
        "odt"
    }

    fn write(
        &self,
        doc: &Document,
        options: &ConversionOptions,
    ) -> Result<Vec<u8>, ConversionError> {
        write_via_office_bridge(doc, "odt", options)
    }
}

impl DocumentWriter for RtfWriter {
    fn format_id(&self) -> &'static str {
        "rtf"
    }

    fn mime_type(&self) -> &'static str {
        "application/rtf"
    }

    fn file_extension(&self) -> &'static str {
        "rtf"
    }

    fn write(
        &self,
        doc: &Document,
        options: &ConversionOptions,
    ) -> Result<Vec<u8>, ConversionError> {
        write_via_office_bridge(doc, "rtf", options)
    }
}

fn write_via_office_bridge(
    doc: &Document,
    target_ext: &str,
    options: &ConversionOptions,
) -> Result<Vec<u8>, ConversionError> {
    let tools = external_tool_status();
    if tools.pandoc {
        let md_bytes = MarkdownWriter.write(doc, options)?;
        return convert_via_pandoc(
            &md_bytes,
            "markdown+tex_math_dollars+pipe_tables+task_lists+strikeout+fenced_code_blocks",
            target_ext,
            "md",
            target_ext,
        );
    }

    if tools.libreoffice {
        let docx_bytes = DocxWriter.write(doc, options)?;
        return convert_via_libreoffice(&docx_bytes, "docx", target_ext);
    }

    Err(ConversionError::ToolUnavailable(format!(
        "writing '{target_ext}' requires optional 'pandoc' or 'libreoffice' binary on PATH"
    )))
}

