use std::fmt::Write;

use crate::ir::math::latex_to_html;
use crate::ir::{Block, ColumnAlignment, Document, Inline, ListItem};
use crate::pipeline::{ConversionError, ConversionOptions, DocumentWriter};

/// Serializes Canonical IR into clean, self-contained semantic HTML5 with strict escaping.
pub struct HtmlWriter;

impl DocumentWriter for HtmlWriter {
    fn format_id(&self) -> &'static str {
        "html"
    }

    fn mime_type(&self) -> &'static str {
        "text/html; charset=utf-8"
    }

    fn file_extension(&self) -> &'static str {
        "html"
    }

    fn write(
        &self,
        doc: &Document,
        options: &ConversionOptions,
    ) -> Result<Vec<u8>, ConversionError> {
        let lang = doc
            .metadata
            .language
            .as_deref()
            .filter(|l| l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or("es");
        let title = doc
            .metadata
            .title
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or("Documento Convertido");

        let mut out = String::with_capacity(2048);
        let _ = writeln!(out, "<!DOCTYPE html>");
        let _ = writeln!(out, "<html lang=\"{}\">", escape_html_attr(lang));
        out.push_str("<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
        let _ = writeln!(out, "<title>{}</title>", escape_html_text(title));
        out.push_str(
            "<style>\n\
             body{font-family:system-ui,-apple-system,\"Segoe UI\",Roboto,sans-serif;line-height:1.6;max-width:860px;margin:2rem auto;padding:0 1.25rem;color:#111827}\n\
             pre{background:#f3f4f6;border:1px solid #d1d5db;border-radius:6px;padding:.85rem;overflow-x:auto}\n\
             code{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:.92em}\n\
             table{border-collapse:collapse;width:100%;margin:1rem 0}\n\
             th,td{border:1px solid #cbd5e1;padding:.45rem .65rem}\n\
             thead th{background:#f1f5f9}\n\
             blockquote{border-left:4px solid #94a3b8;margin:1rem 0;padding:.25rem 1rem;color:#334155}\n\
             .math-display{text-align:center;margin:1rem 0;font-family:\"Cambria Math\",\"Libertinus Serif\",Georgia,serif;font-style:italic;font-size:1.08em}\n\
             .math-inline{font-family:\"Cambria Math\",\"Libertinus Serif\",Georgia,serif;font-style:italic}\n\
             .math-text{font-style:normal}\n\
             .math-quad{display:inline-block;width:1.2em}\n\
             .math-qquad{display:inline-block;width:2.4em}\n\
             .math-frac{display:inline-flex;flex-direction:column;align-items:center;vertical-align:middle;margin:0 .18em;font-size:.9em}\n\
             .math-num{border-bottom:1px solid currentColor;padding:0 .2em}\n\
             .math-den{padding:0 .2em}\n\
             .math-rad{border-top:1px solid currentColor;padding:0 .12em}\n\
             hr.page-break{border:none;border-top:2px dashed #cbd5e1;page-break-after:always}\n\
             </style>\n</head>\n<body>\n",
        );

        render_blocks(&doc.blocks, &mut out);
        out.push_str("</body>\n</html>\n");

        let normalized = options.line_ending.apply(&out);
        Ok(normalized.into_bytes())
    }
}

/// Escapes HTML text node characters (`&`, `<`, `>`, `"`, `'`) to prevent markup injection.
pub fn escape_html_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

fn escape_html_attr(input: &str) -> String {
    escape_html_text(input)
}

fn is_safe_url(url: &str) -> bool {
    let trimmed = url.trim().to_ascii_lowercase();
    trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("mailto:")
        || trimmed.starts_with('#')
        || trimmed.starts_with('/')
}

fn render_blocks(blocks: &[Block], out: &mut String) {
    for block in blocks {
        match block {
            Block::Heading { level, content } => {
                let lvl = (*level).clamp(1, 6);
                let _ = write!(out, "<h{lvl}>");
                render_inlines(content, out);
                let _ = writeln!(out, "</h{lvl}>");
            }
            Block::Paragraph(inlines) => {
                out.push_str("<p>");
                render_inlines(inlines, out);
                out.push_str("</p>\n");
            }
            Block::List {
                ordered,
                start,
                items,
            } => {
                render_list(*ordered, *start, items, out);
            }
            Block::Table {
                headers,
                alignments,
                rows,
            } => {
                render_table(headers, alignments, rows, out);
            }
            Block::CodeBlock { language, code } => {
                if let Some(lang) = language.as_deref().filter(|l| !l.is_empty()) {
                    let safe_lang: String = lang
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                        .collect();
                    let _ = write!(out, "<pre><code class=\"language-{safe_lang}\">");
                } else {
                    out.push_str("<pre><code>");
                }
                out.push_str(&escape_html_text(code));
                out.push_str("</code></pre>\n");
            }
            Block::MathDisplay(tex) => {
                out.push_str("<div class=\"math-display\">");
                out.push_str(&latex_to_html(tex));
                out.push_str("</div>\n");
            }
            Block::BlockQuote(inner) => {
                out.push_str("<blockquote>\n");
                render_blocks(inner, out);
                out.push_str("</blockquote>\n");
            }
            Block::HorizontalRule => out.push_str("<hr>\n"),
            Block::Image { alt, url, title } => {
                if is_safe_url(url) {
                    let _ = write!(
                        out,
                        "<figure><img src=\"{}\" alt=\"{}\"",
                        escape_html_attr(url),
                        escape_html_attr(alt)
                    );
                    if let Some(t) = title {
                        let _ = write!(out, " title=\"{}\"", escape_html_attr(t));
                    }
                    out.push_str("></figure>\n");
                } else {
                    let _ = writeln!(out, "<p>[Imagen: {}]</p>", escape_html_text(alt));
                }
            }
            Block::PageBreak => out.push_str("<hr class=\"page-break\">\n"),
        }
    }
}

fn render_list(ordered: bool, start: u64, items: &[ListItem], out: &mut String) {
    if ordered {
        if start > 1 {
            let _ = writeln!(out, "<ol start=\"{start}\">");
        } else {
            out.push_str("<ol>\n");
        }
    } else {
        out.push_str("<ul>\n");
    }

    for item in items {
        out.push_str("<li>");
        if let Some(checked) = item.checked {
            if checked {
                out.push_str("<input type=\"checkbox\" checked disabled> ");
            } else {
                out.push_str("<input type=\"checkbox\" disabled> ");
            }
        }
        if let [Block::Paragraph(inlines)] = item.blocks.as_slice() {
            render_inlines(inlines, out);
        } else {
            out.push('\n');
            render_blocks(&item.blocks, out);
        }
        out.push_str("</li>\n");
    }

    out.push_str(if ordered { "</ol>\n" } else { "</ul>\n" });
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

    out.push_str("<table>\n");
    if !headers.is_empty() {
        out.push_str("<thead>\n<tr>");
        for c in 0..col_count {
            let align = align_attr(alignments.get(c).copied().unwrap_or(ColumnAlignment::Left));
            let _ = write!(out, "<th{align}>");
            if let Some(cell) = headers.get(c) {
                render_inlines(cell, out);
            }
            out.push_str("</th>");
        }
        out.push_str("</tr>\n</thead>\n");
    }

    if !rows.is_empty() {
        out.push_str("<tbody>\n");
        for row in rows {
            out.push_str("<tr>");
            for c in 0..col_count {
                let align =
                    align_attr(alignments.get(c).copied().unwrap_or(ColumnAlignment::Left));
                let _ = write!(out, "<td{align}>");
                if let Some(cell) = row.get(c) {
                    render_inlines(cell, out);
                }
                out.push_str("</td>");
            }
            out.push_str("</tr>\n");
        }
        out.push_str("</tbody>\n");
    }
    out.push_str("</table>\n");
}

fn align_attr(align: ColumnAlignment) -> &'static str {
    match align {
        ColumnAlignment::Left => "",
        ColumnAlignment::Center => " style=\"text-align:center\"",
        ColumnAlignment::Right => " style=\"text-align:right\"",
    }
}

