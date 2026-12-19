---
name: pdf-generation-typst
description: Use this skill when generating print-exact PDFs from Canonical IR, Markdown, or structured text using the embedded Typst engine in Rust.
---
# Name: PDF Generation with Embedded Typst

## Description
Use this skill when implementing `md -> pdf`, `txt -> pdf`, or `html/docx -> pdf` writers using **Typst** compiled natively in Rust for deterministic, millisecond-fast typography.

## Universal Rules (Mandatory)
- Generate valid, properly escaped Typst markup from the Canonical Document IR (escaping `#`, `$`, `*`, `_`, `<`, `>`, `@`, `\`) so user text can never inject arbitrary Typst code or break compilation.
- Implement a sandboxed `typst::World` that resolves **only** bundled fonts and explicitly allowed local assets; never allow Typst templates to read arbitrary filesystem paths or fetch remote URLs.
- Configure explicit page geometry (`paper: "a4"` default, margins, running header/footer, page counter) and widow/orphan protection (`show heading: set block(sticky: true)`).
- Bundle UTF-8 fonts with full Spanish/Latin diacritic and symbol coverage so rendered PDFs are 100 % reproducible across machines.
- Run Typst compilation inside `tokio::task::spawn_blocking` and surface compiler diagnostics cleanly as structured errors.

## Guidelines & Patterns
- Offer built-in print profiles (`clean-doc`, `academic`, `compact`) parameterized by page size, margins, and base font size.
- Repeat table headers cleanly across page breaks (`table.header(...)`) and wrap long code lines inside raw blocks so text never overflows the right margin.
- Constrain embedded images to `width: 100%` max while preserving native aspect ratios.

## Code Example (Minimal and Atomic)
```rust
pub fn escape_typst_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\\' | '#' | '$' | '*' | '_' | '`' | '<' | '>' | '@') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
```
