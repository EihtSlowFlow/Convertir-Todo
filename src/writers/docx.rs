use std::io::{Cursor, Read, Write as _};

use docx_rs::{
    AlignmentType, BorderType, BreakType, Docx, LineSpacing, LineSpacingType, PageMargin,
    Paragraph, Run, RunFonts, ShdType, Shading, Style, StyleType, Table, TableBorder,
    TableBorderPosition, TableBorders, TableCell, TableCellBorder, TableCellBorderPosition,
    TableCellBorders, TableCellMargins, TableLayoutType, TableRow, VAlignType, WidthType,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::bridges::{convert_via_pandoc, external_tool_status};
use crate::ir::math::{is_plain_typographic_math, latex_to_unicode, unwrap_bold_plain_math};
use crate::ir::{Block, ColumnAlignment, Document, Inline, ListItem, inlines_to_plain_text};
use crate::pipeline::{ConversionError, ConversionOptions, DocumentWriter};
use crate::writers::MarkdownWriter;

/// A4 page dimensions in twips (210 mm × 297 mm).
const PAGE_WIDTH_TWIPS: u32 = 11_906;
const PAGE_HEIGHT_TWIPS: u32 = 16_838;
/// Comfortable 20 mm page margin in twips.
const PAGE_MARGIN_TWIPS: i32 = 1_134;
/// Printable width inside A4 margins (`11906 - 2 * 1134 = 9638` twips ≈ 170 mm).
const TABLE_WIDTH_TWIPS: usize = 9_638;

const BORDER_COLOR: &str = "B8C4D4";
const HEADER_BORDER_BOTTOM_COLOR: &str = "94A3B8";
const HEADER_FILL_COLOR: &str = "EEF2F6";
const ZEBRA_FILL_COLOR: &str = "F8FAFC";
const HEADING_COLOR: &str = "111827";
const BODY_FONT: &str = "Arial";
const CODE_FONT: &str = "DejaVu Sans Mono";

/// Serializes Canonical IR into a native OOXML `.docx` document with semantic styles
/// (`Heading1`..`Heading6`, `Normal`), formatted runs, lists, code blocks, and native tables.
pub struct DocxWriter;

impl DocumentWriter for DocxWriter {
    fn format_id(&self) -> &'static str {
        "docx"
    }

    fn mime_type(&self) -> &'static str {
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    }

    fn file_extension(&self) -> &'static str {
        "docx"
    }

    fn write_with_warnings(
        &self,
        doc: &Document,
        options: &ConversionOptions,
    ) -> Result<(Vec<u8>, Vec<String>), ConversionError> {
        // Render simple typographic quantities/units (`0{,}015`, `20^\circ\text{C}`,
        // `\Omega \cdot \text{mm}^2 / \text{m}`, `220\text{ V}`) as crisp upright Arial Unicode
        // text so Google Docs never turns decimals into `0, 015` or units into math italics.
        // True algebraic formulas and subscripted variables stay native OMML via Pandoc.
        let prepared = flatten_plain_typographic_math_for_docx(doc);
        let mut warnings = Vec::new();
        if prepared.contains_math() {
            if external_tool_status().pandoc {
                let md_bytes = MarkdownWriter.write(&prepared, options)?;
                let docx_bytes = convert_via_pandoc(
                    &md_bytes,
                    "markdown+tex_math_dollars+pipe_tables+task_lists+strikeout+fenced_code_blocks",
                    "docx",
                    "md",
                    "docx",
                )?;
                let styled_docx =
                    style_pandoc_docx(&docx_bytes, &prepared).unwrap_or(docx_bytes);
                return Ok((styled_docx, warnings));
            }
            warnings.push(
                "pandoc not available; math equations rendered as formatted Unicode text instead of native OMML"
                    .to_string(),
            );
        }

        let bytes = self.write(&prepared, options)?;
        Ok((bytes, warnings))
    }

    fn write(
        &self,
        doc: &Document,
        _options: &ConversionOptions,
    ) -> Result<Vec<u8>, ConversionError> {
        let mut docx = Docx::new()
            .page_size(PAGE_WIDTH_TWIPS, PAGE_HEIGHT_TWIPS)
            .page_margin(PageMargin {
                top: PAGE_MARGIN_TWIPS,
                left: PAGE_MARGIN_TWIPS,
                bottom: PAGE_MARGIN_TWIPS,
                right: PAGE_MARGIN_TWIPS,
                header: 720,
                footer: 720,
                gutter: 0,
            })
            .default_fonts(body_fonts())
            .default_size(22)
            .default_line_spacing(body_spacing(0));

        // Register explicit Heading1..Heading6 semantic styles so Word / Google Docs / LibreOffice
        // show a clean document outline with balanced spacing and keep-with-next pagination.
        let heading_specs: [(usize, u32, u32); 6] = [
            (36, 300, 120),
            (30, 260, 100),
            (26, 220, 80),
            (23, 180, 80),
            (21, 160, 60),
            (20, 140, 60),
        ];
        for (idx, &(half_pt, before, after)) in heading_specs.iter().enumerate() {
            let level = idx + 1;
            let style = Style::new(format!("Heading{level}"), StyleType::Paragraph)
                .name(format!("heading {level}"))
                .fonts(body_fonts())
                .size(half_pt)
                .color(HEADING_COLOR)
                .bold()
                .outline_lvl(idx)
                .line_spacing(
                    LineSpacing::new()
                        .before(before)
                        .after(after)
                        .line(264)
                        .line_rule(LineSpacingType::Auto),
                );
            docx = docx.add_style(style);
        }
        docx = docx.add_style(
            Style::new("CodeBlock", StyleType::Paragraph)
                .name("Code Block")
                .fonts(code_fonts())
                .size(18)
                .line_spacing(
                    LineSpacing::new()
                        .before(0)
                        .after(40)
                        .line(240)
                        .line_rule(LineSpacingType::Auto),
                ),
        );

        let mut prev_was_table = false;
        for block in &doc.blocks {
            let is_table = matches!(block, Block::Table { .. });
            docx = append_block(docx, block, prev_was_table);
            prev_was_table = is_table;
        }

        let mut buf = Cursor::new(Vec::new());
        docx.build()
            .pack(&mut buf)
            .map_err(|err| ConversionError::Engine(format!("failed packing DOCX archive: {err}")))?;
        Ok(buf.into_inner())
    }
}

