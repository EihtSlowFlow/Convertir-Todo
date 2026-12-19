use ammonia::Builder as AmmoniaBuilder;
use scraper::{ElementRef, Html, Node, Selector};

use crate::ir::encoding::decode_bytes;
use crate::ir::{Block, ColumnAlignment, Document, DocumentMetadata, Inline, ListItem};
use crate::pipeline::{ConversionError, ConversionOptions, DocumentReader, ReadOutput};

/// Sanitizes untrusted HTML with `ammonia` and parses semantic HTML5 with `scraper` into Canonical IR.
pub struct HtmlReader;

impl DocumentReader for HtmlReader {
    fn format_id(&self) -> &'static str {
        "html"
    }

    fn read(
        &self,
        input: &[u8],
        _options: &ConversionOptions,
    ) -> Result<ReadOutput, ConversionError> {
        let decoded = decode_bytes(input);
        let mut metadata = DocumentMetadata {
            source_encoding: Some(decoded.encoding),
            ..Default::default()
        };

        // Extract <title> and <html lang> safely from parsed DOM before sanitizing body.
        let raw_dom = Html::parse_document(&decoded.text);
        if let Ok(title_sel) = Selector::parse("title")
            && let Some(title_el) = raw_dom.select(&title_sel).next()
        {
            let title_txt: String = title_el.text().collect();
            let trimmed = title_txt.trim();
            if !trimmed.is_empty() {
                metadata.title = Some(trimmed.to_string());
            }
        }
        if let Ok(html_sel) = Selector::parse("html")
            && let Some(html_el) = raw_dom.select(&html_sel).next()
            && let Some(lang) = html_el.value().attr("lang")
        {
            let trimmed = lang.trim();
            if !trimmed.is_empty() {
                metadata.language = Some(trimmed.to_string());
            }
        }

        // Extract body inner HTML if <body> exists, otherwise sanitize the whole fragment.
        let raw_body_html = if let Ok(body_sel) = Selector::parse("body")
            && let Some(body_el) = raw_dom.select(&body_sel).next()
        {
            body_el.inner_html()
        } else {
            decoded.text.clone()
        };

        // Sanitize untrusted HTML rigorously with ammonia (strips <script>, <style>, event handlers, javascript: URLs).
        let sanitized = AmmoniaBuilder::default()
            .add_tag_attributes("code", &["class"])
            .add_tag_attributes("input", &["type", "checked", "disabled"])
            .add_tags(&["input"])
            .clean(&raw_body_html)
            .to_string();

        let clean_dom = Html::parse_fragment(&sanitized);
        let mut blocks = Vec::new();
        collect_blocks_from_children(clean_dom.root_element(), &mut blocks);

        Ok(ReadOutput {
            document: Document { metadata, blocks },
            warnings: decoded.warnings,
            clean_pdf_prose: false,
        })
    }
}

fn collect_blocks_from_children(parent: ElementRef<'_>, out: &mut Vec<Block>) {
    let mut pending_inlines: Vec<Inline> = Vec::new();

    for child in parent.children() {
        match child.value() {
            Node::Text(t) => {
                let normalized = collapse_inline_whitespace(t);
                if !normalized.is_empty() {
                    pending_inlines.push(Inline::Text(normalized));
                }
            }
            Node::Element(el) => {
                let tag = el.name().to_ascii_lowercase();
                let Some(el_ref) = ElementRef::wrap(child) else {
                    continue;
                };
                if is_block_tag(&tag) {
                    flush_pending_paragraph(&mut pending_inlines, out);
                    parse_block_element(&tag, el_ref, out);
                } else {
                    collect_inline_element(&tag, el_ref, &mut pending_inlines);
                }
            }
            _ => {}
        }
    }

    flush_pending_paragraph(&mut pending_inlines, out);
}

