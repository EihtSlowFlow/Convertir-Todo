use std::fmt::Write;

use unicode_width::UnicodeWidthStr;

use crate::ir::math::latex_to_unicode;
use crate::ir::{Block, ColumnAlignment, Document, Inline, ListItem};
use crate::pipeline::{
    ConversionError, ConversionOptions, DocumentWriter, TxtLinkStyle,
};
use crate::writers::markdown::format_fenced_code;

/// Serializes Canonical IR into structured docs-style plain UTF-8 text (`txt_docs`).
/// Features 80-column word-boundary wrapping, underlined headings, aligned monospace tables,
/// hanging-indent lists, and configurable inline/footnote hyperlinks.
pub struct TxtDocsWriter;

impl DocumentWriter for TxtDocsWriter {
    fn format_id(&self) -> &'static str {
        "txt_docs"
    }

    fn mime_type(&self) -> &'static str {
        "text/plain; charset=utf-8"
    }

    fn file_extension(&self) -> &'static str {
        "txt"
    }

    fn write_with_warnings(
        &self,
        doc: &Document,
        options: &ConversionOptions,
    ) -> Result<(Vec<u8>, Vec<String>), ConversionError> {
        let max_width = options.txt_docs.max_width.clamp(24, 240);
        let mut ctx = RenderContext {
            max_width,
            link_style: options.txt_docs.link_style,
            footnotes: Vec::new(),
            warnings: Vec::new(),
        };

        let mut sections: Vec<String> = Vec::new();

        // Emit document title banner from metadata if the first block is not already an H1.
        let starts_with_h1 = matches!(
            doc.blocks.first(),
            Some(Block::Heading { level: 1, .. })
        );
        if !starts_with_h1 && let Some(title) = &doc.metadata.title
            && !title.trim().is_empty()
        {
            sections.push(render_docs_heading(title, 1, max_width));
        }

        for block in &doc.blocks {
            let rendered = render_block(block, 0, &mut ctx);
            if !rendered.is_empty() {
                sections.push(rendered);
            }
        }

        if !ctx.footnotes.is_empty() {
            let mut refs = render_docs_heading("References", 2, max_width);
            refs.push('\n');
            for (idx, url) in ctx.footnotes.iter().enumerate() {
                let _ = writeln!(refs, "[{}] {url}", idx + 1);
            }
            sections.push(refs.trim_end_matches('\n').to_string());
        }

        let mut body = sections.join("\n\n");
        if !body.is_empty() {
            body.push('\n');
        }
        let final_text = options.txt_docs.line_ending.apply(&body);
        Ok((final_text.into_bytes(), ctx.warnings))
    }
}

struct RenderContext {
    max_width: usize,
    link_style: TxtLinkStyle,
    footnotes: Vec<String>,
    warnings: Vec<String>,
}

impl RenderContext {
    fn register_footnote(&mut self, url: &str) -> usize {
        if let Some(pos) = self.footnotes.iter().position(|existing| existing == url) {
            return pos + 1;
        }
        self.footnotes.push(url.to_string());
        self.footnotes.len()
    }
}

/// Renders a canonical heading in docs-style plain text.
pub fn render_docs_heading(title: &str, level: u8, max_width: usize) -> String {
    let clean = title.trim();
    match level {
        1 => {
            let upper = clean.to_uppercase();
            let rule_len = UnicodeWidthStr::width(upper.as_str()).clamp(3, max_width);
            format!("{upper}\n{}", "=".repeat(rule_len))
        }
        2 => {
            let rule_len = UnicodeWidthStr::width(clean).clamp(3, max_width);
            format!("{clean}\n{}", "-".repeat(rule_len))
        }
        n => {
            let hashes = "#".repeat(usize::from(n.clamp(3, 6)));
            format!("{hashes} {clean}")
        }
    }
}