fn body_fonts() -> RunFonts {
    RunFonts::new()
        .ascii(BODY_FONT)
        .hi_ansi(BODY_FONT)
        .cs(BODY_FONT)
}

fn code_fonts() -> RunFonts {
    RunFonts::new()
        .ascii(CODE_FONT)
        .hi_ansi(CODE_FONT)
        .cs(CODE_FONT)
}

fn body_spacing(before: u32) -> LineSpacing {
    LineSpacing::new()
        .before(before)
        .after(120)
        .line(276)
        .line_rule(LineSpacingType::Auto)
}

fn cell_spacing() -> LineSpacing {
    LineSpacing::new()
        .before(0)
        .after(40)
        .line(252)
        .line_rule(LineSpacingType::Auto)
}

fn append_block(mut docx: Docx, block: &Block, prev_was_table: bool) -> Docx {
    match block {
        Block::Heading { level, content } => {
            let lvl = (*level).clamp(1, 6);
            let (before, after) = match lvl {
                1 => (300, 120),
                2 => (260, 100),
                3 => (220, 80),
                _ => (180, 60),
            };
            let mut para = Paragraph::new()
                .style(&format!("Heading{lvl}"))
                .keep_next(true)
                .line_spacing(
                    LineSpacing::new()
                        .before(before)
                        .after(after)
                        .line(264)
                        .line_rule(LineSpacingType::Auto),
                );
            let mut runs = Vec::new();
            build_runs_from_inlines(content, RunStyleState::default(), &mut runs);
            for run in runs {
                para = para.add_run(run);
            }
            docx = docx.add_paragraph(para);
        }
        Block::Paragraph(inlines) => {
            let before = if prev_was_table { 160 } else { 0 };
            let para = build_paragraph_from_inlines(inlines, body_spacing(before), None);
            docx = docx.add_paragraph(para);
        }
        Block::List {
            ordered,
            start,
            items,
        } => {
            docx = append_list_items(docx, *ordered, *start, items, 0, prev_was_table);
        }
        Block::Table {
            headers,
            alignments,
            rows,
        } => {
            if let Some(table) = build_styled_table(headers, alignments, rows) {
                docx = docx.add_table(table);
            }
        }
        Block::CodeBlock { code, .. } => {
            for (idx, line) in code.trim_end_matches('\n').split('\n').enumerate() {
                let run = Run::new().add_text(line).fonts(code_fonts()).size(18);
                let mut para = Paragraph::new()
                    .style("CodeBlock")
                    .indent(Some(360), None, None, None)
                    .add_run(run);
                if idx == 0 && prev_was_table {
                    para = para.line_spacing(
                        LineSpacing::new()
                            .before(140)
                            .after(40)
                            .line(240)
                            .line_rule(LineSpacingType::Auto),
                    );
                }
                docx = docx.add_paragraph(para);
            }
        }
        Block::MathDisplay(tex) => {
            let unicode_math = latex_to_unicode(tex);
            for line in unicode_math.lines() {
                let run = Run::new()
                    .add_text(line)
                    .italic()
                    .fonts(RunFonts::new().ascii("Cambria Math").hi_ansi("Cambria Math"));
                let para = Paragraph::new()
                    .align(AlignmentType::Center)
                    .line_spacing(body_spacing(if prev_was_table { 140 } else { 80 }))
                    .add_run(run);
                docx = docx.add_paragraph(para);
            }
        }
        Block::BlockQuote(inner) => {
            for (idx, b) in inner.iter().enumerate() {
                match b {
                    Block::Paragraph(inlines) => {
                        let before = if idx == 0 && prev_was_table { 140 } else { 0 };
                        let mut para = Paragraph::new()
                            .indent(Some(540), None, None, None)
                            .line_spacing(body_spacing(before));
                        let mut runs = Vec::new();
                        build_runs_from_inlines(
                            inlines,
                            RunStyleState {
                                italic: true,
                                ..Default::default()
                            },
                            &mut runs,
                        );
                        for run in runs {
                            para = para.add_run(run);
                        }
                        docx = docx.add_paragraph(para);
                    }
                    other => docx = append_block(docx, other, idx == 0 && prev_was_table),
                }
            }
        }
        Block::HorizontalRule => {
            docx = docx.add_paragraph(
                Paragraph::new()
                    .line_spacing(body_spacing(if prev_was_table { 140 } else { 80 }))
                    .add_run(Run::new().add_text("──────────")),
            );
        }
        Block::Image { alt, url, .. } => {
            let label = if alt.trim().is_empty() { url } else { alt };
            docx = docx.add_paragraph(
                Paragraph::new()
                    .line_spacing(body_spacing(if prev_was_table { 140 } else { 0 }))
                    .add_run(Run::new().add_text(format!("[Imagen: {label}]")).italic()),
            );
        }
        Block::PageBreak => {
            docx = docx.add_paragraph(
                Paragraph::new().add_run(Run::new().add_break(BreakType::Page)),
            );
        }
    }
    docx
}

