---
name: structured-txt-docs
description: Use this skill when converting documents to or from docs-style structured plain text (.txt tipo docs) or raw normalized plain text.
---
# Name: Structured Plain Text (TXT Tipo Docs)

## Description
Use this skill when building writers and readers for **docs-style `.txt`** (readable, word-processor-like plain UTF-8 text) and **raw `.txt`**.

## Universal Rules (Mandatory)
- Expose two distinct profiles: `txt_docs` (structured document layout with hierarchy, wrapping, and aligned tables) and `txt_raw` (clean unformatted prose with zero decorative lines).
- In `txt_docs`, enforce a configurable column width (default `80`) using word-boundary wrapping without breaking URLs or inline identifiers mid-word.
- Render headings with clear, consistent visual hierarchy (H1 uppercase + `=` underline, H2 + `-` underline, H3+ numbered or `###` prefix) and uniform blank-line rhythm.
- Render tables with calculated column widths, aligned cells, and wrapped multi-line cells so columns never drift on monospace viewers.
- Emit UTF-8 without BOM and LF (`\n`) line endings by default (`\r\n` only when explicitly requested).

## Guidelines & Patterns
- Support configurable hyperlink rendering in `txt_docs`: inline (`Label (https://...)`) or end-of-section reference footnotes (`Label [1]`).
- Apply hanging indents for nested bullet and numbered lists so wrapped lines align beneath the item text rather than under the bullet marker.
- When reading `txt_docs` back into Canonical IR, recognize underlined headings (`===` / `---`), numbered sections, list markers, and blank-line paragraphs conservatively.

## Code Example (Minimal and Atomic)
```rust
pub fn render_docs_heading(title: &str, level: u8, max_width: usize) -> String {
    let clean = title.trim();
    let rule_len = clean.chars().count().min(max_width);
    match level {
        1 => format!("{}\n{}\n", clean.to_uppercase(), "=".repeat(rule_len)),
        2 => format!("{clean}\n{}\n", "-".repeat(rule_len)),
        n => format!("{} {clean}\n", "#".repeat(usize::from(n.min(6)))),
    }
}
```
