use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::bridges::external_tool_status;
use crate::error::AppError;
use crate::ir::transforms::{NormalizeOptions, normalize_document};
use crate::ir::{Document, DocumentMetadata};
use crate::pdfium_runtime::is_pdfium_available;
use crate::readers::{
    DocxReader, HtmlReader, MarkdownReader, OdtReader, PdfReader, RtfReader, TxtDocsReader,
    TxtRawReader,
};
use crate::security::sniff_format_from_bytes;
use crate::writers::{
    DocxWriter, HtmlWriter, MarkdownWriter, OdtWriter, RtfWriter, TxtDocsWriter, TxtRawWriter,
    TypstPdfWriter,
};

/// Domain error type for document format conversions (Pipeline 1).
#[derive(Debug, Error)]
pub enum ConversionError {
    #[error("unsupported source format: {0}")]
    UnsupportedSourceFormat(String),

    #[error("unsupported target format: {0}")]
    UnsupportedTargetFormat(String),

    #[error("format '{0}' does not support reading")]
    FormatNotReadable(String),

    #[error("format '{0}' does not support writing")]
    FormatNotWritable(String),

    #[error("could not determine source format from request, content, or filename")]
    UndetectedSourceFormat,

    #[error("input exceeds maximum allowed size of {limit} bytes")]
    InputTooLarge { limit: usize },

    #[error("invalid document structure: {0}")]
    InvalidInput(String),

    #[error("external tool unavailable: {0}")]
    ToolUnavailable(String),

    #[error("conversion timed out after {seconds} seconds")]
    Timeout { seconds: u64 },

    #[error("conversion engine failed: {0}")]
    Engine(String),
}

impl From<ConversionError> for AppError {
    fn from(err: ConversionError) -> Self {
        match err {
            ConversionError::UnsupportedSourceFormat(f)
            | ConversionError::UnsupportedTargetFormat(f)
            | ConversionError::FormatNotReadable(f)
            | ConversionError::FormatNotWritable(f) => AppError::UnsupportedFormat(f),
            ConversionError::UndetectedSourceFormat => {
                AppError::BadRequest(err.to_string())
            }
            ConversionError::InputTooLarge { limit } => AppError::InputTooLarge { limit },
            ConversionError::InvalidInput(msg) => AppError::InvalidDocument(msg),
            ConversionError::ToolUnavailable(msg) => AppError::ToolUnavailable(msg),
            ConversionError::Timeout { seconds } => AppError::Timeout { seconds },
            ConversionError::Engine(msg) => AppError::Internal(msg),
        }
    }
}

/// Output line-ending policy for text-based formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
}

impl LineEnding {
    pub fn apply(self, text: &str) -> String {
        match self {
            Self::Lf => text.replace("\r\n", "\n"),
            Self::Crlf => text.replace("\r\n", "\n").replace('\n', "\r\n"),
        }
    }
}

/// Hyperlink rendering style for `txt_docs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TxtLinkStyle {
    #[default]
    Inline,
    Footnotes,
}

/// Options specific to structured docs-style `.txt` output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxtDocsOptions {
    pub max_width: usize,
    pub link_style: TxtLinkStyle,
    pub line_ending: LineEnding,
}

impl Default for TxtDocsOptions {
    fn default() -> Self {
        Self {
            max_width: 80,
            link_style: TxtLinkStyle::Inline,
            line_ending: LineEnding::Lf,
        }
    }
}

/// Options specific to Markdown serialization.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarkdownWriteOptions {
    pub include_frontmatter: bool,
    pub line_ending: LineEnding,
}

impl Default for MarkdownWriteOptions {
    fn default() -> Self {
        Self {
            include_frontmatter: true,
            line_ending: LineEnding::Lf,
        }
    }
}

/// Typst PDF rendering profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TypstProfile {
    #[default]
    CleanDoc,
    Compact,
    Academic,
}

/// Options specific to embedded Typst PDF output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypstPdfOptions {
    pub profile: TypstProfile,
}

