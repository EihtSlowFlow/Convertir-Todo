use crate::ir::encoding::decode_bytes;
use crate::ir::{Block, ColumnAlignment, Document, DocumentMetadata, Inline, ListItem};
use crate::pipeline::{ConversionError, ConversionOptions, DocumentReader, ReadOutput};

/// Reads docs-style structured plain text (`txt_docs`) conservatively into Canonical IR.
pub struct TxtDocsReader;

/// Reads raw unformatted plain text (`txt_raw`) into paragraphs and page breaks.
pub struct TxtRawReader;

impl DocumentReader for TxtRawReader {
    fn format_id(&self) -> &'static str {
        "txt_raw"
    }

    fn read(
        &self,
        input: &[u8],
        _options: &ConversionOptions,
    ) -> Result<ReadOutput, ConversionError> {
        let decoded = decode_bytes(input);
        let metadata = DocumentMetadata {
            source_encoding: Some(decoded.encoding),
            ..Default::default()
        };

        let mut blocks = Vec::new();
        for (page_idx, page) in decoded.text.split('\x0c').enumerate() {
            if page_idx > 0 {
                blocks.push(Block::PageBreak);
            }
            let mut para_lines: Vec<&str> = Vec::new();
            for line in page.lines() {
                if line.trim().is_empty() {
                    flush_raw_paragraph(&mut para_lines, &mut blocks);
                } else {
                    para_lines.push(line.trim_end());
                }
            }
            flush_raw_paragraph(&mut para_lines, &mut blocks);
        }

        Ok(ReadOutput {
            document: Document { metadata, blocks },
            warnings: decoded.warnings,
            clean_pdf_prose: false,
        })
    }
}

fn flush_raw_paragraph(lines: &mut Vec<&str>, blocks: &mut Vec<Block>) {
    if lines.is_empty() {
        return;
    }
    let text = lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
    lines.clear();
    if !text.is_empty() {
        blocks.push(Block::Paragraph(vec![Inline::Text(text)]));
    }
}

impl DocumentReader for TxtDocsReader {
    fn format_id(&self) -> &'static str {
        "txt_docs"
    }

    fn read(
        &self,
        input: &[u8],
        _options: &ConversionOptions,
    ) -> Result<ReadOutput, ConversionError> {
        let decoded = decode_bytes(input);
        let metadata = DocumentMetadata {
            source_encoding: Some(decoded.encoding),
            ..Default::default()
        };

        let mut blocks = Vec::new();
        for (page_idx, page) in decoded.text.split('\x0c').enumerate() {
            if page_idx > 0 {
                blocks.push(Block::PageBreak);
            }
            parse_txt_docs_page(page, &mut blocks);
        }

        Ok(ReadOutput {
            document: Document { metadata, blocks },
            warnings: decoded.warnings,
            clean_pdf_prose: false,
        })
    }
}

