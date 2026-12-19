use std::io::{Cursor, Read};

use docx_rs::{
    DocumentChild, Paragraph, ParagraphChild, Run, RunChild, TableCellContent, TableChild,
    TableRowChild,
};
use zip::ZipArchive;

use crate::bridges::{convert_via_pandoc, external_tool_status};
use crate::ir::{Block, ColumnAlignment, Document, DocumentMetadata, Inline, ListItem};
use crate::pipeline::{ConversionError, ConversionOptions, DocumentReader, ReadOutput};
use crate::readers::MarkdownReader;
use crate::security::{ZipOfficeKind, validate_zip_container};

/// Reads native OOXML `.docx` documents via `docx-rs` after zip-bomb and structural validation.
pub struct DocxReader;

impl DocumentReader for DocxReader {
    fn format_id(&self) -> &'static str {
        "docx"
    }

    fn read(
        &self,
        input: &[u8],
        options: &ConversionOptions,
    ) -> Result<ReadOutput, ConversionError> {
        let kind = validate_zip_container(input)?;
        if kind != ZipOfficeKind::Docx {
            return Err(ConversionError::InvalidInput(
                "ZIP archive is not a valid DOCX container (missing [Content_Types].xml / word/document.xml)".to_string(),
            ));
        }

        // Preserve native OOXML OMML equations (`<m:oMath>`) via Pandoc when present,
        // because `docx-rs` skips math elements during XML parsing.
        let mut warnings = Vec::new();
        if docx_contains_omml_math(input) {
            if external_tool_status().pandoc {
                let md_bytes = convert_via_pandoc(
                    input,
                    "docx",
                    "markdown+tex_math_dollars+pipe_tables-simple_tables-multiline_tables-grid_tables+task_lists+strikeout",
                    "docx",
                    "md",
                )?;
                let mut out = MarkdownReader.read(&md_bytes, options)?;
                out.document.metadata.source_encoding = Some("DOCX".to_string());
                return Ok(out);
            }
            warnings.push(
                "DOCX contains OMML math equations; install 'pandoc' to preserve equations cleanly"
                    .to_string(),
            );
        }

        let docx = docx_rs::read_docx(input).map_err(|err| {
            ConversionError::InvalidInput(format!("failed parsing DOCX document: {err}"))
        })?;

        let metadata = DocumentMetadata {
            source_encoding: Some("DOCX".to_string()),
            ..Default::default()
        };

        let mut blocks: Vec<Block> = Vec::new();
        let mut pending_list_items: Vec<ListItem> = Vec::new();
        let mut pending_list_ordered = false;

        for child in &docx.document.children {
            match child {
                DocumentChild::Paragraph(para) => {
                    let style_id = para
                        .property
                        .style
                        .as_ref()
                        .map(|s| s.val.as_str())
                        .unwrap_or("");
                    let inlines = extract_paragraph_inlines(para);

                    if let Some(level) = heading_level_from_style(style_id) {
                        flush_pending_list(&mut pending_list_items, pending_list_ordered, &mut blocks);
                        if !inlines.is_empty() {
                            blocks.push(Block::Heading {
                                level,
                                content: inlines,
                            });
                        }
                        continue;
                    }

                    if para.property.numbering_property.is_some() {
                        if !inlines.is_empty() {
                            let is_ordered = style_id.to_ascii_lowercase().contains("number");
                            if !pending_list_items.is_empty() && pending_list_ordered != is_ordered {
                                flush_pending_list(
                                    &mut pending_list_items,
                                    pending_list_ordered,
                                    &mut blocks,
                                );
                            }
                            pending_list_ordered = is_ordered;
                            pending_list_items.push(ListItem {
                                checked: None,
                                blocks: vec![Block::Paragraph(inlines)],
                            });
                        }
                        continue;
                    }

                    flush_pending_list(&mut pending_list_items, pending_list_ordered, &mut blocks);
                    if style_id.eq_ignore_ascii_case("Code")
                        || style_id.eq_ignore_ascii_case("CodeBlock")
                    {
                        let code = crate::ir::inlines_to_plain_text(&inlines);
                        blocks.push(Block::CodeBlock {
                            language: None,
                            code,
                        });
                    } else if !inlines.is_empty() {
                        blocks.push(Block::Paragraph(inlines));
                    }
                }
                DocumentChild::Table(table) => {
                    flush_pending_list(&mut pending_list_items, pending_list_ordered, &mut blocks);
                    if let Some(ir_table) = extract_docx_table(table) {
                        blocks.push(ir_table);
                    }
                }
                _ => {}
            }
        }
        flush_pending_list(&mut pending_list_items, pending_list_ordered, &mut blocks);

        Ok(ReadOutput {
            document: Document { metadata, blocks },
            warnings,
            clean_pdf_prose: false,
        })
    }
}

