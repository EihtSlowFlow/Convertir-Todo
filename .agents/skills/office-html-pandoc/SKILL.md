---
name: office-html-pandoc
description: Use this skill when reading or writing HTML, DOCX, ODT, or RTF, or wrapping optional Pandoc/LibreOffice bridges safely in Rust.
---
# Name: Office, HTML, and Pandoc Bridges

## Description
Use this skill when implementing `html`, `docx`, `odt`, or `rtf` readers/writers natively in Rust or via isolated external CLI bridges.

## Universal Rules (Mandatory)
- Map Canonical IR blocks to semantic HTML5 tags (`<h1>..<h6>`, `<p>`, `<ul>/<ol>`, `<table>`, `<pre><code>`) and native DOCX styles (`Heading 1..6`, `Normal`, native tables).
- Parse HTML with a real HTML5 parser (`scraper`/`html5ever`) and sanitize untrusted HTML with `ammonia` before building the IR; never parse HTML with regex.
- Escape all text nodes when generating HTML; never interpolate raw strings into HTML templates.
- Invoke optional external binaries (`pandoc`, `libreoffice`) via `tokio::process::Command` with explicit argument arrays (no shell), isolated temp directories (`HOME=/tmp`, unique LibreOffice user profile), and strict `tokio::time::timeout`.
- Report missing optional binaries clearly (`501 Not Implemented` / structured capability error) instead of panicking.

## Guidelines & Patterns
- Prefer native Rust adapters (`pulldown-cmark`, `scraper`, `docx-rs`, embedded `typst`) for core formats so localhost stays fast and self-contained; reserve `pandoc`/`libreoffice` for extended formats (`odt`, `rtf`, complex legacy `.docx`).
- Preserve table headers (`<thead>` in HTML, header row flags in DOCX) and handle merged cells gracefully.

## Code Example (Minimal and Atomic)
```rust
use std::time::Duration;
use tokio::process::Command;

pub async fn run_pandoc(args: &[&str], limit: Duration) -> Result<Vec<u8>, String> {
    let fut = Command::new("pandoc").args(args).output();
    let output = tokio::time::timeout(limit, fut)
        .await
        .map_err(|_| "pandoc timed out".to_string())?
        .map_err(|e| format!("failed to spawn pandoc: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok(output.stdout)
}
```
