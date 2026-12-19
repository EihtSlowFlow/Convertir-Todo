use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::ir::encoding::decode_bytes;
use crate::ir::math::preprocess_markdown_math;
use crate::ir::{Block, ColumnAlignment, Document, DocumentMetadata, Inline, ListItem};
use crate::pipeline::{ConversionError, ConversionOptions, DocumentReader, ReadOutput};
use crate::readers::HtmlReader;

/// Parses CommonMark + GFM Markdown with optional YAML frontmatter into Canonical IR.
pub struct MarkdownReader;

impl DocumentReader for MarkdownReader {
    fn format_id(&self) -> &'static str {
        "md"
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

        let body = extract_yaml_frontmatter(&decoded.text, &mut metadata);
        let with_tsv_tables = preprocess_tsv_tables(body);
        let normalized_body = preprocess_markdown_math(&with_tsv_tables);
        let blocks = parse_markdown_body(&normalized_body);

        Ok(ReadOutput {
            document: Document { metadata, blocks },
            warnings: decoded.warnings,
            clean_pdf_prose: false,
        })
    }
}

/// Converts runs of 2+ tab-separated lines (TSV tables pasted from spreadsheets,
/// NotebookLM, or web tables) into GFM pipe tables while skipping fenced code blocks.
fn preprocess_tsv_tables(input: &str) -> String {
    if !input.contains('\t') {
        return input.to_string();
    }

    let lines: Vec<&str> = input.split('\n').collect();
    let mut out = String::with_capacity(input.len() + 64);
    let mut i = 0usize;
    let mut active_fence: Option<(char, usize)> = None;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if let Some((fch, flen)) = active_fence {
            out.push_str(line);
            if i + 1 < lines.len() {
                out.push('\n');
            }
            let run = trimmed.chars().take_while(|&c| c == fch).count();
            if run >= flen && trimmed.chars().all(|c| c == fch) {
                active_fence = None;
            }
            i += 1;
            continue;
        }
        if let Some(first) = trimmed.chars().next()
            && (first == '`' || first == '~')
        {
            let count = trimmed.chars().take_while(|&c| c == first).count();
            if count >= 3 {
                active_fence = Some((first, count));
                out.push_str(line);
                if i + 1 < lines.len() {
                    out.push('\n');
                }
                i += 1;
                continue;
            }
        }

        if is_tsv_table_row(line) {
            let mut run = vec![line];
            let mut j = i + 1;
            while j < lines.len() && is_tsv_table_row(lines[j]) {
                run.push(lines[j]);
                j += 1;
            }
            if run.len() >= 2 {
                let parsed_rows: Vec<Vec<&str>> = run
                    .iter()
                    .map(|row| row.split('\t').map(str::trim).collect())
                    .collect();
                let col_count = parsed_rows.iter().map(Vec::len).max().unwrap_or(0);
                if col_count >= 2 {
                    if !out.is_empty() && !out.ends_with("\n\n") {
                        if !out.ends_with('\n') {
                            out.push('\n');
                        }
                        out.push('\n');
                    }
                    for (r_idx, row) in parsed_rows.iter().enumerate() {
                        out.push('|');
                        for c in 0..col_count {
                            let cell = row.get(c).copied().unwrap_or("").replace('|', "\\|");
                            out.push(' ');
                            out.push_str(&cell);
                            out.push_str(" |");
                        }
                        out.push('\n');
                        if r_idx == 0 {
                            out.push('|');
                            for _ in 0..col_count {
                                out.push_str(" --- |");
                            }
                            out.push('\n');
                        }
                    }
                    out.push('\n');
                    i = j;
                    continue;
                }
            }
        }

        out.push_str(line);
        if i + 1 < lines.len() {
            out.push('\n');
        }
        i += 1;
    }

    out
}

fn is_tsv_table_row(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty()
        && !line.starts_with('\t')
        && !line.starts_with("    ")
        && trimmed.contains('\t')
        && trimmed.split('\t').count() >= 2
}