impl Default for TypstPdfOptions {
    fn default() -> Self {
        Self {
            profile: TypstProfile::CleanDoc,
        }
    }
}

/// Options specific to PDF extraction (PDFium + optional OCR fallback).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfExtractOptions {
    pub enable_ocr_fallback: bool,
    pub ocr_languages: String,
    pub strip_headers_footers: bool,
}

impl Default for PdfExtractOptions {
    fn default() -> Self {
        Self {
            enable_ocr_fallback: true,
            ocr_languages: "spa+eng".to_string(),
            strip_headers_footers: true,
        }
    }
}

/// Aggregate typed options passed through Pipeline 1.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConversionOptions {
    pub txt_docs: TxtDocsOptions,
    pub markdown: MarkdownWriteOptions,
    pub typst_pdf: TypstPdfOptions,
    pub pdf_extract: PdfExtractOptions,
    pub line_ending: LineEnding,
}

/// Output from a `DocumentReader`: Canonical IR plus ingestion warnings.
#[derive(Debug, Clone)]
pub struct ReadOutput {
    pub document: Document,
    pub warnings: Vec<String>,
    /// Indicates PDF prose cleanup (ligatures/NBSP) should run on IR normalization.
    pub clean_pdf_prose: bool,
}

/// Final payload and diagnostics returned by a `DocumentWriter` and the pipeline.
#[derive(Debug, Clone)]
pub struct ConversionResult {
    pub bytes: Vec<u8>,
    pub mime_type: &'static str,
    pub file_extension: &'static str,
    pub source_format: String,
    pub target_format: String,
    pub warnings: Vec<String>,
    pub metadata: DocumentMetadata,
}

/// Capability metadata for a registered document format.
#[derive(Debug, Clone, Serialize)]
pub struct FormatCapability {
    pub id: &'static str,
    pub label: &'static str,
    pub extensions: &'static [&'static str],
    pub mime_type: &'static str,
    pub can_read: bool,
    pub can_write: bool,
    pub supports_tables: bool,
    pub is_lossy: bool,
    pub requires_external_tool: Option<&'static str>,
    pub available: bool,
}

/// Parses raw document bytes into the Canonical IR.
pub trait DocumentReader: Send + Sync {
    fn format_id(&self) -> &'static str;
    fn read(
        &self,
        input: &[u8],
        options: &ConversionOptions,
    ) -> Result<ReadOutput, ConversionError>;
}

/// Serializes the Canonical IR into a concrete target format.
pub trait DocumentWriter: Send + Sync {
    fn format_id(&self) -> &'static str;
    fn mime_type(&self) -> &'static str;
    fn file_extension(&self) -> &'static str;
    fn write(
        &self,
        doc: &Document,
        options: &ConversionOptions,
    ) -> Result<Vec<u8>, ConversionError> {
        let _ = (doc, options);
        Err(ConversionError::FormatNotWritable(
            self.format_id().to_string(),
        ))
    }

    fn write_with_warnings(
        &self,
        doc: &Document,
        options: &ConversionOptions,
    ) -> Result<(Vec<u8>, Vec<String>), ConversionError> {
        let bytes = self.write(doc, options)?;
        Ok((bytes, Vec::new()))
    }
}

/// Central Hub-and-Spoke format registry driving CLI, HTTP API, and UI capabilities.
pub struct FormatRegistry {
    capabilities: Vec<FormatCapability>,
    readers: HashMap<&'static str, Arc<dyn DocumentReader>>,
    writers: HashMap<&'static str, Arc<dyn DocumentWriter>>,
}