fn parse_txt_docs_page(page: &str, blocks: &mut Vec<Block>) {
    let lines: Vec<&str> = page.lines().collect();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Underlined heading: text line followed by `===` (H1) or `---` (H2).
        if let Some(next_line) = lines.get(i + 1) {
            let next_trim = next_line.trim();
            if is_underline(next_trim, '=') {
                blocks.push(Block::Heading {
                    level: 1,
                    content: vec![Inline::Text(trimmed.to_string())],
                });
                i += 2;
                continue;
            }
            if is_underline(next_trim, '-') && !trimmed.starts_with('|') && !trimmed.starts_with('+') {
                blocks.push(Block::Heading {
                    level: 2,
                    content: vec![Inline::Text(trimmed.to_string())],
                });
                i += 2;
                continue;
            }
        }

        // ATX-style heading (`### Heading`).
        if let Some((level, title)) = parse_atx_heading(trimmed) {
            blocks.push(Block::Heading {
                level,
                content: vec![Inline::Text(title.to_string())],
            });
            i += 1;
            continue;
        }

        // Standalone horizontal rule (`---` or `***` or `___`).
        if is_horizontal_rule(trimmed) {
            blocks.push(Block::HorizontalRule);
            i += 1;
            continue;
        }

        // Fenced code block (``` or ~~~).
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fence_char = trimmed.chars().next().unwrap_or('`');
            let fence_len = trimmed.chars().take_while(|&c| c == fence_char).count();
            let lang = trimmed[fence_len..].trim();
            let language = if lang.is_empty() {
                None
            } else {
                Some(lang.to_string())
            };
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                let candidate = lines[i].trim();
                if candidate.chars().take_while(|&c| c == fence_char).count() >= fence_len
                    && candidate.chars().all(|c| c == fence_char)
                {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            blocks.push(Block::CodeBlock {
                language,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // ASCII boxed table (`+---+---+` followed by `| ... |`).
        if is_ascii_table_border(trimmed)
            && lines.get(i + 1).is_some_and(|l| l.trim().starts_with('|'))
            && let Some((table, next_idx)) = parse_ascii_table(&lines, i)
        {
            blocks.push(table);
            i = next_idx;
            continue;
        }

        // Tab-separated table (2+ consecutive lines containing `\t` cells).
        if is_tsv_line(line) && lines.get(i + 1).is_some_and(|next| is_tsv_line(next)) {
            let (table, next_idx) = parse_tsv_table(&lines, i);
            blocks.push(table);
            i = next_idx;
            continue;
        }

        // Blockquote lines prefixed with `> `.
        if trimmed.starts_with('>') {
            let mut quote_lines = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                let content = lines[i]
                    .trim_start()
                    .strip_prefix('>')
                    .unwrap_or_default()
                    .strip_prefix(' ')
                    .unwrap_or_else(|| lines[i].trim_start().strip_prefix('>').unwrap_or_default());
                quote_lines.push(content);
                i += 1;
            }
            let mut inner_blocks = Vec::new();
            parse_txt_docs_page(&quote_lines.join("\n"), &mut inner_blocks);
            if !inner_blocks.is_empty() {
                blocks.push(Block::BlockQuote(inner_blocks));
            }
            continue;
        }

        // Bullet or numbered list with hanging-indent continuation.
        if let Some((ordered, start, _, _)) = parse_list_marker(trimmed) {
            let mut items = Vec::new();
            while i < lines.len() {
                let current_trim = lines[i].trim();
                if current_trim.is_empty() {
                    break;
                }
                let Some((item_ordered, _, checked, first_text)) = parse_list_marker(current_trim)
                else {
                    break;
                };
                if item_ordered != ordered {
                    break;
                }
                let mut item_text = first_text.to_string();
                i += 1;
                while i < lines.len() {
                    let cont = lines[i];
                    let cont_trim = cont.trim();
                    if cont_trim.is_empty() || parse_list_marker(cont_trim).is_some() {
                        break;
                    }
                    if cont.starts_with("  ") || cont.starts_with('\t') {
                        if !item_text.is_empty() {
                            item_text.push(' ');
                        }
                        item_text.push_str(cont_trim);
                        i += 1;
                    } else {
                        break;
                    }
                }
                items.push(ListItem {
                    checked,
                    blocks: vec![Block::Paragraph(vec![Inline::Text(item_text)])],
                });
            }
            if !items.is_empty() {
                blocks.push(Block::List {
                    ordered,
                    start,
                    items,
                });
                continue;
            }
        }

        // Default: consume paragraph lines until blank line or next structural marker.
        let mut para = Vec::new();
        while i < lines.len() {
            let cur = lines[i].trim();
            if cur.is_empty()
                || parse_atx_heading(cur).is_some()
                || is_horizontal_rule(cur)
                || is_ascii_table_border(cur)
                || cur.starts_with("```")
                || cur.starts_with("~~~")
                || cur.starts_with('>')
                || parse_list_marker(cur).is_some()
            {
                break;
            }
            if lines.get(i + 1).is_some_and(|n| {
                let nt = n.trim();
                is_underline(nt, '=') || is_underline(nt, '-')
            }) && !para.is_empty()
            {
                break;
            }
            para.push(cur);
            i += 1;
        }
        if !para.is_empty() {
            blocks.push(Block::Paragraph(vec![Inline::Text(para.join(" "))]));
        }
    }
}

fn is_underline(s: &str, ch: char) -> bool {
    s.len() >= 3 && s.chars().all(|c| c == ch)
}

fn is_horizontal_rule(s: &str) -> bool {
    s.len() >= 3
        && (s.chars().all(|c| c == '-')
            || s.chars().all(|c| c == '*')
            || s.chars().all(|c| c == '_'))
}

fn is_ascii_table_border(s: &str) -> bool {
    s.len() >= 5
        && s.starts_with('+')
        && s.ends_with('+')
        && s.chars().all(|c| matches!(c, '+' | '-' | '='))
}

fn is_tsv_line(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty()
        && !line.starts_with('\t')
        && !line.starts_with("    ")
        && trimmed.contains('\t')
        && trimmed.split('\t').count() >= 2
}

fn parse_tsv_table(lines: &[&str], start: usize) -> (Block, usize) {
    let mut raw_rows: Vec<Vec<String>> = Vec::new();
    let mut i = start;
    while i < lines.len() && is_tsv_line(lines[i]) {
        raw_rows.push(
            lines[i]
                .split('\t')
                .map(|cell| cell.trim().to_string())
                .collect(),
        );
        i += 1;
    }

    let col_count = raw_rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut iter = raw_rows.into_iter().map(|mut row| {
        row.resize(col_count, String::new());
        row.into_iter()
            .map(|c| {
                if c.is_empty() {
                    Vec::new()
                } else {
                    vec![Inline::Text(c)]
                }
            })
            .collect::<Vec<_>>()
    });

    let headers = iter.next().unwrap_or_default();
    let rows: Vec<Vec<Vec<Inline>>> = iter.collect();
    (
        Block::Table {
            headers,
            alignments: vec![ColumnAlignment::Left; col_count],
            rows,
        },
        i,
    )
}

fn parse_atx_heading(s: &str) -> Option<(u8, &str)> {
    let hashes = s.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&hashes) {
        let rest = s.get(hashes..)?;
        if let Some(title) = rest.strip_prefix(' ') {
            let trimmed = title.trim();
            if !trimmed.is_empty() {
                return Some((hashes as u8, trimmed));
            }
        }
    }
    None
}