fn docx_contains_omml_math(input: &[u8]) -> bool {
    let Ok(mut archive) = ZipArchive::new(Cursor::new(input)) else {
        return false;
    };
    let Ok(mut file) = archive.by_name("word/document.xml") else {
        return false;
    };
    let mut xml = String::new();
    if file.read_to_string(&mut xml).is_err() {
        return false;
    }
    xml.contains("<m:oMath")
}

fn flush_pending_list(items: &mut Vec<ListItem>, ordered: bool, out: &mut Vec<Block>) {
    if items.is_empty() {
        return;
    }
    out.push(Block::List {
        ordered,
        start: 1,
        items: std::mem::take(items),
    });
}

fn heading_level_from_style(style_id: &str) -> Option<u8> {
    let lower = style_id.trim().to_ascii_lowercase();
    if lower == "title" {
        return Some(1);
    }
    for prefix in ["heading", "heading ", "titulo", "título"] {
        if let Some(rest) = lower.strip_prefix(prefix)
            && let Ok(lvl) = rest.trim().parse::<u8>()
            && (1..=6).contains(&lvl)
        {
            return Some(lvl);
        }
    }
    None
}

fn extract_paragraph_inlines(para: &Paragraph) -> Vec<Inline> {
    let mut inlines = Vec::new();
    for child in &para.children {
        match child {
            ParagraphChild::Run(run) => append_run_inlines(run, &mut inlines),
            ParagraphChild::Hyperlink(link) => {
                let mut label = Vec::new();
                for lc in &link.children {
                    if let ParagraphChild::Run(run) = lc {
                        append_run_inlines(run, &mut label);
                    }
                }
                if !label.is_empty() {
                    inlines.extend(label);
                }
            }
            _ => {}
        }
    }
    inlines
}

fn append_run_inlines(run: &Run, out: &mut Vec<Inline>) {
    let is_bold = run
        .run_property
        .bold
        .as_ref()
        .is_some_and(|b| *b == docx_rs::Bold::new());
    let is_italic = run
        .run_property
        .italic
        .as_ref()
        .is_some_and(|i| *i == docx_rs::Italic::new());
    let is_strike = run.run_property.strike.is_some();
    let is_mono = run.run_property.fonts.as_ref().is_some_and(|f| {
        serde_json::to_value(f)
            .ok()
            .and_then(|v| v.get("ascii").and_then(|s| s.as_str()).map(str::to_ascii_lowercase))
            .is_some_and(|name| name.contains("mono") || name.contains("courier"))
    });

    for child in &run.children {
        match child {
            RunChild::Text(t) => {
                if t.text.is_empty() {
                    continue;
                }
                let mut node = if is_mono {
                    Inline::Code(t.text.clone())
                } else {
                    Inline::Text(t.text.clone())
                };
                if is_strike {
                    node = Inline::Strikethrough(vec![node]);
                }
                if is_italic {
                    node = Inline::Emphasis(vec![node]);
                }
                if is_bold {
                    node = Inline::Strong(vec![node]);
                }
                out.push(node);
            }
            RunChild::Break(_) | RunChild::CarriageReturn(_) => out.push(Inline::HardBreak),
            RunChild::Tab(_) => out.push(Inline::Text("\t".to_string())),
            _ => {}
        }
    }
}

fn extract_docx_table(table: &docx_rs::Table) -> Option<Block> {
    let mut parsed_rows: Vec<Vec<Vec<Inline>>> = Vec::new();

    for TableChild::TableRow(row) in &table.rows {
        let mut cells = Vec::new();
        for TableRowChild::TableCell(cell) in &row.cells {
            let mut cell_inlines = Vec::new();
            for content in &cell.children {
                if let TableCellContent::Paragraph(p) = content {
                    if !cell_inlines.is_empty() {
                        cell_inlines.push(Inline::SoftBreak);
                    }
                    cell_inlines.extend(extract_paragraph_inlines(p));
                }
            }
            cells.push(cell_inlines);
        }
        if !cells.is_empty() {
            parsed_rows.push(cells);
        }
    }

    if parsed_rows.is_empty() {
        return None;
    }

    let col_count = parsed_rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut iter = parsed_rows.into_iter();
    let headers = iter.next().unwrap_or_default();
    let rows: Vec<Vec<Vec<Inline>>> = iter.collect();
    Some(Block::Table {
        headers,
        alignments: vec![ColumnAlignment::Left; col_count],
        rows,
    })
}