fn render_inlines(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text(s) => out.push_str(&escape_html_text(s)),
            Inline::Strong(children) => {
                out.push_str("<strong>");
                render_inlines(children, out);
                out.push_str("</strong>");
            }
            Inline::Emphasis(children) => {
                out.push_str("<em>");
                render_inlines(children, out);
                out.push_str("</em>");
            }
            Inline::Strikethrough(children) => {
                out.push_str("<del>");
                render_inlines(children, out);
                out.push_str("</del>");
            }
            Inline::Code(code) => {
                out.push_str("<code>");
                out.push_str(&escape_html_text(code));
                out.push_str("</code>");
            }
            Inline::Math(tex) => {
                out.push_str("<span class=\"math-inline\">");
                out.push_str(&latex_to_html(tex));
                out.push_str("</span>");
            }
            Inline::Link { label, url, title } => {
                if is_safe_url(url) {
                    let _ = write!(out, "<a href=\"{}\"", escape_html_attr(url));
                    if let Some(t) = title {
                        let _ = write!(out, " title=\"{}\"", escape_html_attr(t));
                    }
                    out.push('>');
                    render_inlines(label, out);
                    out.push_str("</a>");
                } else {
                    render_inlines(label, out);
                }
            }
            Inline::Image { alt, url, title } => {
                if is_safe_url(url) {
                    let _ = write!(
                        out,
                        "<img src=\"{}\" alt=\"{}\"",
                        escape_html_attr(url),
                        escape_html_attr(alt)
                    );
                    if let Some(t) = title {
                        let _ = write!(out, " title=\"{}\"", escape_html_attr(t));
                    }
                    out.push('>');
                } else {
                    out.push_str(&escape_html_text(alt));
                }
            }
            Inline::SoftBreak => out.push(' '),
            Inline::HardBreak => out.push_str("<br>"),
            Inline::FootnoteRef(label) => {
                let _ = write!(out, "<sup>[{}]</sup>", escape_html_text(label));
            }
        }
    }
}

