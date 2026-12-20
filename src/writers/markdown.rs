use std::fmt::Write;

use crate::ir::math::escape_unescaped_percent_in_tex;
use crate::ir::{Block, ColumnAlignment, Document, DocumentMetadata, Inline, ListItem};
use crate::pipeline::{ConversionError, ConversionOptions, DocumentWriter};

/// Serializes Canonical IR into clean, deterministic CommonMark + GFM Markdown.
pub struct MarkdownWriter;

impl DocumentWriter for MarkdownWriter {
    fn format_id(&self) -> &'static str {
        "md"
    }

    fn mime_type(&self) -> &'static str {
        "text/markdown; charset=utf-8"
    }

    fn file_extension(&self) -> &'static str {
        "md"
    }

    fn write(
        &self,
        doc: &Document,
        options: &ConversionOptions,
    ) -> Result<Vec<u8>, ConversionError> {
        let mut out = String::new();

        if options.markdown.include_frontmatter && doc.metadata.has_frontmatter_fields() {
            write_frontmatter(&doc.metadata, &mut out);
        }

        render_blocks(&doc.blocks, 0, &mut out);

        let normalized = options.markdown.line_ending.apply(&out);
        Ok(normalized.into_bytes())
    }
}

fn write_frontmatter(meta: &DocumentMetadata, out: &mut String) {
    out.push_str("---\n");
    if let Some(title) = &meta.title {
        let _ = writeln!(out, "title: {}", format_yaml_scalar(title));
    }
    if let Some(author) = &meta.author {
        let _ = writeln!(out, "author: {}", format_yaml_scalar(author));
    }
    if let Some(date) = &meta.date {
        let _ = writeln!(out, "date: {}", format_yaml_scalar(date));
    }
    if let Some(language) = &meta.language {
        let _ = writeln!(out, "language: {}", format_yaml_scalar(language));
    }
    for (k, v) in &meta.extra {
        let _ = writeln!(out, "{k}: {}", format_yaml_scalar(v));
    }
    out.push_str("---\n\n");
}

fn format_yaml_scalar(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value.contains(':')
        || value.contains('#')
        || value.contains('"')
        || value.contains('\n')
        || value.starts_with(' ')
        || value.ends_with(' ');
    if needs_quotes {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        value.to_string()
    }
}

fn render_blocks(blocks: &[Block], list_depth: usize, out: &mut String) {
    for (idx, block) in blocks.iter().enumerate() {
        if idx > 0 {
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push('\n');
        }
        render_block(block, list_depth, out);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn render_block(block: &Block, list_depth: usize, out: &mut String) {
    match block {
        Block::Heading { level, content } => {
            let hashes = "#".repeat(usize::from((*level).clamp(1, 6)));
            let _ = write!(out, "{hashes} ");
            render_inlines(content, false, out);
        }
        Block::Paragraph(inlines) => {
            render_inlines(inlines, false, out);
        }
        Block::List {
            ordered,
            start,
            items,
        } => {
            render_list(*ordered, *start, items, list_depth, out);
        }
        Block::Table {
            headers,
            alignments,
            rows,
        } => {
            render_table(headers, alignments, rows, out);
        }
        Block::CodeBlock { language, code } => {
            let lang = language.as_deref().unwrap_or("");
            out.push_str(&format_fenced_code(code, lang));
        }
        Block::MathDisplay(tex) => {
            out.push_str("$$\n");
            out.push_str(&escape_unescaped_percent_in_tex(tex.trim()));
            out.push_str("\n$$");
        }
        Block::BlockQuote(inner) => {
            let mut inner_buf = String::new();
            render_blocks(inner, 0, &mut inner_buf);
            let lines: Vec<&str> = inner_buf.trim_end_matches('\n').lines().collect();
            for (idx, line) in lines.iter().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                if line.is_empty() {
                    out.push('>');
                } else {
                    let _ = write!(out, "> {line}");
                }
            }
        }
        Block::HorizontalRule => {
            out.push_str("---");
        }
        Block::Image { alt, url, title } => {
            render_image(alt, url, title.as_deref(), out);
        }
        Block::PageBreak => {
            out.push('\x0c');
        }
    }
}

fn render_list(ordered: bool, start: u64, items: &[ListItem], depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let marker = if ordered {
            format!("{}. ", start.saturating_add(idx as u64))
        } else {
            "- ".to_string()
        };
        let checkbox = match item.checked {
            Some(true) => "[x] ",
            Some(false) => "[ ] ",
            None => "",
        };

        out.push_str(&indent);
        out.push_str(&marker);
        out.push_str(checkbox);

        for (b_idx, block) in item.blocks.iter().enumerate() {
            if b_idx == 0 {
                match block {
                    Block::Paragraph(inlines) => render_inlines(inlines, false, out),
                    Block::List {
                        ordered: sub_ord,
                        start: sub_start,
                        items: sub_items,
                    } => {
                        out.push('\n');
                        render_list(*sub_ord, *sub_start, sub_items, depth + 1, out);
                    }
                    other => {
                        let mut sub = String::new();
                        render_block(other, depth + 1, &mut sub);
                        out.push_str(sub.trim_end_matches('\n'));
                    }
                }
            } else {
                match block {
                    Block::List {
                        ordered: sub_ord,
                        start: sub_start,
                        items: sub_items,
                    } => {
                        out.push('\n');
                        render_list(*sub_ord, *sub_start, sub_items, depth + 1, out);
                    }
                    other => {
                        let mut sub = String::new();
                        render_block(other, depth + 1, &mut sub);
                        let cont_indent = format!("{indent}{}", " ".repeat(marker.len()));
                        out.push('\n');
                        for (l_idx, line) in sub.trim_end_matches('\n').lines().enumerate() {
                            if l_idx > 0 {
                                out.push('\n');
                            }
                            out.push_str(&cont_indent);
                            out.push_str(line);
                        }
                    }
                }
            }
        }
    }
}

