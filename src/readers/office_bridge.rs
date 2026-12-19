use crate::bridges::{convert_via_libreoffice, convert_via_pandoc, external_tool_status};
use crate::pipeline::{ConversionError, ConversionOptions, DocumentReader, ReadOutput};
use crate::readers::{DocxReader, MarkdownReader};
use crate::security::{ZipOfficeKind, validate_zip_container};

/// Reads OpenDocument Text (`.odt`) files via zip-bomb check + isolated Pandoc/LibreOffice bridge.
pub struct OdtReader;

/// Reads Rich Text Format (`.rtf`) files via `%rtf` magic check + isolated Pandoc/LibreOffice bridge.
pub struct RtfReader;

impl DocumentReader for OdtReader {
    fn format_id(&self) -> &'static str {
        "odt"
    }

    fn read(
        &self,
        input: &[u8],
        options: &ConversionOptions,
    ) -> Result<ReadOutput, ConversionError> {
        let kind = validate_zip_container(input)?;
        if kind != ZipOfficeKind::Odt {
            return Err(ConversionError::InvalidInput(
                "ZIP archive is not a valid ODT container (missing ODT mimetype / content.xml)"
                    .to_string(),
            ));
        }

        read_via_office_bridge(input, "odt", options)
    }
}

impl DocumentReader for RtfReader {
    fn format_id(&self) -> &'static str {
        "rtf"
    }

    fn read(
        &self,
        input: &[u8],
        options: &ConversionOptions,
    ) -> Result<ReadOutput, ConversionError> {
        if !input.starts_with(b"{\\rtf") {
            return Err(ConversionError::InvalidInput(
                "input does not start with valid {\\rtf magic header".to_string(),
            ));
        }

        read_via_office_bridge(input, "rtf", options)
    }
}

fn read_via_office_bridge(
    input: &[u8],
    ext: &str,
    options: &ConversionOptions,
) -> Result<ReadOutput, ConversionError> {
    let tools = external_tool_status();
    if tools.pandoc {
        let gfm_bytes = convert_via_pandoc(
            input,
            ext,
            "markdown+tex_math_dollars+pipe_tables-simple_tables-multiline_tables-grid_tables+task_lists+strikeout",
            ext,
            "md",
        )?;
        let mut out = MarkdownReader.read(&gfm_bytes, options)?;
        out.document.metadata.source_encoding = Some(ext.to_ascii_uppercase());
        return Ok(out);
    }

    if tools.libreoffice {
        let docx_bytes = convert_via_libreoffice(input, ext, "docx")?;
        let mut out = DocxReader.read(&docx_bytes, options)?;
        out.document.metadata.source_encoding = Some(ext.to_ascii_uppercase());
        return Ok(out);
    }

    Err(ConversionError::ToolUnavailable(format!(
        "reading '{ext}' requires optional 'pandoc' or 'libreoffice' binary on PATH"
    )))
}