/// Builds a print-ready DOCX table with proportional content-weighted column widths,
/// explicit grid & cell borders (visible in Google Docs, Word, and LibreOffice),
/// comfortable cell padding, header shading, subtle zebra striping, and `cantSplit` rows.
fn build_styled_table(
    headers: &[Vec<Inline>],
    alignments: &[ColumnAlignment],
    rows: &[Vec<Vec<Inline>>],
) -> Option<Table> {
    let num_cols = std::iter::once(headers.len())
        .chain(rows.iter().map(Vec::len))
        .max()
        .unwrap_or(0);
    if num_cols == 0 {
        return None;
    }

    let col_widths = compute_column_widths_twips(headers, rows, num_cols);
    let mut tbl_rows = Vec::new();

    if !headers.is_empty() {
        let header_borders = cell_grid_borders(true);
        let header_shading = Shading::new()
            .shd_type(ShdType::Clear)
            .color("auto")
            .fill(HEADER_FILL_COLOR);

        let cells: Vec<TableCell> = (0..num_cols)
            .map(|col_idx| {
                let cell_inlines = headers.get(col_idx).map(Vec::as_slice).unwrap_or(&[]);
                let align = alignments
                    .get(col_idx)
                    .copied()
                    .map(map_table_alignment);
                let mut para = Paragraph::new().line_spacing(cell_spacing());
                if let Some(a) = align {
                    para = para.align(a);
                }
                let mut runs = Vec::new();
                build_runs_from_inlines(
                    cell_inlines,
                    RunStyleState {
                        bold: true,
                        size_half_pt: Some(20),
                        ..Default::default()
                    },
                    &mut runs,
                );
                for run in runs {
                    para = para.add_run(run);
                }
                TableCell::new()
                    .width(col_widths[col_idx], WidthType::Dxa)
                    .vertical_align(VAlignType::Top)
                    .shading(header_shading.clone())
                    .set_borders(header_borders.clone())
                    .add_paragraph(para)
            })
            .collect();
        tbl_rows.push(TableRow::new(cells).cant_split());
    }

    let body_borders = cell_grid_borders(false);
    let zebra_shading = Shading::new()
        .shd_type(ShdType::Clear)
        .color("auto")
        .fill(ZEBRA_FILL_COLOR);

    for (row_idx, row) in rows.iter().enumerate() {
        let cells: Vec<TableCell> = (0..num_cols)
            .map(|col_idx| {
                let cell_inlines = row.get(col_idx).map(Vec::as_slice).unwrap_or(&[]);
                let align = alignments
                    .get(col_idx)
                    .copied()
                    .map(map_table_alignment);
                let mut para = Paragraph::new().line_spacing(cell_spacing());
                if let Some(a) = align {
                    para = para.align(a);
                }
                let mut runs = Vec::new();
                build_runs_from_inlines(
                    cell_inlines,
                    RunStyleState {
                        size_half_pt: Some(20),
                        ..Default::default()
                    },
                    &mut runs,
                );
                for run in runs {
                    para = para.add_run(run);
                }
                let mut cell = TableCell::new()
                    .width(col_widths[col_idx], WidthType::Dxa)
                    .vertical_align(VAlignType::Top)
                    .set_borders(body_borders.clone())
                    .add_paragraph(para);
                if row_idx % 2 == 1 {
                    cell = cell.shading(zebra_shading.clone());
                }
                cell
            })
            .collect();
        tbl_rows.push(TableRow::new(cells).cant_split());
    }

    if tbl_rows.is_empty() {
        return None;
    }

    let table = Table::new(tbl_rows)
        .layout(TableLayoutType::Fixed)
        .width(TABLE_WIDTH_TWIPS, WidthType::Dxa)
        .set_grid(col_widths)
        .set_borders(table_grid_borders())
        .margins(TableCellMargins::new().margin(100, 140, 100, 140));
    Some(table)
}