fn flush_pending_paragraph(pending: &mut Vec<Inline>, out: &mut Vec<Block>) {
    let inlines = std::mem::take(pending);
    let has_content = inlines.iter().any(|i| match i {
        Inline::Text(t) => !t.trim().is_empty(),
        _ => true,
    });
    if has_content {
        out.push(Block::Paragraph(trim_edge_spaces(inlines)));
    }
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "h1" | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "p"
            | "ul"
            | "ol"
            | "table"
            | "pre"
            | "blockquote"
            | "hr"
            | "div"
            | "section"
            | "article"
            | "main"
            | "header"
            | "footer"
            | "aside"
            | "figure"
            | "figcaption"
    )
}

fn parse_block_element(tag: &str, el: ElementRef<'_>, out: &mut Vec<Block>) {
    match tag {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = tag.as_bytes().get(1).map(|b| b - b'0').unwrap_or(1);
            let mut inlines = Vec::new();
            collect_inlines_from_children(el, &mut inlines);
            let trimmed = trim_edge_spaces(inlines);
            if !trimmed.is_empty() {
                out.push(Block::Heading {
                    level,
                    content: trimmed,
                });
            }
        }
        "p" => {
            let mut inlines = Vec::new();
            collect_inlines_from_children(el, &mut inlines);
            let trimmed = trim_edge_spaces(inlines);
            if let [Inline::Image { alt, url, title }] = trimmed.as_slice() {
                out.push(Block::Image {
                    alt: alt.clone(),
                    url: url.clone(),
                    title: title.clone(),
                });
            } else if !trimmed.is_empty() {
                out.push(Block::Paragraph(trimmed));
            }
        }
        "ul" | "ol" => {
            let ordered = tag == "ol";
            let start = el
                .value()
                .attr("start")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(1);
            let mut items = Vec::new();
            for child in el.children() {
                if let Some(li_el) = ElementRef::wrap(child)
                    && li_el.value().name().eq_ignore_ascii_case("li")
                {
                    let checked = detect_task_checkbox(li_el);
                    let mut item_blocks = Vec::new();
                    collect_blocks_from_children(li_el, &mut item_blocks);
                    if !item_blocks.is_empty() {
                        items.push(ListItem {
                            checked,
                            blocks: item_blocks,
                        });
                    }
                }
            }
            if !items.is_empty() {
                out.push(Block::List {
                    ordered,
                    start,
                    items,
                });
            }
        }
        "table" => {
            if let Some(table) = parse_html_table(el) {
                out.push(table);
            }
        }
        "pre" => {
            let code_el = el
                .children()
                .filter_map(ElementRef::wrap)
                .find(|c| c.value().name().eq_ignore_ascii_case("code"));
            let (language, code_text) = if let Some(c_el) = code_el {
                let lang = c_el
                    .value()
                    .attr("class")
                    .and_then(|cls| {
                        cls.split_whitespace()
                            .find_map(|tok| tok.strip_prefix("language-"))
                    })
                    .map(str::to_string);
                (lang, c_el.text().collect::<String>())
            } else {
                (None, el.text().collect::<String>())
            };
            out.push(Block::CodeBlock {
                language,
                code: code_text,
            });
        }
        "blockquote" => {
            let mut inner = Vec::new();
            collect_blocks_from_children(el, &mut inner);
            if !inner.is_empty() {
                out.push(Block::BlockQuote(inner));
            }
        }
        "hr" => out.push(Block::HorizontalRule),
        _ => collect_blocks_from_children(el, out),
    }
}

fn detect_task_checkbox(li: ElementRef<'_>) -> Option<bool> {
    let Ok(sel) = Selector::parse("input[type='checkbox']") else {
        return None;
    };
    let input = li.select(&sel).next()?;
    Some(input.value().attr("checked").is_some())
}

