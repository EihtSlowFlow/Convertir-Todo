---
name: converter-architecture
description: Use this skill when designing or modifying the Hub-and-Spoke conversion pipeline, Canonical Document IR, Reader/Writer traits, or FormatRegistry.
---
# Name: Converter Architecture and Canonical IR

## Description
Use this skill when defining IR enums/structs, registering new formats, structuring `ConversionResult` diagnostics, or wiring the conversion pipeline.

## Universal Rules (Mandatory)
- Route format conversions through the Canonical Document IR (`Reader -> IR -> Transforms -> Writer`) rather than writing $N \times N$ pairwise converters.
- Keep the **In-Place PDF Form-Filling** pipeline strictly separate from the IR conversion pipeline so fillable forms never suffer layout re-flow.
- Separate output payload from diagnostics by returning `ConversionResult { bytes, mime_type, warnings, metadata }`.
- Make format detection deterministic: explicit request parameter overrides magic-byte sniffing, which overrides file extension.
- Probe optional external binaries (`pandoc`, `tesseract`, `libreoffice`) lazily at startup/capability check so pure-Rust conversions always work standalone.

## Guidelines & Patterns
- Model IR blocks as explicit Rust enums (`Block::Heading`, `Block::Paragraph`, `Block::List`, `Block::Table`, `Block::CodeBlock`, `Block::BlockQuote`, `Block::Image`, `Block::PageBreak`).
- Store format capabilities (`can_read`, `can_write`, `supports_tables`, `is_lossy`) in `FormatRegistry` so both CLI and localhost UI stay dynamically driven.
- Pass conversion options (`TxtDocsOptions`, `TypstPdfOptions`, `PdfExtractOptions`) through typed option structs with sensible defaults.

## Code Example (Minimal and Atomic)
```rust
pub struct ConversionResult {
    pub bytes: Vec<u8>,
    pub mime_type: &'static str,
    pub warnings: Vec<String>,
}

pub trait DocumentWriter: Send + Sync {
    fn format_id(&self) -> &'static str;
    fn write(&self, doc: &crate::ir::Document) -> Result<ConversionResult, crate::ConversionError>;
}
```