/// Allocates `TABLE_WIDTH_TWIPS` across columns proportionally to content length while
/// guaranteeing a safe word-fitting minimum per column so short columns stay compact
/// and long prose columns get generous horizontal space.
fn compute_column_widths_twips(
    headers: &[Vec<Inline>],
    rows: &[Vec<Vec<Inline>>],
    num_cols: usize,
) -> Vec<usize> {
    if num_cols == 0 {
        return Vec::new();
    }
    if num_cols == 1 {
        return vec![TABLE_WIDTH_TWIPS];
    }

    let equal_cap = TABLE_WIDTH_TWIPS / num_cols;
    let mut min_widths = Vec::with_capacity(num_cols);
    let mut weights = Vec::with_capacity(num_cols);

    for col in 0..num_cols {
        let header_text = headers
            .get(col)
            .map(|c| inlines_to_plain_text(c))
            .unwrap_or_default();
        let header_chars = header_text.trim().chars().count();
        let mut longest_word = longest_word_chars(&header_text);

        let mut max_body_chars: usize = 0;
        let mut sum_body_chars: usize = 0;
        let mut body_count: usize = 0;

        for row in rows {
            if let Some(cell) = row.get(col) {
                let text = inlines_to_plain_text(cell);
                let len = text.trim().chars().count();
                max_body_chars = max_body_chars.max(len);
                sum_body_chars = sum_body_chars.saturating_add(len);
                body_count += 1;
                longest_word = longest_word.max(longest_word_chars(&text));
            }
        }

        let avg_body = if body_count > 0 {
            sum_body_chars as f64 / body_count as f64
        } else {
            0.0
        };
        let body_score = (max_body_chars as f64) * 0.72 + avg_body * 0.28;
        let effective = (header_chars as f64 * 0.90).max(body_score).max(4.0);
        weights.push(effective.powf(0.85));

        // Reserve enough minimum width for normal words not to split mid-word,
        // capped at equal share so the sum of minimums never exceeds TABLE_WIDTH_TWIPS.
        let word_floor = longest_word.clamp(4, 14) * 95 + 260;
        min_widths.push(word_floor.min(equal_cap));
    }

    let min_sum: usize = min_widths.iter().sum();
    let remaining = TABLE_WIDTH_TWIPS.saturating_sub(min_sum);
    let total_weight: f64 = weights.iter().sum::<f64>().max(1.0);

    let mut widths: Vec<usize> = min_widths
        .iter()
        .zip(weights.iter())
        .map(|(&base, &w)| base + ((remaining as f64) * (w / total_weight)).round() as usize)
        .collect();

    // Reconcile rounding drift so column widths sum to TABLE_WIDTH_TWIPS exactly.
    let current_sum: usize = widths.iter().sum();
    if let Some((widest_idx, _)) = widths.iter().enumerate().max_by_key(|&(_, w)| w) {
        if current_sum < TABLE_WIDTH_TWIPS {
            widths[widest_idx] += TABLE_WIDTH_TWIPS - current_sum;
        } else if current_sum > TABLE_WIDTH_TWIPS {
            let excess = current_sum - TABLE_WIDTH_TWIPS;
            widths[widest_idx] = widths[widest_idx].saturating_sub(excess);
        }
    }

    widths
}

fn longest_word_chars(text: &str) -> usize {
    text.split_whitespace()
        .map(|w| w.chars().count())
        .max()
        .unwrap_or(0)
}

fn map_table_alignment(align: ColumnAlignment) -> AlignmentType {
    match align {
        ColumnAlignment::Left => AlignmentType::Left,
        ColumnAlignment::Center => AlignmentType::Center,
        ColumnAlignment::Right => AlignmentType::Right,
    }
}

fn table_grid_borders() -> TableBorders {
    let make = |pos| {
        TableBorder::new(pos)
            .border_type(BorderType::Single)
            .size(6)
            .color(BORDER_COLOR)
    };
    TableBorders::with_empty()
        .set(make(TableBorderPosition::Top))
        .set(make(TableBorderPosition::Left))
        .set(make(TableBorderPosition::Bottom))
        .set(make(TableBorderPosition::Right))
        .set(make(TableBorderPosition::InsideH))
        .set(make(TableBorderPosition::InsideV))
}

fn cell_grid_borders(is_header: bool) -> TableCellBorders {
    let make = |pos, size, color| {
        TableCellBorder::new(pos)
            .border_type(BorderType::Single)
            .size(size)
            .color(color)
    };
    let (bottom_size, bottom_color) = if is_header {
        (8, HEADER_BORDER_BOTTOM_COLOR)
    } else {
        (6, BORDER_COLOR)
    };
    TableCellBorders::with_empty()
        .set(make(TableCellBorderPosition::Top, 6, BORDER_COLOR))
        .set(make(TableCellBorderPosition::Left, 6, BORDER_COLOR))
        .set(make(
            TableCellBorderPosition::Bottom,
            bottom_size,
            bottom_color,
        ))
        .set(make(TableCellBorderPosition::Right, 6, BORDER_COLOR))
}

fn append_list_items(
    mut docx: Docx,
    ordered: bool,
    start: u64,
    items: &[ListItem],
    depth: usize,
    prev_was_table: bool,
) -> Docx {
    let indent_twips = ((depth + 1) as i32) * 360;
    for (idx, item) in items.iter().enumerate() {
        let marker = if ordered {
            format!("{}. ", start.saturating_add(idx as u64))
        } else {
            "• ".to_string()
        };
        let checkbox = match item.checked {
            Some(true) => "☑ ",
            Some(false) => "☐ ",
            None => "",
        };

        for (b_idx, block) in item.blocks.iter().enumerate() {
            match block {
                Block::Paragraph(inlines) => {
                    let before = if idx == 0 && b_idx == 0 && prev_was_table {
                        140
                    } else {
                        0
                    };
                    let mut para = Paragraph::new()
                        .indent(Some(indent_twips), None, None, None)
                        .line_spacing(
                            LineSpacing::new()
                                .before(before)
                                .after(60)
                                .line(276)
                                .line_rule(LineSpacingType::Auto),
                        );
                    if b_idx == 0 {
                        para = para.add_run(
                            Run::new()
                                .add_text(format!("{marker}{checkbox}"))
                                .fonts(body_fonts()),
                        );
                    }
                    let mut runs = Vec::new();
                    build_runs_from_inlines(inlines, RunStyleState::default(), &mut runs);
                    for run in runs {
                        para = para.add_run(run);
                    }
                    docx = docx.add_paragraph(para);
                }
                Block::List {
                    ordered: sub_ord,
                    start: sub_start,
                    items: sub_items,
                } => {
                    docx =
                        append_list_items(docx, *sub_ord, *sub_start, sub_items, depth + 1, false);
                }
                other => docx = append_block(docx, other, false),
            }
        }
    }
    docx
}