fn parse_list_marker(s: &str) -> Option<(bool, u64, Option<bool>, &str)> {
    for prefix in ["- ", "* ", "+ "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            let (checked, content) = parse_task_prefix(rest);
            return Some((false, 1, checked, content.trim()));
        }
    }

    let digit_len = s.chars().take_while(char::is_ascii_digit).count();
    if digit_len > 0 {
        let rest = s.get(digit_len..)?;
        if let Some(after) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))
            && let Ok(num) = s[..digit_len].parse::<u64>()
        {
            let (checked, content) = parse_task_prefix(after);
            return Some((true, num, checked, content.trim()));
        }
    }
    None
}

fn parse_task_prefix(s: &str) -> (Option<bool>, &str) {
    if let Some(rest) = s.strip_prefix("[x] ").or_else(|| s.strip_prefix("[X] ")) {
        (Some(true), rest)
    } else if let Some(rest) = s.strip_prefix("[ ] ") {
        (Some(false), rest)
    } else {
        (None, s)
    }
}

fn parse_ascii_table(lines: &[&str], start: usize) -> Option<(Block, usize)> {
    let mut i = start;
    let mut row_groups: Vec<Vec<Vec<String>>> = Vec::new();
    let mut header_split_idx: Option<usize> = None;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        if is_ascii_table_border(trimmed) {
            if trimmed.contains('=') && header_split_idx.is_none() && !row_groups.is_empty() {
                header_split_idx = Some(row_groups.len());
            }
            i += 1;
            continue;
        }
        if trimmed.starts_with('|') && trimmed.ends_with('|') {
            let mut physical_rows: Vec<Vec<String>> = Vec::new();
            while i < lines.len() {
                let row_trim = lines[i].trim();
                if row_trim.starts_with('|') && row_trim.ends_with('|') {
                    let inner = &row_trim[1..row_trim.len() - 1];
                    let cells: Vec<String> =
                        inner.split('|').map(|c| c.trim().to_string()).collect();
                    physical_rows.push(cells);
                    i += 1;
                } else {
                    break;
                }
            }
            if !physical_rows.is_empty() {
                row_groups.push(physical_rows);
            }
        } else {
            break;
        }
    }

    if row_groups.is_empty() {
        return None;
    }

    let merged_rows: Vec<Vec<Vec<Inline>>> = row_groups
        .into_iter()
        .map(|group| {
            let col_count = group.iter().map(Vec::len).max().unwrap_or(0);
            let mut cols = vec![Vec::<String>::new(); col_count];
            for line_cells in group {
                for (c_idx, val) in line_cells.into_iter().enumerate() {
                    if !val.is_empty()
                        && let Some(col) = cols.get_mut(c_idx)
                    {
                        col.push(val);
                    }
                }
            }
            cols.into_iter()
                .map(|parts| vec![Inline::Text(parts.join(" "))])
                .collect()
        })
        .collect();

    let (headers, rows) = if let Some(split) = header_split_idx {
        let mut iter = merged_rows.into_iter();
        let head = iter.next().unwrap_or_default();
        let body: Vec<_> = iter.skip(split.saturating_sub(1)).collect();
        (head, body)
    } else if merged_rows.len() > 1 {
        let mut iter = merged_rows.into_iter();
        let head = iter.next().unwrap_or_default();
        (head, iter.collect())
    } else {
        (Vec::new(), merged_rows)
    };

    let col_count = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    let alignments = vec![ColumnAlignment::Left; col_count];

    Some((
        Block::Table {
            headers,
            alignments,
            rows,
        },
        i,
    ))
}