/// Extracts leading YAML frontmatter (`---\n...\n---`) into `DocumentMetadata` if present.
fn extract_yaml_frontmatter<'a>(text: &'a str, metadata: &mut DocumentMetadata) -> &'a str {
    let Some(rest) = text.strip_prefix("---\n") else {
        return text;
    };

    let mut offset = 0usize;
    let mut closing_end = None;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            closing_end = Some(offset + line.len());
            break;
        }
        offset += line.len();
    }

    let Some(end_idx) = closing_end else {
        return text;
    };

    let yaml_block = rest.get(..offset).unwrap_or_default();
    for raw_line in yaml_block.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((raw_key, raw_val)) = line.split_once(':') else {
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase();
        let val = unquote_yaml_scalar(raw_val.trim());
        if key.is_empty() || val.is_empty() {
            continue;
        }
        match key.as_str() {
            "title" => metadata.title = Some(val),
            "author" => metadata.author = Some(val),
            "date" => metadata.date = Some(val),
            "lang" | "language" => metadata.language = Some(val),
            _ => {
                metadata.extra.insert(key, val);
            }
        }
    }

    rest.get(end_idx..).unwrap_or_default()
}

fn unquote_yaml_scalar(raw: &str) -> String {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        raw[1..raw.len() - 1].to_string()
    } else {
        raw.to_string()
    }
}

enum BlockFrame {
    Root(Vec<Block>),
    BlockQuote(Vec<Block>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
    },
    ListItem {
        checked: Option<bool>,
        blocks: Vec<Block>,
    },
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    CodeBlock {
        language: Option<String>,
        code: String,
    },
    Table {
        alignments: Vec<ColumnAlignment>,
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
        in_head: bool,
    },
    TableRow(Vec<Vec<Inline>>),
    TableCell(Vec<Inline>),
}

enum InlineFrame {
    Strong(Vec<Inline>),
    Emphasis(Vec<Inline>),
    Strikethrough(Vec<Inline>),
    Link {
        url: String,
        title: Option<String>,
        inlines: Vec<Inline>,
    },
    Image {
        url: String,
        title: Option<String>,
        alt: String,
    },
}