fn build_paragraph_from_inlines(
    inlines: &[Inline],
    spacing: LineSpacing,
    align: Option<AlignmentType>,
) -> Paragraph {
    let mut para = Paragraph::new().line_spacing(spacing);
    if let Some(a) = align {
        para = para.align(a);
    }
    let mut runs = Vec::new();
    build_runs_from_inlines(inlines, RunStyleState::default(), &mut runs);
    for run in runs {
        para = para.add_run(run);
    }
    para
}

#[derive(Debug, Clone, Copy, Default)]
struct RunStyleState {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    size_half_pt: Option<usize>,
}

fn build_runs_from_inlines(inlines: &[Inline], style: RunStyleState, out: &mut Vec<Run>) {
    for inline in inlines {
        match inline {
            Inline::Text(text) => {
                out.push(styled_run(text, style));
            }
            Inline::Strong(children) => {
                build_runs_from_inlines(
                    children,
                    RunStyleState {
                        bold: true,
                        ..style
                    },
                    out,
                );
            }
            Inline::Emphasis(children) => {
                build_runs_from_inlines(
                    children,
                    RunStyleState {
                        italic: true,
                        ..style
                    },
                    out,
                );
            }
            Inline::Strikethrough(children) => {
                build_runs_from_inlines(
                    children,
                    RunStyleState {
                        strike: true,
                        ..style
                    },
                    out,
                );
            }
            Inline::Code(code) => {
                out.push(styled_run(
                    code,
                    RunStyleState {
                        code: true,
                        ..style
                    },
                ));
            }
            Inline::Math(tex) => {
                let unicode_math = latex_to_unicode(tex);
                out.push(
                    styled_run(
                        &unicode_math,
                        RunStyleState {
                            italic: true,
                            ..style
                        },
                    )
                    .fonts(RunFonts::new().ascii("Cambria Math").hi_ansi("Cambria Math")),
                );
            }
            Inline::Link { label, url, .. } => {
                build_runs_from_inlines(label, style, out);
                let label_plain = crate::ir::inlines_to_plain_text(label);
                if !url.is_empty() && label_plain.trim() != url.trim() {
                    out.push(styled_run(&format!(" ({url})"), style));
                }
            }
            Inline::Image { alt, .. } => {
                if !alt.is_empty() {
                    out.push(styled_run(&format!("[Imagen: {alt}]"), style));
                }
            }
            Inline::SoftBreak => out.push(styled_run(" ", style)),
            Inline::HardBreak => out.push(Run::new().add_break(BreakType::TextWrapping)),
            Inline::FootnoteRef(label) => {
                out.push(styled_run(&format!("[{label}]"), style));
            }
        }
    }
}

fn styled_run(text: &str, style: RunStyleState) -> Run {
    let mut run = Run::new().add_text(text);
    if style.bold {
        run = run.bold();
    }
    if style.italic {
        run = run.italic();
    }
    if style.strike {
        run = run.strike();
    }
    if let Some(sz) = style.size_half_pt {
        run = run.size(sz);
    }
    if style.code {
        run = run.fonts(code_fonts());
    } else {
        run = run.fonts(body_fonts());
    }
    run
}

fn flatten_plain_typographic_math_for_docx(doc: &Document) -> Document {
    Document {
        metadata: doc.metadata.clone(),
        blocks: doc.blocks.iter().map(flatten_block_math).collect(),
    }
}

fn flatten_block_math(block: &Block) -> Block {
    match block {
        Block::Heading { level, content } => Block::Heading {
            level: *level,
            content: flatten_inlines_math(content),
        },
        Block::Paragraph(inlines) => Block::Paragraph(flatten_inlines_math(inlines)),
        Block::List {
            ordered,
            start,
            items,
        } => Block::List {
            ordered: *ordered,
            start: *start,
            items: items
                .iter()
                .map(|item| ListItem {
                    checked: item.checked,
                    blocks: item.blocks.iter().map(flatten_block_math).collect(),
                })
                .collect(),
        },
        Block::Table {
            headers,
            alignments,
            rows,
        } => Block::Table {
            headers: headers.iter().map(|c| flatten_inlines_math(c)).collect(),
            alignments: alignments.clone(),
            rows: rows
                .iter()
                .map(|r| r.iter().map(|c| flatten_inlines_math(c)).collect())
                .collect(),
        },
        Block::BlockQuote(inner) => {
            Block::BlockQuote(inner.iter().map(flatten_block_math).collect())
        }
        other => other.clone(),
    }
}

fn flatten_inlines_math(inlines: &[Inline]) -> Vec<Inline> {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Math(tex) => {
                if let Some(bold_text) = unwrap_bold_plain_math(tex) {
                    Inline::Strong(vec![Inline::Text(bold_text)])
                } else if is_plain_typographic_math(tex) {
                    Inline::Text(latex_to_unicode(tex))
                } else {
                    Inline::Math(tex.clone())
                }
            }
            Inline::Strong(c) => Inline::Strong(flatten_inlines_math(c)),
            Inline::Emphasis(c) => Inline::Emphasis(flatten_inlines_math(c)),
            Inline::Strikethrough(c) => Inline::Strikethrough(flatten_inlines_math(c)),
            Inline::Link { label, url, title } => Inline::Link {
                label: flatten_inlines_math(label),
                url: url.clone(),
                title: title.clone(),
            },
            other => other.clone(),
        })
        .collect()
}

