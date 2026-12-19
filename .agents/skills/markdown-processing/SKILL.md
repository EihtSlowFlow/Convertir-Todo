---
name: markdown-processing
description: Use this skill when parsing Markdown with pulldown-cmark into Canonical IR or serializing IR back into clean GFM Markdown.
---
# Name: Markdown Processing

## Description
Use this skill when implementing or fixing Markdown readers, writers, YAML frontmatter handling, GFM tables, task lists, or contextual character escaping.

## Universal Rules (Mandatory)
- Parse Markdown with `pulldown-cmark` enabling explicit GFM extensions (`ENABLE_TABLES`, `ENABLE_TASKLISTS`, `ENABLE_STRIKETHROUGH`, `ENABLE_FOOTNOTES`); never parse Markdown with ad-hoc regexes.
- Extract YAML frontmatter into `Document.metadata` on read and re-emit it cleanly when present and requested on write.
- Contextually escape special Markdown punctuation (`*`, `_`, `[`, `]`, `|`, `` ` ``) when serializing literal text so plain prose never mutates into unintended formatting.
- Choose a fence longer than any backtick run inside a `CodeBlock` (e.g., ```` ```` ```` if the body contains ```` ``` ````) and preserve the language info string.
- Emit valid GFM pipe tables with header separator rows and escaped inner pipe characters (`\|`).

## Guidelines & Patterns
- Emit ATX headings (`#`..`######`) consistently and normalize block spacing to a single blank line.
- Maintain deterministic list indentation (2 or 4 spaces per level) and preserve ordered start indices when non-1.
- When converting PDF/DOCX/HTML into Markdown, degrade visual-only attributes (font colors, exact margins) cleanly while preserving semantic structure.

## Code Example (Minimal and Atomic)
```rust
pub fn format_fenced_code(code: &str, lang: &str) -> String {
    let fence = if code.contains("```") { "````" } else { "```" };
    format!("{fence}{lang}\n{}\n{fence}\n", code.trim_end_matches('\n'))
}
```