fn parse_markdown_body(markdown: &str) -> Vec<Block> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_MATH);

    let parser = Parser::new_ext(markdown, opts);
    let mut block_stack: Vec<BlockFrame> = vec![BlockFrame::Root(Vec::new())];
    let mut inline_stack: Vec<InlineFrame> = Vec::new();
    let mut html_table_buf: Option<String> = None;

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => block_stack.push(BlockFrame::Paragraph(Vec::new())),
                Tag::Heading { level, .. } => block_stack.push(BlockFrame::Heading {
                    level: heading_level_to_u8(level),
                    inlines: Vec::new(),
                }),
                Tag::BlockQuote(_) => block_stack.push(BlockFrame::BlockQuote(Vec::new())),
                Tag::CodeBlock(kind) => {
                    let language = match kind {
                        CodeBlockKind::Indented => None,
                        CodeBlockKind::Fenced(info) => info
                            .split_whitespace()
                            .next()
                            .map(str::to_string)
                            .filter(|s| !s.is_empty()),
                    };
                    block_stack.push(BlockFrame::CodeBlock {
                        language,
                        code: String::new(),
                    });
                }
                Tag::List(start_opt) => block_stack.push(BlockFrame::List {
                    ordered: start_opt.is_some(),
                    start: start_opt.unwrap_or(1),
                    items: Vec::new(),
                }),
                Tag::Item => block_stack.push(BlockFrame::ListItem {
                    checked: None,
                    blocks: Vec::new(),
                }),
                Tag::Table(alignments) => block_stack.push(BlockFrame::Table {
                    alignments: alignments.into_iter().map(map_alignment).collect(),
                    headers: Vec::new(),
                    rows: Vec::new(),
                    in_head: false,
                }),
                Tag::TableHead => {
                    if let Some(BlockFrame::Table { in_head, .. }) = block_stack.last_mut() {
                        *in_head = true;
                    }
                }
                Tag::TableRow => block_stack.push(BlockFrame::TableRow(Vec::new())),
                Tag::TableCell => block_stack.push(BlockFrame::TableCell(Vec::new())),
                Tag::Emphasis => inline_stack.push(InlineFrame::Emphasis(Vec::new())),
                Tag::Strong => inline_stack.push(InlineFrame::Strong(Vec::new())),
                Tag::Strikethrough => inline_stack.push(InlineFrame::Strikethrough(Vec::new())),
                Tag::Link {
                    dest_url, title, ..
                } => inline_stack.push(InlineFrame::Link {
                    url: dest_url.into_string(),
                    title: non_empty(title.as_ref()),
                    inlines: Vec::new(),
                }),
                Tag::Image {
                    dest_url, title, ..
                } => inline_stack.push(InlineFrame::Image {
                    url: dest_url.into_string(),
                    title: non_empty(title.as_ref()),
                    alt: String::new(),
                }),
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Paragraph => {
                    if let Some(BlockFrame::Paragraph(inlines)) = block_stack.pop() {
                        let block = match inlines.as_slice() {
                            [Inline::Image { alt, url, title }] => Block::Image {
                                alt: alt.clone(),
                                url: url.clone(),
                                title: title.clone(),
                            },
                            [Inline::Text(t)] if t.trim() == "\x0c" => Block::PageBreak,
                            _ => Block::Paragraph(inlines),
                        };
                        push_block(&mut block_stack, block);
                    }
                }
                TagEnd::Heading(_) => {
                    if let Some(BlockFrame::Heading { level, inlines }) = block_stack.pop() {
                        push_block(
                            &mut block_stack,
                            Block::Heading {
                                level,
                                content: inlines,
                            },
                        );
                    }
                }
                TagEnd::BlockQuote(_) => {
                    if let Some(BlockFrame::BlockQuote(blocks)) = block_stack.pop() {
                        push_block(&mut block_stack, Block::BlockQuote(blocks));
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some(BlockFrame::CodeBlock { language, code }) = block_stack.pop() {
                        let is_math_fence = language
                            .as_deref()
                            .is_some_and(|l| l.eq_ignore_ascii_case("math") || l.eq_ignore_ascii_case("latex"))
                            && !code.contains("\\documentclass");
                        if is_math_fence {
                            push_block(&mut block_stack, Block::MathDisplay(code.trim().to_string()));
                        } else {
                            push_block(&mut block_stack, Block::CodeBlock { language, code });
                        }
                    }
                }
                TagEnd::List(_) => {
                    if let Some(BlockFrame::List {
                        ordered,
                        start,
                        items,
                    }) = block_stack.pop()
                    {
                        push_block(
                            &mut block_stack,
                            Block::List {
                                ordered,
                                start,
                                items,
                            },
                        );
                    }
                }
                TagEnd::Item => {
                    if let Some(BlockFrame::ListItem { checked, blocks }) = block_stack.pop()
                        && let Some(BlockFrame::List { items, .. }) = block_stack.last_mut()
                    {
                        items.push(ListItem { checked, blocks });
                    }
                }
                TagEnd::TableHead => {
                    if let Some(BlockFrame::Table { in_head, .. }) = block_stack.last_mut() {
                        *in_head = false;
                    }
                }
                TagEnd::TableRow => {
                    if let Some(BlockFrame::TableRow(cells)) = block_stack.pop()
                        && let Some(BlockFrame::Table {
                            headers,
                            rows,
                            in_head,
                            ..
                        }) = block_stack.last_mut()
                    {
                        if *in_head && headers.is_empty() {
                            *headers = cells;
                        } else {
                            rows.push(cells);
                        }
                    }
                }
                TagEnd::TableCell => {
                    if let Some(BlockFrame::TableCell(inlines)) = block_stack.pop() {
                        match block_stack.last_mut() {
                            Some(BlockFrame::TableRow(cells)) => cells.push(inlines),
                            Some(BlockFrame::Table {
                                headers, in_head, ..
                            }) if *in_head => headers.push(inlines),
                            _ => {}
                        }
                    }
                }
                TagEnd::Table => {
                    if let Some(BlockFrame::Table {
                        alignments,
                        headers,
                        rows,
                        ..
                    }) = block_stack.pop()
                    {
                        push_block(
                            &mut block_stack,
                            Block::Table {
                                headers,
                                alignments,
                                rows,
                            },
                        );
                    }
                }
                TagEnd::Emphasis => {
                    if let Some(InlineFrame::Emphasis(children)) = inline_stack.pop() {
                        push_inline(&mut block_stack, &mut inline_stack, Inline::Emphasis(children));
                    }
                }
                TagEnd::Strong => {
                    if let Some(InlineFrame::Strong(children)) = inline_stack.pop() {
                        push_inline(&mut block_stack, &mut inline_stack, Inline::Strong(children));
                    }
                }
                TagEnd::Strikethrough => {
                    if let Some(InlineFrame::Strikethrough(children)) = inline_stack.pop() {
                        push_inline(
                            &mut block_stack,
                            &mut inline_stack,
                            Inline::Strikethrough(children),
                        );
                    }
                }
                TagEnd::Link => {
                    if let Some(InlineFrame::Link {
                        url,
                        title,
                        inlines,
                    }) = inline_stack.pop()
                    {
                        push_inline(
                            &mut block_stack,
                            &mut inline_stack,
                            Inline::Link {
                                label: inlines,
                                url,
                                title,
                            },
                        );
                    }
                }
                TagEnd::Image => {
                    if let Some(InlineFrame::Image { url, title, alt }) = inline_stack.pop() {
                        push_inline(
                            &mut block_stack,
                            &mut inline_stack,
                            Inline::Image { alt, url, title },
                        );
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if let Some(BlockFrame::CodeBlock { code, .. }) = block_stack.last_mut() {
                    code.push_str(&text);
                } else if let Some(InlineFrame::Image { alt, .. }) = inline_stack.last_mut() {
                    alt.push_str(&text);
                } else if text.contains('\x0c') && inline_stack.is_empty() {
                    let parts: Vec<&str> = text.split('\x0c').collect();
                    for (idx, part) in parts.iter().enumerate() {
                        if !part.is_empty() {
                            push_inline(
                                &mut block_stack,
                                &mut inline_stack,
                                Inline::Text((*part).to_string()),
                            );
                        }
                        if idx + 1 < parts.len() {
                            push_block(&mut block_stack, Block::PageBreak);
                        }
                    }
                } else {
                    push_inline(
                        &mut block_stack,
                        &mut inline_stack,
                        Inline::Text(text.into_string()),
                    );
                }
            }
            Event::Code(code) => {
                if let Some(InlineFrame::Image { alt, .. }) = inline_stack.last_mut() {
                    alt.push_str(&code);
                } else {
                    push_inline(
                        &mut block_stack,
                        &mut inline_stack,
                        Inline::Code(code.into_string()),
                    );
                }
            }
            Event::InlineMath(tex) => {
                push_inline(
                    &mut block_stack,
                    &mut inline_stack,
                    Inline::Math(tex.into_string()),
                );
            }
            Event::DisplayMath(tex) => {
                let clean = tex.trim().to_string();
                if !clean.is_empty() {
                    if inline_stack.is_empty()
                        && matches!(block_stack.last(), Some(BlockFrame::Paragraph(_)))
                    {
                        if let Some(BlockFrame::Paragraph(existing)) = block_stack.pop() {
                            if !existing.is_empty() {
                                push_block(&mut block_stack, Block::Paragraph(existing));
                            }
                            push_block(&mut block_stack, Block::MathDisplay(clean));
                            block_stack.push(BlockFrame::Paragraph(Vec::new()));
                        }
                    } else {
                        push_inline(&mut block_stack, &mut inline_stack, Inline::Math(clean));
                    }
                }
            }
            Event::SoftBreak => {
                if let Some(BlockFrame::CodeBlock { code, .. }) = block_stack.last_mut() {
                    code.push('\n');
                } else {
                    push_inline(&mut block_stack, &mut inline_stack, Inline::SoftBreak);
                }
            }
            Event::HardBreak => {
                push_inline(&mut block_stack, &mut inline_stack, Inline::HardBreak);
            }
            Event::Rule => {
                push_block(&mut block_stack, Block::HorizontalRule);
            }
            Event::TaskListMarker(checked) => {
                for frame in block_stack.iter_mut().rev() {
                    if let BlockFrame::ListItem {
                        checked: item_checked,
                        ..
                    } = frame
                    {
                        *item_checked = Some(checked);
                        break;
                    }
                }
            }
            Event::FootnoteReference(label) => {
                push_inline(
                    &mut block_stack,
                    &mut inline_stack,
                    Inline::FootnoteRef(label.into_string()),
                );
            }
            Event::Html(html) => {
                let lower = html.to_ascii_lowercase();
                if let Some(buf) = html_table_buf.as_mut() {
                    buf.push_str(&html);
                    if lower.contains("</table>") {
                        let full_table_html = html_table_buf.take().unwrap_or_default();
                        if let Ok(parsed) =
                            HtmlReader.read(full_table_html.as_bytes(), &ConversionOptions::default())
                        {
                            for b in parsed.document.blocks {
                                push_block(&mut block_stack, b);
                            }
                        }
                    }
                } else if lower.contains("<table") {
                    if lower.contains("</table>") {
                        if let Ok(parsed) =
                            HtmlReader.read(html.as_bytes(), &ConversionOptions::default())
                        {
                            for b in parsed.document.blocks {
                                push_block(&mut block_stack, b);
                            }
                        }
                    } else {
                        html_table_buf = Some(html.into_string());
                    }
                } else {
                    let trimmed = html.trim();
                    if trimmed.eq_ignore_ascii_case("<br>") || trimmed.eq_ignore_ascii_case("<br/>") {
                        push_inline(&mut block_stack, &mut inline_stack, Inline::HardBreak);
                    }
                }
            }
            Event::InlineHtml(html) => {
                let trimmed = html.trim();
                if trimmed.eq_ignore_ascii_case("<br>") || trimmed.eq_ignore_ascii_case("<br/>") {
                    push_inline(&mut block_stack, &mut inline_stack, Inline::HardBreak);
                }
            }
        }
    }

    match block_stack.into_iter().next() {
        Some(BlockFrame::Root(blocks)) => blocks,
        _ => Vec::new(),
    }
}