struct PandocTableSpec {
    has_headers: bool,
    col_widths: Vec<usize>,
}

fn collect_table_specs(blocks: &[Block], out: &mut Vec<PandocTableSpec>) {
    for block in blocks {
        match block {
            Block::Table { headers, rows, .. } => {
                let num_cols = std::iter::once(headers.len())
                    .chain(rows.iter().map(Vec::len))
                    .max()
                    .unwrap_or(0);
                if num_cols > 0 {
                    out.push(PandocTableSpec {
                        has_headers: !headers.is_empty(),
                        col_widths: compute_column_widths_twips(headers, rows, num_cols),
                    });
                }
            }
            Block::List { items, .. } => {
                for item in items {
                    collect_table_specs(&item.blocks, out);
                }
            }
            Block::BlockQuote(inner) => collect_table_specs(inner, out),
            _ => {}
        }
    }
}

/// Restyles Pandoc-generated DOCX tables and document defaults so documents containing OMML
/// equations share the exact same print-ready aesthetic as native `docx-rs` output:
/// proportional column widths (`9638` twips), `0.75 pt` `#B8C4D4` grid/cell borders, `1 pt`
/// `#94A3B8` header divider, `#EEF2F6` bold shaded header row, `#F8FAFC` zebra striping,
/// top vertical alignment, compact cell spacing, and `Arial` body font.
fn style_pandoc_docx(docx_bytes: &[u8], doc: &Document) -> Option<Vec<u8>> {
    let mut table_specs = Vec::new();
    collect_table_specs(&doc.blocks, &mut table_specs);

    let mut archive = ZipArchive::new(Cursor::new(docx_bytes)).ok()?;
    let mut out_cursor = Cursor::new(Vec::with_capacity(docx_bytes.len() + 4096));
    {
        let mut writer = ZipWriter::new(&mut out_cursor);
        for idx in 0..archive.len() {
            let mut entry = archive.by_index(idx).ok()?;
            let name = entry.name().to_string();
            let mut data = Vec::new();
            entry.read_to_end(&mut data).ok()?;

            if name == "word/document.xml"
                && let Ok(xml) = String::from_utf8(data.clone())
            {
                let patched = style_pandoc_document_xml(&xml, &table_specs);
                data = patched.into_bytes();
            } else if name == "word/styles.xml"
                && let Ok(xml) = String::from_utf8(data.clone())
            {
                let patched = style_pandoc_styles_xml(&xml);
                data = patched.into_bytes();
            }

            let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            writer.start_file(&name, options).ok()?;
            writer.write_all(&data).ok()?;
        }
        writer.finish().ok()?;
    }
    Some(out_cursor.into_inner())
}

