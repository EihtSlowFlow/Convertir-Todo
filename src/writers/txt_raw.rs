use crate::ir::math::latex_to_unicode;
use crate::ir::{Block, Document, ListItem, inlines_to_plain_text};
use crate::pipeline::{ConversionError, ConversionOptions, DocumentWriter};

/// Serializes Canonical IR into clean, unformatted raw plain UTF-8 text (`txt_raw`)
/// with zero decorative rules, underlines, or ASCII table borders.
pub struct TxtRawWriter;

impl DocumentWriter for TxtRawWriter {
    fn format_id(&self) -> &'static str {
        "txt_raw"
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
        let mut chunks = Vec::new();
        let mut warnings = Vec::new();

        for block in &doc.blocks {
            render_raw_block(block, &mut chunks, &mut warnings);
        }

        let mut body = chunks.join("\n\n");
        if !body.is_empty() {
            body.push('\n');
        }
        let final_text = options.line_ending.apply(&body);
        Ok((final_text.into_bytes(), warnings))
    }
}

fn render_raw_block(block: &Block, out: &mut Vec<String>, warnings: &mut Vec<String>) {
    match block {
        Block::Heading { content, .. } | Block::Paragraph(content) => {
            let text = inlines_to_plain_text(content).trim().to_string();
            if !text.is_empty() {
                out.push(text);
            }
        }
        Block::List { items, .. } => {
            let mut lines = Vec::new();
            collect_list_items(items, &mut lines, warnings);
            if !lines.is_empty() {
                out.push(lines.join("\n"));
            }
        }
        Block::Table { headers, rows, .. } => {
            warnings.push("table layout flattened to tab-separated rows in txt_raw".to_string());
            let mut lines = Vec::new();
            if !headers.is_empty() {
                let row: Vec<String> = headers
                    .iter()
                    .map(|c| inlines_to_plain_text(c).trim().to_string())
                    .collect();
                lines.push(row.join("\t"));
            }
            for row in rows {
                let cols: Vec<String> = row
                    .iter()
                    .map(|c| inlines_to_plain_text(c).trim().to_string())
                    .collect();
                lines.push(cols.join("\t"));
            }
            if !lines.is_empty() {
                out.push(lines.join("\n"));
            }
        }
        Block::CodeBlock { code, .. } => {
            let trimmed = code.trim_end_matches('\n');
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
        Block::MathDisplay(tex) => {
            let uni = latex_to_unicode(tex);
            if !uni.is_empty() {
                out.push(uni);
            }
        }
        Block::BlockQuote(inner) => {
            for b in inner {
                render_raw_block(b, out, warnings);
            }
        }
        Block::HorizontalRule => {}
        Block::Image { alt, .. } => {
            if !alt.trim().is_empty() {
                out.push(alt.trim().to_string());
            }
            warnings.push("image dropped in txt_raw output".to_string());
        }
        Block::PageBreak => out.push("\x0c".to_string()),
    }
}

fn collect_list_items(items: &[ListItem], out: &mut Vec<String>, warnings: &mut Vec<String>) {
    for item in items {
        for block in &item.blocks {
            match block {
                Block::Paragraph(inlines) => {
                    let text = inlines_to_plain_text(inlines).trim().to_string();
                    if !text.is_empty() {
                        out.push(text);
                    }
                }
                Block::List { items: sub, .. } => collect_list_items(sub, out, warnings),
                other => {
                    let mut nested = Vec::new();
                    render_raw_block(other, &mut nested, warnings);
                    out.extend(nested);
                }
            }
        }
    }
}