fn push_block(block_stack: &mut [BlockFrame], block: Block) {
    for frame in block_stack.iter_mut().rev() {
        match frame {
            BlockFrame::Root(blocks)
            | BlockFrame::BlockQuote(blocks)
            | BlockFrame::ListItem { blocks, .. } => {
                blocks.push(block);
                return;
            }
            _ => {}
        }
    }
}

fn push_inline(
    block_stack: &mut [BlockFrame],
    inline_stack: &mut [InlineFrame],
    inline: Inline,
) {
    if let Some(top_inline) = inline_stack.last_mut() {
        match top_inline {
            InlineFrame::Strong(v)
            | InlineFrame::Emphasis(v)
            | InlineFrame::Strikethrough(v)
            | InlineFrame::Link { inlines: v, .. } => {
                v.push(inline);
                return;
            }
            InlineFrame::Image { alt, .. } => {
                if let Inline::Text(t) = inline {
                    alt.push_str(&t);
                }
                return;
            }
        }
    }

    match block_stack.last_mut() {
        Some(
            BlockFrame::Paragraph(inlines)
            | BlockFrame::Heading { inlines, .. }
            | BlockFrame::TableCell(inlines),
        ) => inlines.push(inline),
        Some(BlockFrame::ListItem { blocks, .. }) => {
            // Loose or tight list item inline text without an explicit Paragraph wrapper.
            if let Some(Block::Paragraph(inlines)) = blocks.last_mut() {
                inlines.push(inline);
            } else {
                blocks.push(Block::Paragraph(vec![inline]));
            }
        }
        _ => {}
    }
}

fn heading_level_to_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn map_alignment(alignment: Alignment) -> ColumnAlignment {
    match alignment {
        Alignment::None | Alignment::Left => ColumnAlignment::Left,
        Alignment::Center => ColumnAlignment::Center,
        Alignment::Right => ColumnAlignment::Right,
    }
}

fn non_empty(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