fn parse_html_table(table_el: ElementRef<'_>) -> Option<Block> {
    let tr_sel = Selector::parse("tr").ok()?;
    let mut headers: Vec<Vec<Inline>> = Vec::new();
    let mut rows: Vec<Vec<Vec<Inline>>> = Vec::new();

    for tr in table_el.select(&tr_sel) {
        let mut cells: Vec<Vec<Inline>> = Vec::new();
        let mut all_th = true;
        let mut cell_count = 0usize;

        for child in tr.children() {
            let Some(cell_el) = ElementRef::wrap(child) else {
                continue;
            };
            let name = cell_el.value().name().to_ascii_lowercase();
            if name != "th" && name != "td" {
                continue;
            }
            if name != "th" {
                all_th = false;
            }
            cell_count += 1;
            let mut inlines = Vec::new();
            collect_inlines_from_children(cell_el, &mut inlines);
            cells.push(trim_edge_spaces(inlines));
        }

        if cell_count == 0 {
            continue;
        }
        if headers.is_empty() && all_th {
            headers = cells;
        } else {
            rows.push(cells);
        }
    }

    let col_count = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 {
        return None;
    }

    Some(Block::Table {
        headers,
        alignments: vec![ColumnAlignment::Left; col_count],
        rows,
    })
}

fn collect_inlines_from_children(el: ElementRef<'_>, out: &mut Vec<Inline>) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => {
                let collapsed = collapse_inline_whitespace(t);
                if !collapsed.is_empty() {
                    out.push(Inline::Text(collapsed));
                }
            }
            Node::Element(child_el) => {
                let tag = child_el.name().to_ascii_lowercase();
                if let Some(child_ref) = ElementRef::wrap(child) {
                    collect_inline_element(&tag, child_ref, out);
                }
            }
            _ => {}
        }
    }
}

fn collect_inline_element(tag: &str, el: ElementRef<'_>, out: &mut Vec<Inline>) {
    match tag {
        "strong" | "b" => {
            let mut inner = Vec::new();
            collect_inlines_from_children(el, &mut inner);
            if !inner.is_empty() {
                out.push(Inline::Strong(inner));
            }
        }
        "em" | "i" => {
            let mut inner = Vec::new();
            collect_inlines_from_children(el, &mut inner);
            if !inner.is_empty() {
                out.push(Inline::Emphasis(inner));
            }
        }
        "del" | "s" | "strike" => {
            let mut inner = Vec::new();
            collect_inlines_from_children(el, &mut inner);
            if !inner.is_empty() {
                out.push(Inline::Strikethrough(inner));
            }
        }
        "code" | "kbd" | "samp" => {
            let code_txt: String = el.text().collect();
            if !code_txt.is_empty() {
                out.push(Inline::Code(code_txt));
            }
        }
        "a" => {
            let url = el.value().attr("href").unwrap_or_default().to_string();
            let title = el.value().attr("title").map(str::to_string);
            let mut label = Vec::new();
            collect_inlines_from_children(el, &mut label);
            if url.is_empty() {
                out.extend(label);
            } else {
                out.push(Inline::Link { label, url, title });
            }
        }
        "img" => {
            let url = el.value().attr("src").unwrap_or_default().to_string();
            let alt = el.value().attr("alt").unwrap_or_default().to_string();
            let title = el.value().attr("title").map(str::to_string);
            if !url.is_empty() || !alt.is_empty() {
                out.push(Inline::Image { alt, url, title });
            }
        }
        "br" => out.push(Inline::HardBreak),
        "input" => {}
        _ => collect_inlines_from_children(el, out),
    }
}

fn collapse_inline_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn trim_edge_spaces(mut inlines: Vec<Inline>) -> Vec<Inline> {
    if let Some(Inline::Text(first)) = inlines.first_mut() {
        let trimmed = first.trim_start().to_string();
        *first = trimmed;
    }
    if let Some(Inline::Text(last)) = inlines.last_mut() {
        let trimmed = last.trim_end().to_string();
        *last = trimmed;
    }
    inlines.retain(|i| !matches!(i, Inline::Text(t) if t.is_empty()));
    inlines
}