fn render_table(
    headers: &[Vec<Inline>],
    alignments: &[ColumnAlignment],
    rows: &[Vec<Vec<Inline>>],
    out: &mut String,
) {
    let col_count = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 {
        return;
    }

    // Emit header row (synthesize empty cells if missing so GFM pipe table remains valid).
    out.push('|');
    for c in 0..col_count {
        out.push(' ');
        if let Some(cell) = headers.get(c) {
            render_inlines(cell, true, out);
        }
        out.push_str(" |");
    }
    out.push('\n');

    // Emit separator row with alignments.
    out.push('|');
    for c in 0..col_count {
        let sep = match alignments.get(c).copied().unwrap_or(ColumnAlignment::Left) {
            ColumnAlignment::Left => " --- ",
            ColumnAlignment::Center => " :---: ",
            ColumnAlignment::Right => " ---: ",
        };
        out.push_str(sep);
        out.push('|');
    }

    for row in rows {
        out.push('\n');
        out.push('|');
        for c in 0..col_count {
            out.push(' ');
            if let Some(cell) = row.get(c) {
                render_inlines(cell, true, out);
            }
            out.push_str(" |");
        }
    }
}

fn render_inlines(inlines: &[Inline], in_table: bool, out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text(text) => escape_markdown_text(text, in_table, out),
            Inline::Strong(children) => {
                out.push_str("**");
                render_inlines(children, in_table, out);
                out.push_str("**");
            }
            Inline::Emphasis(children) => {
                out.push('*');
                render_inlines(children, in_table, out);
                out.push('*');
            }
            Inline::Strikethrough(children) => {
                out.push_str("~~");
                render_inlines(children, in_table, out);
                out.push_str("~~");
            }
            Inline::Code(code) => {
                let rendered = format_inline_code(code);
                if in_table {
                    out.push_str(&rendered.replace('|', "\\|"));
                } else {
                    out.push_str(&rendered);
                }
            }
            Inline::Math(tex) => {
                let safe_tex = escape_unescaped_percent_in_tex(tex.trim());
                out.push('$');
                if in_table {
                    out.push_str(&safe_tex.replace('|', r"\vert "));
                } else {
                    out.push_str(&safe_tex);
                }
                out.push('$');
            }
            Inline::Link { label, url, title } => {
                out.push('[');
                render_inlines(label, in_table, out);
                out.push_str("](");
                out.push_str(&url.replace(')', "\\)"));
                if let Some(t) = title {
                    let escaped = t.replace('"', "\\\"");
                    let _ = write!(out, " \"{escaped}\"");
                }
                out.push(')');
            }
            Inline::Image { alt, url, title } => {
                render_image(alt, url, title.as_deref(), out);
            }
            Inline::SoftBreak => {
                out.push(' ');
            }
            Inline::HardBreak => {
                if in_table {
                    out.push_str("<br>");
                } else {
                    out.push_str("  \n");
                }
            }
            Inline::FootnoteRef(label) => {
                let _ = write!(out, "[^{label}]");
            }
        }
    }
}

fn render_image(alt: &str, url: &str, title: Option<&str>, out: &mut String) {
    out.push_str("![");
    escape_markdown_text(alt, false, out);
    out.push_str("](");
    out.push_str(&url.replace(')', "\\)"));
    if let Some(t) = title {
        let escaped = t.replace('"', "\\\"");
        let _ = write!(out, " \"{escaped}\"");
    }
    out.push(')');
}

/// Escapes special Markdown punctuation in literal prose so plain text never mutates into formatting.
fn escape_markdown_text(text: &str, in_table: bool, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '\\' | '*' | '_' | '[' | ']' | '`' | '<' | '>' => {
                out.push('\\');
                out.push(ch);
            }
            '|' => {
                out.push_str("\\|");
            }
            '\n' if in_table => out.push_str("<br>"),
            other => out.push(other),
        }
    }
}

/// Chooses a backtick fence strictly longer than any contiguous backtick run inside `code`.
pub fn format_fenced_code(code: &str, lang: &str) -> String {
    let max_run = longest_backtick_run(code);
    let fence = "`".repeat((max_run + 1).max(3));
    let body = code.trim_end_matches('\n');
    if body.is_empty() {
        format!("{fence}{lang}\n{fence}")
    } else {
        format!("{fence}{lang}\n{body}\n{fence}")
    }
}

fn format_inline_code(code: &str) -> String {
    let max_run = longest_backtick_run(code);
    let ticks = "`".repeat(max_run + 1);
    let needs_pad = code.starts_with('`') || code.ends_with('`') || code.starts_with(' ') || code.ends_with(' ');
    if needs_pad {
        format!("{ticks} {code} {ticks}")
    } else {
        format!("{ticks}{code}{ticks}")
    }
}

fn longest_backtick_run(s: &str) -> usize {
    let mut best = 0usize;
    let mut cur = 0usize;
    for ch in s.chars() {
        if ch == '`' {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}