impl Default for FormatRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl FormatRegistry {
    pub fn new() -> Self {
        let mut registry = Self {
            capabilities: Vec::new(),
            readers: HashMap::new(),
            writers: HashMap::new(),
        };

        registry.register_format(
            FormatCapability {
                id: "md",
                label: "Markdown (GFM)",
                extensions: &["md", "markdown", "mkd"],
                mime_type: "text/markdown; charset=utf-8",
                can_read: true,
                can_write: true,
                supports_tables: true,
                is_lossy: false,
                requires_external_tool: None,
                available: true,
            },
            Some(Arc::new(MarkdownReader)),
            Some(Arc::new(MarkdownWriter)),
        );

        registry.register_format(
            FormatCapability {
                id: "txt_docs",
                label: "Structured Plain Text (TXT tipo docs)",
                extensions: &["txt"],
                mime_type: "text/plain; charset=utf-8",
                can_read: true,
                can_write: true,
                supports_tables: true,
                is_lossy: true,
                requires_external_tool: None,
                available: true,
            },
            Some(Arc::new(TxtDocsReader)),
            Some(Arc::new(TxtDocsWriter)),
        );

        registry.register_format(
            FormatCapability {
                id: "txt_raw",
                label: "Raw Plain Text (TXT raw)",
                extensions: &["txt"],
                mime_type: "text/plain; charset=utf-8",
                can_read: true,
                can_write: true,
                supports_tables: false,
                is_lossy: true,
                requires_external_tool: None,
                available: true,
            },
            Some(Arc::new(TxtRawReader)),
            Some(Arc::new(TxtRawWriter)),
        );

        let pdfium_ok = is_pdfium_available();
        registry.register_format(
            FormatCapability {
                id: "pdf",
                label: "PDF Document (Typst / PDFium)",
                extensions: &["pdf"],
                mime_type: "application/pdf",
                can_read: pdfium_ok,
                can_write: true,
                supports_tables: true,
                is_lossy: false,
                requires_external_tool: if pdfium_ok { None } else { Some("libpdfium") },
                available: true,
            },
            Some(Arc::new(PdfReader)),
            Some(Arc::new(TypstPdfWriter)),
        );

        registry.register_format(
            FormatCapability {
                id: "html",
                label: "HTML5 (Sanitized)",
                extensions: &["html", "htm"],
                mime_type: "text/html; charset=utf-8",
                can_read: true,
                can_write: true,
                supports_tables: true,
                is_lossy: false,
                requires_external_tool: None,
                available: true,
            },
            Some(Arc::new(HtmlReader)),
            Some(Arc::new(HtmlWriter)),
        );

        registry.register_format(
            FormatCapability {
                id: "docx",
                label: "Microsoft Word (DOCX)",
                extensions: &["docx"],
                mime_type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                can_read: true,
                can_write: true,
                supports_tables: true,
                is_lossy: false,
                requires_external_tool: None,
                available: true,
            },
            Some(Arc::new(DocxReader)),
            Some(Arc::new(DocxWriter)),
        );

        let tools = external_tool_status();
        let office_bridge_ok = tools.pandoc || tools.libreoffice;

        registry.register_format(
            FormatCapability {
                id: "odt",
                label: "OpenDocument Text (ODT)",
                extensions: &["odt"],
                mime_type: "application/vnd.oasis.opendocument.text",
                can_read: true,
                can_write: true,
                supports_tables: true,
                is_lossy: false,
                requires_external_tool: Some("pandoc or libreoffice"),
                available: office_bridge_ok,
            },
            Some(Arc::new(OdtReader)),
            Some(Arc::new(OdtWriter)),
        );

        registry.register_format(
            FormatCapability {
                id: "rtf",
                label: "Rich Text Format (RTF)",
                extensions: &["rtf"],
                mime_type: "application/rtf",
                can_read: true,
                can_write: true,
                supports_tables: true,
                is_lossy: true,
                requires_external_tool: Some("pandoc or libreoffice"),
                available: office_bridge_ok,
            },
            Some(Arc::new(RtfReader)),
            Some(Arc::new(RtfWriter)),
        );

        registry
    }

    pub fn register_format(
        &mut self,
        capability: FormatCapability,
        reader: Option<Arc<dyn DocumentReader>>,
        writer: Option<Arc<dyn DocumentWriter>>,
    ) {
        let id = capability.id;
        if let Some(r) = reader {
            self.readers.insert(id, r);
        }
        if let Some(w) = writer {
            self.writers.insert(id, w);
        }
        self.capabilities.push(capability);
    }