fn style_pandoc_styles_xml(xml: &str) -> String {
    // Switch Pandoc's default theme fonts to clean Arial, tighten Compact spacing inside
    // tables, and prevent Pandoc's built-in `Table` firstRow rule from bottom-aligning headers.
    let mut out = xml
        .replace(
            r#"w:asciiTheme="minorHAnsi""#,
            r#"w:ascii="Arial" w:hAnsi="Arial""#,
        )
        .replace(
            r#"w:asciiTheme="majorHAnsi""#,
            r#"w:ascii="Arial" w:hAnsi="Arial""#,
        )
        .replace(r#" w:hAnsiTheme="minorHAnsi""#, "")
        .replace(r#" w:hAnsiTheme="majorHAnsi""#, "")
        .replace(r#"<w:vAlign w:val="bottom" />"#, r#"<w:vAlign w:val="top" />"#)
        .replace(r#"<w:vAlign w:val="bottom"/>"#, r#"<w:vAlign w:val="top"/>"#);

    out = out.replace(
        r#"<w:spacing w:after="36" w:before="36" />"#,
        r#"<w:spacing w:before="0" w:after="40" w:line="252" w:lineRule="auto" />"#,
    );
    out
}

fn style_pandoc_document_xml(xml: &str, specs: &[PandocTableSpec]) -> String {
    let mut patched = replace_xml_elements(xml, "w:tbl", |tbl_idx, tbl_xml| {
        style_single_pandoc_table(tbl_xml, specs.get(tbl_idx))
    });

    // Align A4 printable geometry (`9638` twips) with native `docx-rs` output so fixed-width
    // tables align cleanly with surrounding paragraphs in Google Docs, Word, and LibreOffice.
    if patched.contains("<w:sectPr") && !patched.contains("<w:pgMar") {
        let a4_geom = format!(
            r#"<w:pgSz w:w="{PAGE_WIDTH_TWIPS}" w:h="{PAGE_HEIGHT_TWIPS}"/><w:pgMar w:top="{PAGE_MARGIN_TWIPS}" w:right="{PAGE_MARGIN_TWIPS}" w:bottom="{PAGE_MARGIN_TWIPS}" w:left="{PAGE_MARGIN_TWIPS}" w:header="720" w:footer="720" w:gutter="0"/>"#
        );
        patched = patched.replace("</w:sectPr>", &format!("{a4_geom}</w:sectPr>"));
    }
    patched
}

fn style_single_pandoc_table(tbl_xml: &str, spec: Option<&PandocTableSpec>) -> String {
    // Count columns from existing `<w:gridCol` if no IR spec is available.
    let col_widths: Vec<usize> = match spec {
        Some(s) if !s.col_widths.is_empty() => s.col_widths.clone(),
        _ => {
            let cols = tbl_xml.matches("<w:gridCol").count().max(1);
            vec![TABLE_WIDTH_TWIPS / cols; cols]
        }
    };
    let has_headers = spec.map(|s| s.has_headers).unwrap_or_else(|| tbl_xml.contains("<w:tblHeader"));

    let new_tbl_pr = format!(
        r#"<w:tblPr><w:tblW w:w="{TABLE_WIDTH_TWIPS}" w:type="dxa"/><w:tblLayout w:type="fixed"/><w:tblBorders><w:top w:val="single" w:sz="6" w:space="0" w:color="{BORDER_COLOR}"/><w:left w:val="single" w:sz="6" w:space="0" w:color="{BORDER_COLOR}"/><w:bottom w:val="single" w:sz="6" w:space="0" w:color="{BORDER_COLOR}"/><w:right w:val="single" w:sz="6" w:space="0" w:color="{BORDER_COLOR}"/><w:insideH w:val="single" w:sz="6" w:space="0" w:color="{BORDER_COLOR}"/><w:insideV w:val="single" w:sz="6" w:space="0" w:color="{BORDER_COLOR}"/></w:tblBorders><w:tblCellMar><w:top w:w="100" w:type="dxa"/><w:left w:w="140" w:type="dxa"/><w:bottom w:w="100" w:type="dxa"/><w:right w:w="140" w:type="dxa"/></w:tblCellMar></w:tblPr>"#
    );

    let mut new_grid = String::from("<w:tblGrid>");
    for &w in &col_widths {
        new_grid.push_str(&format!(r#"<w:gridCol w:w="{w}" w:type="dxa"/>"#));
    }
    new_grid.push_str("</w:tblGrid>");

    let with_pr = replace_xml_elements(tbl_xml, "w:tblPr", |_, _| new_tbl_pr.clone());
    let with_grid = replace_xml_elements(&with_pr, "w:tblGrid", |_, _| new_grid.clone());

    replace_xml_elements(&with_grid, "w:tr", |row_idx, tr_xml| {
        let is_header = has_headers && row_idx == 0;
        let body_idx = if has_headers {
            row_idx.saturating_sub(1)
        } else {
            row_idx
        };
        let is_zebra = !is_header && body_idx % 2 == 1;

        let tr_with_split = ensure_tr_cant_split(tr_xml);
        replace_xml_elements(&tr_with_split, "w:tc", |col_idx, tc_xml| {
            let col_w = col_widths
                .get(col_idx)
                .copied()
                .unwrap_or(TABLE_WIDTH_TWIPS / col_widths.len().max(1));
            style_pandoc_table_cell(tc_xml, col_w, is_header, is_zebra)
        })
    })
}

fn ensure_tr_cant_split(tr_xml: &str) -> String {
    if tr_xml.contains("<w:cantSplit") {
        return tr_xml.to_string();
    }
    if tr_xml.contains("<w:trPr>") {
        return tr_xml.replacen("<w:trPr>", "<w:trPr><w:cantSplit/>", 1);
    }
    if tr_xml.contains("<w:trPr />") {
        return tr_xml.replacen("<w:trPr />", "<w:trPr><w:cantSplit/></w:trPr>", 1);
    }
    if tr_xml.contains("<w:trPr/>") {
        return tr_xml.replacen("<w:trPr/>", "<w:trPr><w:cantSplit/></w:trPr>", 1);
    }
    if let Some(gt) = tr_xml.find('>') {
        let mut out = String::with_capacity(tr_xml.len() + 32);
        out.push_str(&tr_xml[..=gt]);
        out.push_str("<w:trPr><w:cantSplit/></w:trPr>");
        out.push_str(&tr_xml[gt + 1..]);
        return out;
    }
    tr_xml.to_string()
}

fn style_pandoc_table_cell(tc_xml: &str, col_w: usize, is_header: bool, is_zebra: bool) -> String {
    let (bottom_sz, bottom_color) = if is_header {
        (8, HEADER_BORDER_BOTTOM_COLOR)
    } else {
        (6, BORDER_COLOR)
    };
    let shading = if is_header {
        format!(r#"<w:shd w:val="clear" w:color="auto" w:fill="{HEADER_FILL_COLOR}"/>"#)
    } else if is_zebra {
        format!(r#"<w:shd w:val="clear" w:color="auto" w:fill="{ZEBRA_FILL_COLOR}"/>"#)
    } else {
        String::new()
    };

    let tc_pr = format!(
        r#"<w:tcPr><w:tcW w:w="{col_w}" w:type="dxa"/><w:tcBorders><w:top w:val="single" w:sz="6" w:space="0" w:color="{BORDER_COLOR}"/><w:left w:val="single" w:sz="6" w:space="0" w:color="{BORDER_COLOR}"/><w:bottom w:val="single" w:sz="{bottom_sz}" w:space="0" w:color="{bottom_color}"/><w:right w:val="single" w:sz="6" w:space="0" w:color="{BORDER_COLOR}"/></w:tcBorders>{shading}<w:vAlign w:val="top"/></w:tcPr>"#
    );

    let with_tc_pr = if tc_xml.contains("<w:tcPr") {
        replace_xml_elements(tc_xml, "w:tcPr", |idx, orig| {
            if idx == 0 {
                tc_pr.clone()
            } else {
                orig.to_string()
            }
        })
    } else if let Some(gt) = tc_xml.find('>') {
        let mut out = String::with_capacity(tc_xml.len() + tc_pr.len());
        out.push_str(&tc_xml[..=gt]);
        out.push_str(&tc_pr);
        out.push_str(&tc_xml[gt + 1..]);
        out
    } else {
        tc_xml.to_string()
    };

    let with_spacing = replace_xml_elements(&with_tc_pr, "w:pPr", |_, ppr_xml| {
        if ppr_xml.contains("<w:spacing") {
            ppr_xml.to_string()
        } else if let Some(end_idx) = ppr_xml.rfind("</w:pPr>") {
            let mut out = String::with_capacity(ppr_xml.len() + 72);
            out.push_str(&ppr_xml[..end_idx]);
            out.push_str(r#"<w:spacing w:before="0" w:after="40" w:line="252" w:lineRule="auto"/>"#);
            out.push_str(&ppr_xml[end_idx..]);
            out
        } else {
            ppr_xml.to_string()
        }
    });

    if !is_header {
        return with_spacing;
    }

    // Ensure every text run in the header row renders bold for clear visual hierarchy.
    replace_xml_elements(&with_spacing, "w:r", |_, r_xml| {
        if r_xml.contains("<w:b/>") || r_xml.contains("<w:b ") {
            return r_xml.to_string();
        }
        if r_xml.contains("<w:rPr>") {
            return r_xml.replacen("<w:rPr>", "<w:rPr><w:b/><w:bCs/>", 1);
        }
        if r_xml.contains("<w:rPr />") {
            return r_xml.replacen("<w:rPr />", "<w:rPr><w:b/><w:bCs/></w:rPr>", 1);
        }
        if r_xml.contains("<w:rPr/>") {
            return r_xml.replacen("<w:rPr/>", "<w:rPr><w:b/><w:bCs/></w:rPr>", 1);
        }
        if let Some(gt) = r_xml.find('>') {
            let mut out = String::with_capacity(r_xml.len() + 32);
            out.push_str(&r_xml[..=gt]);
            out.push_str("<w:rPr><w:b/><w:bCs/></w:rPr>");
            out.push_str(&r_xml[gt + 1..]);
            return out;
        }
        r_xml.to_string()
    })
}

/// Replaces every top-level XML element `<tag ...>...</tag>` or self-closing `<tag .../>`
/// in `xml` using callback `f(match_index, element_slice)`, properly respecting nesting depth
/// and exact tag-name boundaries (so `<w:tr` never matches `<w:trPr`).
fn replace_xml_elements<F>(xml: &str, tag: &str, mut f: F) -> String
where
    F: FnMut(usize, &str) -> String,
{
    let open_prefix = format!("<{tag}");
    let close_tag = format!("</{tag}>");
    let bytes = xml.as_bytes();
    let mut out = String::with_capacity(xml.len() + 256);
    let mut pos = 0usize;
    let mut match_idx = 0usize;

    while let Some(rel) = xml[pos..].find(&open_prefix) {
        let start = pos + rel;
        let after_name = start + open_prefix.len();
        if !is_xml_tag_boundary(bytes, after_name) {
            out.push_str(&xml[pos..after_name]);
            pos = after_name;
            continue;
        }

        let Some(open_gt_rel) = xml[after_name..].find('>') else {
            break;
        };
        let open_end = after_name + open_gt_rel + 1;
        out.push_str(&xml[pos..start]);

        // Self-closing tag (`<w:tcPr/>` or `<w:tcPr />`).
        if bytes[open_end - 2] == b'/' {
            let replacement = f(match_idx, &xml[start..open_end]);
            out.push_str(&replacement);
            match_idx += 1;
            pos = open_end;
            continue;
        }

        // Track nested occurrences of the same tag to locate the matching closing tag.
        let mut depth = 1usize;
        let mut scan = open_end;
        let mut found_end = None;
        while scan < xml.len() {
            let next_open = find_next_open_tag(xml, &open_prefix, scan);
            let next_close = xml[scan..].find(&close_tag).map(|r| scan + r);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    let o_after = o + open_prefix.len();
                    if let Some(gt_rel) = xml[o_after..].find('>') {
                        let o_end = o_after + gt_rel + 1;
                        if bytes[o_end - 2] != b'/' {
                            depth += 1;
                        }
                        scan = o_end;
                    } else {
                        break;
                    }
                }
                (_, Some(c)) => {
                    depth -= 1;
                    scan = c + close_tag.len();
                    if depth == 0 {
                        found_end = Some(scan);
                        break;
                    }
                }
                _ => break,
            }
        }

        if let Some(elem_end) = found_end {
            let replacement = f(match_idx, &xml[start..elem_end]);
            out.push_str(&replacement);
            match_idx += 1;
            pos = elem_end;
        } else {
            out.push_str(&xml[start..]);
            pos = xml.len();
            break;
        }
    }

    if pos < xml.len() {
        out.push_str(&xml[pos..]);
    }
    out
}

fn find_next_open_tag(xml: &str, open_prefix: &str, mut scan: usize) -> Option<usize> {
    let bytes = xml.as_bytes();
    while let Some(rel) = xml[scan..].find(open_prefix) {
        let idx = scan + rel;
        let after = idx + open_prefix.len();
        if is_xml_tag_boundary(bytes, after) {
            return Some(idx);
        }
        scan = after;
    }
    None
}

fn is_xml_tag_boundary(bytes: &[u8], idx: usize) -> bool {
    bytes
        .get(idx)
        .is_some_and(|&b| matches!(b, b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n'))
}