fn render_block(block: &Block, indent_cols: usize, ctx: &mut RenderContext) -> String {
    let available = ctx.max_width.saturating_sub(indent_cols).max(20);
    match block {
        Block::Heading { level, content } => {
            let text = render_inlines_to_text(content, ctx);
            render_docs_heading(&text, *level, available)
        }
        Block::Paragraph(inlines) => {
            let text = render_inlines_to_text(inlines, ctx);
            wrap_text(&text, available)
        }
        Block::List {
            ordered,
            start,
            items,
        } => render_list(*ordered, *start, items, indent_cols, ctx),
        Block::Table {
            headers,
            alignments,
            rows,
        } => render_table(headers, alignments, rows, available, ctx),
        Block::CodeBlock { language, code } => {
            let lang = language.as_deref().unwrap_or("");
            format_fenced_code(code, lang)
        }
        Block::MathDisplay(tex) => {
            let uni = latex_to_unicode(tex);
            uni.lines()
                .map(|l| format!("    {l}"))
                .collect::<Vec<_>>()
                .join("\n")
        }
        Block::BlockQuote(inner) => {
            let inner_width = available.saturating_sub(2).max(16);
            let mut inner_ctx = RenderContext {
                max_width: inner_width,
                link_style: ctx.link_style,
                footnotes: std::mem::take(&mut ctx.footnotes),
                warnings: Vec::new(),
            };
            let rendered: Vec<String> = inner
                .iter()
                .map(|b| render_block(b, 0, &mut inner_ctx))
                .filter(|s| !s.is_empty())
                .collect();
            ctx.footnotes = inner_ctx.footnotes;
            ctx.warnings.extend(inner_ctx.warnings);

            rendered
                .join("\n\n")
                .lines()
                .map(|line| {
                    if line.is_empty() {
                        ">".to_string()
                    } else {
                        format!("> {line}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        Block::HorizontalRule => "-".repeat(available.min(40)),
        Block::Image { alt, url, .. } => {
            ctx.warnings.push(format!(
                "image '{alt}' downgraded to plain-text placeholder in txt_docs"
            ));
            if alt.trim().is_empty() {
                format!("[Image: {url}]")
            } else {
                format!("[Image: {alt} ({url})]")
            }
        }
        Block::PageBreak => "\x0c".to_string(),
    }
}

fn render_list(
    ordered: bool,
    start: u64,
    items: &[ListItem],
    indent_cols: usize,
    ctx: &mut RenderContext,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    let base_indent = " ".repeat(indent_cols);

    for (idx, item) in items.iter().enumerate() {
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
        let prefix = format!("{base_indent}{marker}{checkbox}");
        let hang_cols = indent_cols + UnicodeWidthStr::width(marker.as_str()) + UnicodeWidthStr::width(checkbox);
        let hang_indent = " ".repeat(hang_cols);
        let item_width = ctx.max_width.saturating_sub(hang_cols).max(16);

        for (b_idx, block) in item.blocks.iter().enumerate() {
            match block {
                Block::Paragraph(inlines) => {
                    let text = render_inlines_to_text(inlines, ctx);
                    let wrapped = wrap_text(&text, item_width);
                    for (l_idx, line) in wrapped.lines().enumerate() {
                        if b_idx == 0 && l_idx == 0 {
                            lines.push(format!("{prefix}{line}"));
                        } else {
                            lines.push(format!("{hang_indent}{line}"));
                        }
                    }
                }
                Block::List {
                    ordered: sub_ord,
                    start: sub_start,
                    items: sub_items,
                } => {
                    if b_idx == 0 {
                        lines.push(prefix.trim_end().to_string());
                    }
                    let nested = render_list(*sub_ord, *sub_start, sub_items, hang_cols, ctx);
                    lines.push(nested);
                }
                other => {
                    let rendered = render_block(other, hang_cols, ctx);
                    for (l_idx, line) in rendered.lines().enumerate() {
                        if b_idx == 0 && l_idx == 0 {
                            lines.push(format!("{prefix}{line}"));
                        } else {
                            lines.push(format!("{hang_indent}{line}"));
                        }
                    }
                }
            }
        }
    }

    lines.join("\n")
}

fn render_table(
    headers: &[Vec<Inline>],
    alignments: &[ColumnAlignment],
    rows: &[Vec<Vec<Inline>>],
    max_width: usize,
    ctx: &mut RenderContext,
) -> String {
    let col_count = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 {
        return String::new();
    }

    let head_texts: Vec<String> = (0..col_count)
        .map(|c| {
            headers
                .get(c)
                .map(|cell| render_inlines_to_text(cell, ctx))
                .unwrap_or_default()
        })
        .collect();

    let body_texts: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            (0..col_count)
                .map(|c| {
                    row.get(c)
                        .map(|cell| render_inlines_to_text(cell, ctx))
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect();

    // Compute natural column widths.
    let mut col_widths = vec![3usize; col_count];
    for (c, cell) in head_texts.iter().enumerate() {
        col_widths[c] = col_widths[c].max(max_line_width(cell));
    }
    for row in &body_texts {
        for (c, cell) in row.iter().enumerate() {
            col_widths[c] = col_widths[c].max(max_line_width(cell));
        }
    }

    // Fit column widths cleanly inside `max_width` without losing readability.
    // Border overhead: `| ` + ` | `*(cols-1) + ` |` = 3 * col_count + 1.
    let overhead = 3 * col_count + 1;
    let budget = max_width.saturating_sub(overhead).max(col_count * 3);
    while col_widths.iter().sum::<usize>() > budget {
        if let Some((idx, &widest)) = col_widths.iter().enumerate().max_by_key(|(_, w)| **w) {
            if widest <= 4 {
                break;
            }
            col_widths[idx] -= 1;
        } else {
            break;
        }
    }

    let mut out = Vec::new();
    let thin_rule = build_table_rule(&col_widths, '-');
    let head_rule = build_table_rule(&col_widths, '=');

    out.push(thin_rule.clone());
    if !headers.is_empty() {
        append_wrapped_table_row(&head_texts, &col_widths, alignments, &mut out);
        out.push(head_rule);
    }

    for row in &body_texts {
        append_wrapped_table_row(row, &col_widths, alignments, &mut out);
        out.push(thin_rule.clone());
    }

    out.join("\n")
}

fn build_table_rule(col_widths: &[usize], fill: char) -> String {
    let mut s = String::from("+");
    for &w in col_widths {
        for _ in 0..(w + 2) {
            s.push(fill);
        }
        s.push('+');
    }
    s
}

fn append_wrapped_table_row(
    cells: &[String],
    col_widths: &[usize],
    alignments: &[ColumnAlignment],
    out: &mut Vec<String>,
) {
    let wrapped_cols: Vec<Vec<String>> = cells
        .iter()
        .enumerate()
        .map(|(c, text)| {
            let width = col_widths.get(c).copied().unwrap_or(8);
            let wrapped = wrap_text(text, width);
            if wrapped.is_empty() {
                vec![String::new()]
            } else {
                wrapped.lines().map(str::to_string).collect()
            }
        })
        .collect();

    let row_height = wrapped_cols.iter().map(Vec::len).max().unwrap_or(1);
    for line_idx in 0..row_height {
        let mut row_line = String::from("|");
        for (c, col_lines) in wrapped_cols.iter().enumerate() {
            let width = col_widths.get(c).copied().unwrap_or(8);
            let align = alignments.get(c).copied().unwrap_or(ColumnAlignment::Left);
            let segment = col_lines.get(line_idx).map(String::as_str).unwrap_or("");
            let padded = pad_cell(segment, width, align);
            let _ = write!(row_line, " {padded} |");
        }
        out.push(row_line);
    }
}

fn pad_cell(text: &str, width: usize, align: ColumnAlignment) -> String {
    let w = UnicodeWidthStr::width(text);
    if w >= width {
        return text.to_string();
    }
    let gap = width - w;
    match align {
        ColumnAlignment::Left => format!("{text}{}", " ".repeat(gap)),
        ColumnAlignment::Right => format!("{}{text}", " ".repeat(gap)),
        ColumnAlignment::Center => {
            let left = gap / 2;
            let right = gap - left;
            format!("{}{text}{}", " ".repeat(left), " ".repeat(right))
        }
    }
}

fn render_inlines_to_text(inlines: &[Inline], ctx: &mut RenderContext) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text(s) => out.push_str(s),
            Inline::Strong(children)
            | Inline::Emphasis(children)
            | Inline::Strikethrough(children) => {
                out.push_str(&render_inlines_to_text(children, ctx));
            }
            Inline::Code(code) => {
                out.push('`');
                out.push_str(code);
                out.push('`');
            }
            Inline::Math(tex) => {
                out.push_str(&latex_to_unicode(tex));
            }
            Inline::Link { label, url, .. } => {
                let label_text = render_inlines_to_text(label, ctx);
                if label_text.trim().is_empty() || label_text.trim() == url.trim() {
                    out.push_str(url);
                } else {
                    match ctx.link_style {
                        TxtLinkStyle::Inline => {
                            let _ = write!(out, "{label_text} ({url})");
                        }
                        TxtLinkStyle::Footnotes => {
                            let num = ctx.register_footnote(url);
                            let _ = write!(out, "{label_text} [{num}]");
                        }
                    }
                }
            }
            Inline::Image { alt, url, .. } => {
                if alt.trim().is_empty() {
                    let _ = write!(out, "[Image: {url}]");
                } else {
                    let _ = write!(out, "[Image: {alt} ({url})]");
                }
            }
            Inline::SoftBreak => out.push(' '),
            Inline::HardBreak => out.push('\n'),
            Inline::FootnoteRef(label) => {
                let _ = write!(out, "[{label}]");
            }
        }
    }
    out
}

/// Word-boundary wrapping respecting `unicode_width` without breaking URLs or long tokens mid-word.
pub fn wrap_text(text: &str, max_width: usize) -> String {
    let width = max_width.max(1);
    let mut all_lines = Vec::new();

    for raw_line in text.split('\n') {
        let words: Vec<&str> = raw_line.split_whitespace().collect();
        if words.is_empty() {
            if !all_lines.is_empty() {
                all_lines.push(String::new());
            }
            continue;
        }

        let mut current = String::new();
        let mut current_w = 0usize;

        for word in words {
            let word_w = UnicodeWidthStr::width(word);
            if current.is_empty() {
                current.push_str(word);
                current_w = word_w;
            } else if current_w + 1 + word_w <= width {
                current.push(' ');
                current.push_str(word);
                current_w += 1 + word_w;
            } else {
                all_lines.push(current);
                current = word.to_string();
                current_w = word_w;
            }
        }
        if !current.is_empty() {
            all_lines.push(current);
        }
    }

    all_lines.join("\n")
}

fn max_line_width(s: &str) -> usize {
    s.lines()
        .map(UnicodeWidthStr::width)
        .max()
        .unwrap_or(0)
}