    pub fn capabilities(&self) -> &[FormatCapability] {
        &self.capabilities
    }

    /// Normalizes common format aliases (e.g. `markdown` -> `md`, `txt` -> `txt_docs`).
    pub fn normalize_format_id(raw: &str) -> String {
        match raw.trim().to_ascii_lowercase().as_str() {
            "md" | "markdown" | "mkd" => "md".to_string(),
            "txt_docs" | "txt-docs" | "docs" | "txt" => "txt_docs".to_string(),
            "txt_raw" | "txt-raw" | "raw" | "plain" => "txt_raw".to_string(),
            "pdf" => "pdf".to_string(),
            "html" | "htm" => "html".to_string(),
            "docx" => "docx".to_string(),
            "odt" => "odt".to_string(),
            "rtf" => "rtf".to_string(),
            other => other.to_string(),
        }
    }

    /// Deterministic source format detection:
    /// 1. Explicit request parameter overrides everything.
    /// 2. Magic-byte / structural sniffing overrides file extension.
    /// 3. File extension fallback.
    pub fn detect_source_format(
        &self,
        explicit: Option<&str>,
        bytes: &[u8],
        filename: Option<&str>,
    ) -> Result<String, ConversionError> {
        if let Some(raw) = explicit
            && !raw.trim().is_empty()
        {
            return Ok(Self::normalize_format_id(raw));
        }

        if let Some(sniffed) = sniff_format_from_bytes(bytes) {
            return Ok(sniffed.to_string());
        }

        if let Some(name) = filename
            && let Some(ext) = std::path::Path::new(name)
                .extension()
                .and_then(|e| e.to_str())
        {
            let normalized = Self::normalize_format_id(ext);
            if self.readers.contains_key(normalized.as_str()) {
                return Ok(normalized);
            }
        }

        Err(ConversionError::UndetectedSourceFormat)
    }

    /// Runs the full Hub-and-Spoke conversion pipeline (`Reader -> IR -> Transforms -> Writer`).
    pub fn convert(
        &self,
        input: &[u8],
        source_format: Option<&str>,
        target_format: &str,
        filename: Option<&str>,
        options: &ConversionOptions,
    ) -> Result<ConversionResult, ConversionError> {
        let resolved_source = self.detect_source_format(source_format, input, filename)?;
        let resolved_target = Self::normalize_format_id(target_format);

        let reader = self
            .readers
            .get(resolved_source.as_str())
            .ok_or_else(|| ConversionError::UnsupportedSourceFormat(resolved_source.clone()))?;
        let writer = self
            .writers
            .get(resolved_target.as_str())
            .ok_or_else(|| ConversionError::UnsupportedTargetFormat(resolved_target.clone()))?;

        let mut read_out = reader.read(input, options)?;
        normalize_document(
            &mut read_out.document,
            NormalizeOptions {
                clean_pdf_prose: read_out.clean_pdf_prose,
            },
        );

        let (bytes, writer_warnings) = writer.write_with_warnings(&read_out.document, options)?;
        let mut warnings = read_out.warnings;
        warnings.extend(writer_warnings);

        Ok(ConversionResult {
            bytes,
            mime_type: writer.mime_type(),
            file_extension: writer.file_extension(),
            source_format: resolved_source,
            target_format: resolved_target,
            warnings,
            metadata: read_out.document.metadata,
        })
    }
}

/// Builds a safe download filename stem (no path traversal, control chars, or quotes).
pub fn build_download_filename(original_name: Option<&str>, extension: &str) -> String {
    let raw_stem = original_name
        .and_then(|n| std::path::Path::new(n).file_stem())
        .and_then(|s| s.to_str())
        .unwrap_or("converted");

    let safe_stem: String = raw_stem
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();

    let stem = safe_stem.trim_matches('_');
    let final_stem = if stem.is_empty() { "converted" } else { stem };
    format!("{final_stem}.{extension}")
}
