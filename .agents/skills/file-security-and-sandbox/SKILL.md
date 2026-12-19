---
name: file-security-and-sandbox
description: Use this skill when enforcing upload size limits, magic-byte validation, zip-bomb protection, path traversal checks, or temp-file cleanup.
---
# Name: File Security and Sandbox Boundaries

## Description
Use this skill whenever accepting uploaded or local files, reading ZIP-based Office formats, invoking external converters, or writing outputs.

## Universal Rules (Mandatory)
- Enforce strict byte limits on HTTP uploads, decompressed ZIP containers (`docx`/`odt` zip-bomb cap), PDF page counts, and per-request timeouts.
- Verify file format via magic bytes / structural inspection (`infer`, `%PDF-`, valid ZIP with `[Content_Types].xml`, valid text decoding) rather than trusting file extensions or client `Content-Type` headers.
- Reject path traversal (`..`, absolute paths, symlinks escaping allowed roots) in batch paths, archive members, and output filenames.
- Block external network fetches (SSRF) and XML external entities (XXE) during HTML/DOCX parsing and PDF rendering.
- Manage temporary files via RAII (`tempfile::TempDir` / `NamedTempFile`) so temp files are deleted automatically even on error or panic.

## Guidelines & Patterns
- Sanitize `Content-Disposition` download filenames to safe basenames without path separators, quotes, or control characters.
- Never log raw document bodies or sensitive form-field values (e.g., DNI, CBU, signatures) in server logs; log only request ID, format pair, byte size, duration, and status.

## Code Example (Minimal and Atomic)
```rust
pub fn sanitize_download_name(stem: &str, ext: &str) -> String {
    let clean_stem: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' })
        .collect();
    let trimmed = clean_stem.trim_matches('_');
    let base = if trimmed.is_empty() { "document" } else { trimmed };
    format!("{base}.{}", ext.trim_start_matches('.').to_ascii_lowercase())
}
```
