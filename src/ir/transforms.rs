use crate::ir::encoding::{clean_prose_artifacts, normalize_utf8_text};
use crate::ir::math::split_inline_bare_latex;
use crate::ir::{Block, Document, Inline, ListItem};

/// Options controlling pure IR -> IR normalization passes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NormalizeOptions {
    /// Expands PDF ligatures and strips NBSP/ZWSP inside prose nodes (never inside code).
    pub clean_pdf_prose: bool,
}

/// Applies idempotent normalization passes across the entire Canonical IR document.
pub fn normalize_document(doc: &mut Document, options: NormalizeOptions) {
    if let Some(title) = doc.metadata.title.as_mut() {
        *title = normalize_utf8_text(title).trim().to_string();
    }
    if let Some(author) = doc.metadata.author.as_mut() {
        *author = normalize_utf8_text(author).trim().to_string();
    }
    if let Some(date) = doc.metadata.date.as_mut() {
        *date = normalize_utf8_text(date).trim().to_string();
    }
    if let Some(language) = doc.metadata.language.as_mut() {
        *language = normalize_utf8_text(language).trim().to_string();
    }

    let blocks = std::mem::take(&mut doc.blocks);
    doc.blocks = normalize_blocks(blocks, options);
}

fn normalize_blocks(blocks: Vec<Block>, options: NormalizeOptions) -> Vec<Block> {
    let mut out = Vec::with_capacity(blocks.len());
    for block in blocks {
        match block {
            Block::Heading { level, content } => {
                let normalized = normalize_inlines(content, options);
                if !normalized.is_empty() {
                    out.push(Block::Heading {
                        level: level.clamp(1, 6),
                        content: normalized,
                    });
                }
            }
            Block::Paragraph(content) => {
                let normalized = normalize_inlines(content, options);
                if !normalized.is_empty() {
                    out.push(Block::Paragraph(normalized));
                }
            }
            Block::List {
                ordered,
                start,
                items,
            } => {
                let items: Vec<ListItem> = items
                    .into_iter()
                    .map(|item| ListItem {
                        checked: item.checked,
                        blocks: normalize_blocks(item.blocks, options),
                    })
                    .filter(|item| !item.blocks.is_empty())
                    .collect();
                if !items.is_empty() {
                    out.push(Block::List {
                        ordered,
                        start: start.max(1),
                        items,
                    });
                }
            }
            Block::Table {
                headers,
                alignments,
                rows,
            } => {
                let headers: Vec<Vec<Inline>> = headers
                    .into_iter()
                    .map(|cell| normalize_inlines(cell, options))
                    .collect();
                let rows: Vec<Vec<Vec<Inline>>> = rows
                    .into_iter()
                    .map(|row| {
                        row.into_iter()
                            .map(|cell| normalize_inlines(cell, options))
                            .collect()
                    })
                    .collect();
                if !headers.is_empty() || !rows.is_empty() {
                    out.push(Block::Table {
                        headers,
                        alignments,
                        rows,
                    });
                }
            }
            Block::CodeBlock { language, code } => {
                // Keep code literals exact; only normalize line endings and NFC.
                let clean_code = normalize_utf8_text(&code);
                let clean_lang = language
                    .map(|l| normalize_utf8_text(&l).trim().to_string())
                    .filter(|l| !l.is_empty());
                out.push(Block::CodeBlock {
                    language: clean_lang,
                    code: clean_code,
                });
            }
            Block::MathDisplay(tex) => {
                let clean_tex = normalize_utf8_text(&tex).trim().to_string();
                if !clean_tex.is_empty() {
                    out.push(Block::MathDisplay(clean_tex));
                }
            }
            Block::BlockQuote(inner) => {
                let normalized = normalize_blocks(inner, options);
                if !normalized.is_empty() {
                    out.push(Block::BlockQuote(normalized));
                }
            }
            Block::HorizontalRule => out.push(Block::HorizontalRule),
            Block::Image { alt, url, title } => out.push(Block::Image {
                alt: normalize_utf8_text(&alt),
                url: normalize_utf8_text(&url).trim().to_string(),
                title: title.map(|t| normalize_utf8_text(&t)),
            }),
            Block::PageBreak => out.push(Block::PageBreak),
        }
    }
    out
}

fn normalize_inlines(inlines: Vec<Inline>, options: NormalizeOptions) -> Vec<Inline> {
    // Pass 1: normalize text and merge adjacent `Inline::Text` chunks BEFORE running inline
    // bare-LaTeX extraction. `pulldown-cmark` splits text around punctuation such as `_` or `{`,
    // so expressions like `R_{carga}` or `R_{\text{carga}}` arrive fragmented across multiple
    // `Text` events and must be coalesced first.
    let mut coalesced: Vec<Inline> = Vec::with_capacity(inlines.len());
    for inline in inlines {
        let normalized = match inline {
            Inline::Text(text) => {
                let cleaned = if options.clean_pdf_prose {
                    clean_prose_artifacts(&text)
                } else {
                    normalize_utf8_text(&text)
                };
                if cleaned.is_empty() {
                    continue;
                }
                Inline::Text(cleaned)
            }
            Inline::Strong(children) => Inline::Strong(normalize_inlines(children, options)),
            Inline::Emphasis(children) => Inline::Emphasis(normalize_inlines(children, options)),
            Inline::Strikethrough(children) => {
                Inline::Strikethrough(normalize_inlines(children, options))
            }
            Inline::Code(code) => Inline::Code(normalize_utf8_text(&code)),
            Inline::Math(tex) => {
                let clean = normalize_utf8_text(&tex).trim().to_string();
                if clean.is_empty() {
                    continue;
                }
                Inline::Math(clean)
            }
            Inline::Link { label, url, title } => Inline::Link {
                label: normalize_inlines(label, options),
                url: normalize_utf8_text(&url).trim().to_string(),
                title: title.map(|t| normalize_utf8_text(&t)),
            },
            Inline::Image { alt, url, title } => Inline::Image {
                alt: normalize_utf8_text(&alt),
                url: normalize_utf8_text(&url).trim().to_string(),
                title: title.map(|t| normalize_utf8_text(&t)),
            },
            Inline::SoftBreak => Inline::SoftBreak,
            Inline::HardBreak => Inline::HardBreak,
            Inline::FootnoteRef(label) => Inline::FootnoteRef(normalize_utf8_text(&label)),
        };
        push_merged_inline(&mut coalesced, normalized);
    }

    // Pass 2: split bare inline LaTeX tokens (`R_{carga}`, `10\text{ A}`, `0{,}23\text{ A}`,
    // `W_p`, `P_1`, `\frac{...}{...}`) out of coalesced `Inline::Text` nodes.
    let mut merged: Vec<Inline> = Vec::with_capacity(coalesced.len());
    for inline in coalesced {
        match inline {
            Inline::Text(text) => {
                for piece in split_inline_bare_latex(&text) {
                    push_merged_inline(&mut merged, piece);
                }
            }
            other => merged.push(other),
        }
    }
    merged
}

fn push_merged_inline(merged: &mut Vec<Inline>, next: Inline) {
    if let (Some(Inline::Text(prev)), Inline::Text(next_s)) = (merged.last_mut(), &next) {
        prev.push_str(next_s);
    } else {
        merged.push(next);
    }
}

