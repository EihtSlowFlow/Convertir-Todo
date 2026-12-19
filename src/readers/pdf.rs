use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pdfium_render::prelude::*;
use tempfile::TempDir;

use crate::ir::{Block, ColumnAlignment, Document, DocumentMetadata, Inline, ListItem};
use crate::pdfium_runtime::{MAX_PDF_PAGES, render_page_to_png, with_pdfium};
use crate::pipeline::{ConversionError, ConversionOptions, DocumentReader, ReadOutput};

const OCR_TIMEOUT_SECS: u64 = 30;

/// Extracts structured text, multi-column reading order, headings, tables, and optional OCR
/// from PDF documents using PDFium bounding-box geometry.
pub struct PdfReader;

impl DocumentReader for PdfReader {
    fn format_id(&self) -> &'static str {
        "pdf"
    }

    fn read(
        &self,
        input: &[u8],
        options: &ConversionOptions,
    ) -> Result<ReadOutput, ConversionError> {
        if !input.starts_with(b"%PDF-") {
            return Err(ConversionError::InvalidInput(
                "input does not start with valid %PDF- magic header".to_string(),
            ));
        }

        let extract_opts = options.pdf_extract.clone();
        with_pdfium(|pdfium| {
            let pdf_doc = pdfium.load_pdf_from_byte_slice(input, None).map_err(|err| {
                ConversionError::InvalidInput(format!("failed to parse PDF document: {err}"))
            })?;

            let page_count = usize::try_from(pdf_doc.pages().len()).unwrap_or(0);
            if page_count == 0 {
                return Err(ConversionError::InvalidInput(
                    "PDF document contains zero pages".to_string(),
                ));
            }
            if page_count > MAX_PDF_PAGES {
                return Err(ConversionError::InvalidInput(format!(
                    "PDF exceeds maximum allowed page count of {MAX_PDF_PAGES} (got {page_count})"
                )));
            }

            let mut metadata = DocumentMetadata {
                source_encoding: Some("PDF".to_string()),
                ..Default::default()
            };
            if let Some(tag) = pdf_doc.metadata().get(PdfDocumentMetadataTagType::Title) {
                let t = tag.value().trim();
                if !t.is_empty() {
                    metadata.title = Some(t.to_string());
                }
            }
            if let Some(tag) = pdf_doc.metadata().get(PdfDocumentMetadataTagType::Author) {
                let a = tag.value().trim();
                if !a.is_empty() {
                    metadata.author = Some(a.to_string());
                }
            }

            let mut warnings = Vec::new();
            let mut extracted_pages: Vec<ExtractedPage> = Vec::with_capacity(page_count);

            for (idx, page) in pdf_doc.pages().iter().enumerate() {
                let page_num = idx + 1;
                let width = page.width().value;
                let height = page.height().value;
                let spans = extract_page_spans(&page, height)?;

                let alpha_chars: usize = spans
                    .iter()
                    .flat_map(|s| s.text.chars())
                    .filter(|c| c.is_alphanumeric())
                    .count();

                if alpha_chars < 6 {
                    let has_images = page
                        .objects()
                        .iter()
                        .any(|obj| obj.object_type() == PdfPageObjectType::Image);
                    if has_images || spans.is_empty() {
                        warnings.push(format!(
                            "page {page_num} appears to be scanned (no extractable text layer)"
                        ));
                        let ocr_lines = if extract_opts.enable_ocr_fallback {
                            run_page_ocr(
                                &page,
                                width,
                                page_num,
                                &extract_opts.ocr_languages,
                                &mut warnings,
                            )
                        } else {
                            Vec::new()
                        };
                        extracted_pages.push(ExtractedPage {
                            width,
                            height,
                            spans: Vec::new(),
                            ocr_text_lines: ocr_lines,
                        });
                        continue;
                    }
                }

                extracted_pages.push(ExtractedPage {
                    width,
                    height,
                    spans,
                    ocr_text_lines: Vec::new(),
                });
            }

            let modal_font_size = compute_modal_font_size(&extracted_pages);
            let repeating_hf = if extract_opts.strip_headers_footers && extracted_pages.len() >= 2 {
                detect_repeating_headers_footers(&extracted_pages)
            } else {
                HashMap::new()
            };

            let mut all_blocks = Vec::new();
            for (page_idx, page_data) in extracted_pages.iter().enumerate() {
                if page_idx > 0 && !all_blocks.is_empty() {
                    all_blocks.push(Block::PageBreak);
                }

                if !page_data.ocr_text_lines.is_empty() {
                    append_ocr_blocks(&page_data.ocr_text_lines, &mut all_blocks);
                    continue;
                }

                let filtered_spans: Vec<TextSpan> = page_data
                    .spans
                    .iter()
                    .filter(|span| {
                        !is_running_header_or_footer(span, page_data.height, &repeating_hf)
                    })
                    .cloned()
                    .collect();

                let page_blocks = reconstruct_page_blocks(
                    &filtered_spans,
                    page_data.width,
                    modal_font_size,
                );
                all_blocks.extend(page_blocks);
            }

            // Trim trailing PageBreak if last page was blank.
            while matches!(all_blocks.last(), Some(Block::PageBreak)) {
                all_blocks.pop();
            }

            Ok(ReadOutput {
                document: Document {
                    metadata,
                    blocks: all_blocks,
                },
                warnings,
                clean_pdf_prose: true,
            })
        })
    }
}

/// Joins words broken with a soft end-of-line hyphen (`docu-` + `mento` -> `documento`),
/// while preserving compound/numeric tokens where the continuation is not lowercase alphabetic.
pub fn rejoin_soft_hyphen(prev_line: &str, next_line: &str) -> Option<String> {
    let trimmed_prev = prev_line.trim_end();
    let trimmed_next = next_line.trim_start();
    let stem = trimmed_prev
        .strip_suffix('-')
        .or_else(|| trimmed_prev.strip_suffix('\u{00AD}'))?;
    let last_stem = stem.chars().last()?;
    let first_next = trimmed_next.chars().next()?;
    if last_stem.is_alphabetic() && first_next.is_lowercase() {
        Some(format!("{stem}{trimmed_next}"))
    } else {
        None
    }
}

/// Geometric text run in top-down PDF-point coordinates (`top_y = 0` at top of page).
#[derive(Debug, Clone)]
struct TextSpan {
    text: String,
    x0: f32,
    x1: f32,
    top_y: f32,
    bottom_y: f32,
    font_size: f32,
    is_bold: bool,
    is_monospace: bool,
}

impl TextSpan {
    fn y_center(&self) -> f32 {
        (self.top_y + self.bottom_y) * 0.5
    }

    fn height(&self) -> f32 {
        (self.bottom_y - self.top_y).abs().max(self.font_size)
    }
}

struct ExtractedPage {
    width: f32,
    height: f32,
    spans: Vec<TextSpan>,
    ocr_text_lines: Vec<String>,
}

/// Extracts word/phrase-level geometric spans from a PDFium page by grouping consecutive
/// characters on the same baseline with tight horizontal spacing.
fn extract_page_spans(page: &PdfPage<'_>, page_height: f32) -> Result<Vec<TextSpan>, ConversionError> {
    let text_page = page
        .text()
        .map_err(|err| ConversionError::Engine(format!("PDFium text extraction failed: {err}")))?;

    let mut raw_chars: Vec<CharBox> = Vec::new();
    for ch in text_page.chars().iter() {
        let Some(c) = ch.unicode_char() else {
            continue;
        };
        if matches!(c, '\r' | '\n' | '\0') {
            continue;
        }
        let rect = match ch.loose_bounds() {
            Ok(r) => r,
            Err(_) => continue,
        };
        let font_size = ch.scaled_font_size().value.max(4.0);
        let font_name_lower = ch.font_name().to_ascii_lowercase();
        let is_bold = ch.font_is_bold_reenforced()
            || matches!(
                ch.font_weight(),
                Some(
                    PdfFontWeight::Weight600
                        | PdfFontWeight::Weight700Bold
                        | PdfFontWeight::Weight800
                        | PdfFontWeight::Weight900
                )
            )
            || font_name_lower.contains("bold")
            || font_name_lower.contains("semibold");
        let is_monospace = ch.font_is_fixed_pitch()
            || font_name_lower.contains("mono")
            || font_name_lower.contains("courier")
            || font_name_lower.contains("consolas")
            || font_name_lower.contains("code");

        // Convert bottom-left PDF points to top-down reading coordinates.
        let top_y = (page_height - rect.top().value).max(0.0);
        let bottom_y = (page_height - rect.bottom().value).max(top_y);
        let x0 = rect.left().value;
        let x1 = rect.right().value.max(x0);

        raw_chars.push(CharBox {
            ch: c,
            x0,
            x1,
            top_y,
            bottom_y,
            font_size,
            is_bold,
            is_monospace,
        });
    }

    if raw_chars.is_empty() {
        return Ok(Vec::new());
    }

    // Group characters into spans separated by line jumps or significant horizontal gaps (e.g. column/table gutters).
    let mut spans: Vec<TextSpan> = Vec::new();
    let mut cur: Option<TextSpan> = None;

    for cb in raw_chars {
        if cb.ch.is_whitespace() {
            if let Some(active) = cur.as_mut() {
                // Keep single space inside a span only if next non-space char stays close; handled via gap check.
                let gap = cb.x0 - active.x1;
                let same_line = (cb.y_center() - active.y_center()).abs() <= active.font_size * 0.6;
                if same_line && gap >= -active.font_size * 0.5 && gap <= active.font_size * 0.9 {
                    if !active.text.ends_with(' ') {
                        active.text.push(' ');
                    }
                    active.x1 = active.x1.max(cb.x1);
                } else {
                    flush_span(&mut cur, &mut spans);
                }
            }
            continue;
        }

        let should_merge = if let Some(active) = cur.as_ref() {
            let same_line = (cb.y_center() - active.y_center()).abs() <= active.font_size.max(cb.font_size) * 0.55;
            let gap = cb.x0 - active.x1;
            let same_font_tier = (cb.font_size - active.font_size).abs() <= 1.2
                && cb.is_monospace == active.is_monospace;
            same_line && same_font_tier && gap >= -active.font_size * 0.6 && gap <= active.font_size * 1.15
        } else {
            false
        };

        if should_merge {
            if let Some(active) = cur.as_mut() {
                let gap = cb.x0 - active.x1;
                if gap > active.font_size * 0.22 && !active.text.ends_with(' ') {
                    active.text.push(' ');
                }
                active.text.push(cb.ch);
                active.x0 = active.x0.min(cb.x0);
                active.x1 = active.x1.max(cb.x1);
                active.top_y = active.top_y.min(cb.top_y);
                active.bottom_y = active.bottom_y.max(cb.bottom_y);
                active.is_bold = active.is_bold || cb.is_bold;
            }
        } else {
            flush_span(&mut cur, &mut spans);
            cur = Some(TextSpan {
                text: cb.ch.to_string(),
                x0: cb.x0,
                x1: cb.x1,
                top_y: cb.top_y,
                bottom_y: cb.bottom_y,
                font_size: cb.font_size,
                is_bold: cb.is_bold,
                is_monospace: cb.is_monospace,
            });
        }
    }
    flush_span(&mut cur, &mut spans);

    Ok(spans)
}

#[derive(Debug, Clone, Copy)]
struct CharBox {
    ch: char,
    x0: f32,
    x1: f32,
    top_y: f32,
    bottom_y: f32,
    font_size: f32,
    is_bold: bool,
    is_monospace: bool,
}

impl CharBox {
    fn y_center(&self) -> f32 {
        (self.top_y + self.bottom_y) * 0.5
    }
}

fn flush_span(cur: &mut Option<TextSpan>, out: &mut Vec<TextSpan>) {
    if let Some(mut span) = cur.take() {
        let trimmed = span.text.trim();
        if !trimmed.is_empty() {
            span.text = trimmed.to_string();
            out.push(span);
        }
    }
}

/// Computes the character-weighted modal body font size (0.5 pt buckets).
fn compute_modal_font_size(pages: &[ExtractedPage]) -> f32 {
    let mut histogram: HashMap<i32, usize> = HashMap::new();
    for page in pages {
        for span in &page.spans {
            if span.is_monospace {
                continue;
            }
            let bucket = (span.font_size * 2.0).round() as i32;
            *histogram.entry(bucket).or_insert(0) += span.text.chars().count();
        }
    }
    histogram
        .into_iter()
        .max_by_key(|&(_, count)| count)
        .map(|(bucket, _)| (bucket as f32) / 2.0)
        .unwrap_or(10.0)
        .max(6.0)
}

/// Detects running headers and footers repeating across >= 50% of pages in the top/bottom 10% bands.
fn detect_repeating_headers_footers(pages: &[ExtractedPage]) -> HashMap<String, usize> {
    let mut freq: HashMap<String, usize> = HashMap::new();
    for page in pages {
        let top_band = page.height * 0.10;
        let bot_band = page.height * 0.90;
        let mut seen_this_page = std::collections::HashSet::new();
        for span in &page.spans {
            if span.bottom_y <= top_band || span.top_y >= bot_band {
                let norm = normalize_hf_signature(&span.text);
                if !norm.is_empty() && seen_this_page.insert(norm.clone()) {
                    *freq.entry(norm).or_insert(0) += 1;
                }
            }
        }
    }
    let threshold = pages.len().div_ceil(2).max(2);
    freq.retain(|_, count| *count >= threshold);
    freq
}

fn normalize_hf_signature(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| if c.is_ascii_digit() { '#' } else { c.to_ascii_lowercase() })
        .collect()
}

fn is_running_header_or_footer(
    span: &TextSpan,
    page_height: f32,
    repeating_hf: &HashMap<String, usize>,
) -> bool {
    let in_band = span.bottom_y <= page_height * 0.10 || span.top_y >= page_height * 0.90;
    if !in_band {
        return false;
    }
    let norm = normalize_hf_signature(&span.text);
    if repeating_hf.contains_key(&norm) {
        return true;
    }
    // Standalone page number patterns in top/bottom 8% margin band.
    let in_tight_band = span.bottom_y <= page_height * 0.08 || span.top_y >= page_height * 0.92;
    in_tight_band && is_page_number_pattern(span.text.trim())
}

fn is_page_number_pattern(s: &str) -> bool {
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() {
        return false;
    }
    if compact.chars().all(|c| c.is_ascii_digit() || matches!(c, '/' | '-' | '–'))
        && compact.chars().any(|c| c.is_ascii_digit())
    {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    (lower.starts_with("página ") || lower.starts_with("pagina ") || lower.starts_with("page "))
        && lower.chars().any(|c| c.is_ascii_digit())
}

/// Visual horizontal line holding left-to-right ordered spans sharing the same vertical baseline.
#[derive(Debug, Clone)]
struct VisualLine {
    spans: Vec<TextSpan>,
    x0: f32,
    top_y: f32,
    bottom_y: f32,
    font_size: f32,
    is_bold: bool,
    is_monospace: bool,
}

impl VisualLine {
    fn from_spans(mut spans: Vec<TextSpan>) -> Self {
        spans.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let x0 = spans.iter().map(|s| s.x0).fold(f32::INFINITY, f32::min);
        let top_y = spans.iter().map(|s| s.top_y).fold(f32::INFINITY, f32::min);
        let bottom_y = spans.iter().map(|s| s.bottom_y).fold(f32::NEG_INFINITY, f32::max);
        let total_chars: usize = spans.iter().map(|s| s.text.chars().count()).sum::<usize>().max(1);
        let weighted_size: f32 = spans
            .iter()
            .map(|s| s.font_size * (s.text.chars().count() as f32))
            .sum::<f32>()
            / (total_chars as f32);
        let bold_chars: usize = spans
            .iter()
            .filter(|s| s.is_bold)
            .map(|s| s.text.chars().count())
            .sum();
        let mono_chars: usize = spans
            .iter()
            .filter(|s| s.is_monospace)
            .map(|s| s.text.chars().count())
            .sum();

        Self {
            spans,
            x0,
            top_y,
            bottom_y,
            font_size: weighted_size,
            is_bold: bold_chars * 2 >= total_chars,
            is_monospace: mono_chars * 2 >= total_chars,
        }
    }

    fn text(&self) -> String {
        let mut out = String::new();
        for (idx, span) in self.spans.iter().enumerate() {
            if idx > 0 {
                let prev = &self.spans[idx - 1];
                if !out.ends_with(' ') && (span.x0 - prev.x1) > prev.font_size * 0.15 {
                    out.push(' ');
                }
            }
            out.push_str(&span.text);
        }
        out.trim().to_string()
    }

    fn height(&self) -> f32 {
        (self.bottom_y - self.top_y).abs().max(self.font_size)
    }
}

fn cluster_spans_into_lines(spans: &[TextSpan]) -> Vec<VisualLine> {
    if spans.is_empty() {
        return Vec::new();
    }
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| a.top_y.total_cmp(&b.top_y).then_with(|| a.x0.total_cmp(&b.x0)));

    let mut groups: Vec<Vec<TextSpan>> = Vec::new();
    for span in sorted {
        let placed = groups.iter_mut().rev().take(6).find(|grp| {
            let avg_y = grp.iter().map(TextSpan::y_center).sum::<f32>() / (grp.len() as f32);
            let avg_h = grp.iter().map(TextSpan::height).sum::<f32>() / (grp.len() as f32);
            (span.y_center() - avg_y).abs() <= avg_h * 0.55
        });
        if let Some(grp) = placed {
            grp.push(span);
        } else {
            groups.push(vec![span]);
        }
    }

    let mut lines: Vec<VisualLine> = groups.into_iter().map(VisualLine::from_spans).collect();
    lines.sort_by(|a, b| a.top_y.total_cmp(&b.top_y));
    lines
}

/// Reconstructs logical blocks on a single page:
/// 1. Splits full-width elements vs. multi-column bands.
/// 2. Detects aligned tables vs. 2/3-column reading flows.
/// 3. Infers headings by modal font size, monospace code blocks, lists, and hyphen-repaired paragraphs.
fn reconstruct_page_blocks(spans: &[TextSpan], page_width: f32, modal_font: f32) -> Vec<Block> {
    if spans.is_empty() {
        return Vec::new();
    }

    // Check whether a global vertical gutter splits part or all of the page into multiple columns.
    if let Some(gutter_x) = find_prose_column_gutter(spans, page_width, modal_font) {
        return reconstruct_with_column_gutter(spans, gutter_x, page_width, modal_font);
    }

    let lines = cluster_spans_into_lines(spans);
    reconstruct_single_column_lines(&lines, modal_font)
}

/// Finds a vertical gutter X separating 2 side-by-side prose columns (as distinct from a table).
fn find_prose_column_gutter(spans: &[TextSpan], page_width: f32, modal_font: f32) -> Option<f32> {
    if page_width < 200.0 || spans.len() < 8 {
        return None;
    }

    let min_x = page_width * 0.30;
    let max_x = page_width * 0.70;
    let step = 4.0f32;
    let mut best_gutter: Option<(f32, usize, f32)> = None;

    let mut candidate_x = min_x;
    while candidate_x <= max_x {
        let mut left_spans = Vec::new();
        let mut right_spans = Vec::new();
        let mut crossing_body = 0usize;

        for span in spans {
            let is_heading_size = span.font_size >= modal_font * 1.20;
            if span.x1 <= candidate_x - 3.0 {
                left_spans.push(span);
            } else if span.x0 >= candidate_x + 3.0 {
                right_spans.push(span);
            } else if !is_heading_size {
                crossing_body += 1;
            }
        }

        if crossing_body == 0 && left_spans.len() >= 4 && right_spans.len() >= 4 {
            let left_lines = cluster_spans_into_lines(&left_spans.iter().copied().cloned().collect::<Vec<_>>());
            let right_lines = cluster_spans_into_lines(&right_spans.iter().copied().cloned().collect::<Vec<_>>());

            // Must overlap vertically across multiple rows AND look like prose columns (wider text or uneven baselines),
            // rather than a short key/value table!
            let left_top = left_lines.first().map(|l| l.top_y).unwrap_or(0.0);
            let left_bot = left_lines.last().map(|l| l.bottom_y).unwrap_or(0.0);
            let right_top = right_lines.first().map(|l| l.top_y).unwrap_or(0.0);
            let right_bot = right_lines.last().map(|l| l.bottom_y).unwrap_or(0.0);
            let overlap_y = left_bot.min(right_bot) - left_top.max(right_top);

            let left_avg_chars = avg_line_chars(&left_lines);
            let right_avg_chars = avg_line_chars(&right_lines);
            let left_has_internal_table = looks_like_table_band(&left_lines, modal_font);
            let right_has_internal_table = looks_like_table_band(&right_lines, modal_font);

            let is_prose_columns = left_lines.len() >= 3
                && right_lines.len() >= 3
                && overlap_y >= modal_font * 3.0
                && (left_avg_chars >= 22.0 && right_avg_chars >= 22.0)
                && !left_has_internal_table
                && !right_has_internal_table;

            if is_prose_columns {
                let left_max_x = left_spans.iter().map(|s| s.x1).fold(0.0f32, f32::max);
                let right_min_x = right_spans.iter().map(|s| s.x0).fold(page_width, f32::min);
                let gutter_width = right_min_x - left_max_x;
                if gutter_width >= modal_font * 0.9 {
                    let score = left_lines.len() + right_lines.len();
                    let replace = match best_gutter {
                        None => true,
                        Some((_, prev_score, prev_w)) => {
                            score > prev_score || (score == prev_score && gutter_width > prev_w)
                        }
                    };
                    if replace {
                        best_gutter = Some(((left_max_x + right_min_x) * 0.5, score, gutter_width));
                    }
                }
            }
        }

        candidate_x += step;
    }

    best_gutter.map(|(gx, _, _)| gx)
}

fn avg_line_chars(lines: &[VisualLine]) -> f32 {
    if lines.is_empty() {
        return 0.0;
    }
    let total: usize = lines.iter().map(|l| l.text().chars().count()).sum();
    (total as f32) / (lines.len() as f32)
}

/// Splits a page with a prose gutter into horizontal bands:
/// full-width spans (e.g. banners/titles/tables crossing the gutter) stay in vertical sequence,
/// while each 2-column band reads the entire left column top->bottom followed by the entire right column.
fn reconstruct_with_column_gutter(
    spans: &[TextSpan],
    gutter_x: f32,
    _page_width: f32,
    modal_font: f32,
) -> Vec<Block> {
    let mut full_width_lines: Vec<VisualLine> = Vec::new();
    let mut column_spans: Vec<TextSpan> = Vec::new();

    // Any span crossing the gutter belongs to a full-width band; check lines first.
    let all_lines = cluster_spans_into_lines(spans);
    for line in all_lines {
        let crosses = line.spans.iter().any(|s| s.x0 < gutter_x && s.x1 > gutter_x);
        // Also keep full-width tables (3+ columns on one visual line) intact across the page width!
        let has_three_cols = split_line_into_cells(&line, modal_font).len() >= 3;
        if crosses || has_three_cols {
            full_width_lines.push(line);
        } else {
            column_spans.extend(line.spans);
        }
    }

    // Partition column spans into vertical bands separated by the Y positions of full-width blocks.
    full_width_lines.sort_by(|a, b| a.top_y.total_cmp(&b.top_y));

    let mut bands: Vec<PageBand> = Vec::new();
    let mut prev_y = f32::NEG_INFINITY;

    let mut fw_idx = 0usize;
    while fw_idx < full_width_lines.len() {
        let fw_start_y = full_width_lines[fw_idx].top_y;

        // Collect column spans strictly above this full-width line.
        let above: Vec<TextSpan> = column_spans
            .iter()
            .filter(|s| s.y_center() > prev_y && s.y_center() < fw_start_y)
            .cloned()
            .collect();
        if !above.is_empty() {
            bands.push(PageBand::TwoColumn(above));
        }

        // Group contiguous full-width lines (e.g. a multi-row full-width table or wrapped banner).
        let mut fw_group = vec![full_width_lines[fw_idx].clone()];
        let mut group_bottom = full_width_lines[fw_idx].bottom_y;
        fw_idx += 1;
        while fw_idx < full_width_lines.len() {
            let next_top = full_width_lines[fw_idx].top_y;
            let has_col_between = column_spans
                .iter()
                .any(|s| s.y_center() > group_bottom && s.y_center() < next_top);
            if has_col_between {
                break;
            }
            group_bottom = group_bottom.max(full_width_lines[fw_idx].bottom_y);
            fw_group.push(full_width_lines[fw_idx].clone());
            fw_idx += 1;
        }
        prev_y = group_bottom;
        bands.push(PageBand::FullWidth(fw_group));
    }

    let trailing: Vec<TextSpan> = column_spans
        .iter()
        .filter(|s| s.y_center() > prev_y)
        .cloned()
        .collect();
    if !trailing.is_empty() {
        bands.push(PageBand::TwoColumn(trailing));
    }

    let mut blocks = Vec::new();
    for band in bands {
        match band {
            PageBand::FullWidth(lines) => {
                blocks.extend(reconstruct_single_column_lines(&lines, modal_font));
            }
            PageBand::TwoColumn(band_spans) => {
                let left: Vec<TextSpan> = band_spans
                    .iter()
                    .filter(|s| s.x1 <= gutter_x + 4.0)
                    .cloned()
                    .collect();
                let right: Vec<TextSpan> = band_spans
                    .iter()
                    .filter(|s| s.x0 > gutter_x - 4.0)
                    .cloned()
                    .collect();
                let left_lines = cluster_spans_into_lines(&left);
                let right_lines = cluster_spans_into_lines(&right);
                blocks.extend(reconstruct_single_column_lines(&left_lines, modal_font));
                blocks.extend(reconstruct_single_column_lines(&right_lines, modal_font));
            }
        }
    }
    blocks
}

enum PageBand {
    FullWidth(Vec<VisualLine>),
    TwoColumn(Vec<TextSpan>),
}

/// Checks if a sequence of lines represents an aligned multi-column table.
fn looks_like_table_band(lines: &[VisualLine], modal_font: f32) -> bool {
    if lines.len() < 2 {
        return false;
    }
    let multi_cell_rows = lines
        .iter()
        .filter(|l| split_line_into_cells(l, modal_font).len() >= 2)
        .count();
    multi_cell_rows >= 2 && multi_cell_rows * 2 >= lines.len()
}

/// Splits a visual line into horizontal cell segments wherever the gap between adjacent spans
/// exceeds a clear tabular gutter (`>= 1.6 * font_size`).
fn split_line_into_cells(line: &VisualLine, modal_font: f32) -> Vec<(f32, f32, String)> {
    let mut cells: Vec<(f32, f32, String)> = Vec::new();
    let gap_threshold = (line.font_size.max(modal_font)) * 1.6;

    for span in &line.spans {
        if let Some(last) = cells.last_mut()
            && (span.x0 - last.1) < gap_threshold
        {
            if !last.2.ends_with(' ') && (span.x0 - last.1) > span.font_size * 0.15 {
                last.2.push(' ');
            }
            last.2.push_str(&span.text);
            last.1 = last.1.max(span.x1);
            continue;
        }
        cells.push((span.x0, span.x1, span.text.clone()));
    }
    cells
}

/// Reconstructs headings, tables, code blocks, lists, and paragraphs from an ordered single-column line stream.
fn reconstruct_single_column_lines(lines: &[VisualLine], modal_font: f32) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut i = 0usize;

    while i < lines.len() {
        // 1. Monospace code block run.
        if lines[i].is_monospace {
            let mut code_lines = Vec::new();
            while i < lines.len() && lines[i].is_monospace {
                code_lines.push(lines[i].text());
                i += 1;
            }
            blocks.push(Block::CodeBlock {
                language: None,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // 2. Aligned table detection: 2+ consecutive lines with 2+ cells whose column X anchors align.
        if let Some((table_block, next_i)) = try_extract_table(lines, i, modal_font) {
            blocks.push(table_block);
            i = next_i;
            continue;
        }

        // 3. Heading inference relative to document modal font size.
        if let Some(level) = infer_heading_level(&lines[i], modal_font) {
            let mut title = lines[i].text();
            let heading_size = lines[i].font_size;
            let mut prev_bottom = lines[i].bottom_y;
            i += 1;
            // Join wrapped multi-line heading with matching font size and tight spacing.
            while i < lines.len()
                && (lines[i].font_size - heading_size).abs() <= 1.0
                && (lines[i].top_y - prev_bottom) <= heading_size * 0.9
                && infer_heading_level(&lines[i], modal_font) == Some(level)
            {
                let next_txt = lines[i].text();
                if let Some(joined) = rejoin_soft_hyphen(&title, &next_txt) {
                    title = joined;
                } else {
                    title.push(' ');
                    title.push_str(&next_txt);
                }
                prev_bottom = lines[i].bottom_y;
                i += 1;
            }
            blocks.push(Block::Heading {
                level,
                content: vec![Inline::Text(title)],
            });
            continue;
        }

        // 4. Bullet or numbered list items.
        if let Some((ordered, start, _)) = parse_pdf_list_marker(&lines[i].text()) {
            let mut items = Vec::new();
            while i < lines.len() {
                let txt = lines[i].text();
                let Some((item_ord, _, first_text)) = parse_pdf_list_marker(&txt) else {
                    break;
                };
                if item_ord != ordered {
                    break;
                }
                let item_x0 = lines[i].x0;
                let mut prev_bot = lines[i].bottom_y;
                let mut item_text = first_text.to_string();
                i += 1;

                while i < lines.len() {
                    let cont_txt = lines[i].text();
                    let gap = lines[i].top_y - prev_bot;
                    if gap > lines[i].height() * 1.45
                        || parse_pdf_list_marker(&cont_txt).is_some()
                        || infer_heading_level(&lines[i], modal_font).is_some()
                        || lines[i].is_monospace
                        || lines[i].x0 + 4.0 < item_x0
                    {
                        break;
                    }
                    if let Some(joined) = rejoin_soft_hyphen(&item_text, &cont_txt) {
                        item_text = joined;
                    } else {
                        item_text.push(' ');
                        item_text.push_str(&cont_txt);
                    }
                    prev_bot = lines[i].bottom_y;
                    i += 1;
                }

                items.push(ListItem {
                    checked: None,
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

        // 5. Regular prose paragraph: join wrapped lines and repair end-of-line soft hyphens.
        let mut para = lines[i].text();
        let mut prev_bottom = lines[i].bottom_y;
        let mut prev_height = lines[i].height();
        let first_x0 = lines[i].x0;
        i += 1;

        while i < lines.len() {
            if lines[i].is_monospace
                || infer_heading_level(&lines[i], modal_font).is_some()
                || parse_pdf_list_marker(&lines[i].text()).is_some()
                || try_extract_table(lines, i, modal_font).is_some()
            {
                break;
            }
            let gap = lines[i].top_y - prev_bottom;
            // New paragraph on clear vertical gap or strong first-line indentation after sentence end.
            let indented_new_para = (lines[i].x0 - first_x0) > modal_font * 1.5
                && para.ends_with(['.', '!', '?', ':', '»', '"']);
            if gap > prev_height * 0.95 || indented_new_para {
                break;
            }
            let next_txt = lines[i].text();
            if let Some(joined) = rejoin_soft_hyphen(&para, &next_txt) {
                para = joined;
            } else {
                para.push(' ');
                para.push_str(&next_txt);
            }
            prev_bottom = lines[i].bottom_y;
            prev_height = lines[i].height();
            i += 1;
        }

        if !para.trim().is_empty() {
            blocks.push(Block::Paragraph(vec![Inline::Text(para)]));
        }
    }

    blocks
}

fn infer_heading_level(line: &VisualLine, modal_font: f32) -> Option<u8> {
    let text = line.text();
    let char_count = text.chars().count();
    if char_count == 0 || char_count > 140 {
        return None;
    }
    let ratio = line.font_size / modal_font;
    if ratio >= 1.45 {
        Some(1)
    } else if ratio >= 1.22 {
        Some(2)
    } else if (ratio >= 1.08 && (line.is_bold || char_count <= 85))
        || (line.is_bold && char_count <= 75 && !text.ends_with('.') && !text.contains(", "))
    {
        Some(3)
    } else {
        None
    }
}

fn parse_pdf_list_marker(s: &str) -> Option<(bool, u64, &str)> {
    for bullet in ["• ", "▪ ", "◦ ", "- ", "* ", "– ", "— "] {
        if let Some(rest) = s.strip_prefix(bullet) {
            return Some((false, 1, rest.trim()));
        }
    }
    let digits = s.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && digits <= 3 {
        let rest = s.get(digits..)?;
        if let Some(after) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))
            && let Ok(num) = s[..digits].parse::<u64>()
        {
            return Some((true, num, after.trim()));
        }
    }
    None
}

type CellSegment = (f32, f32, String);
type TableRowBand = (f32, f32, Vec<CellSegment>);

/// Attempts to parse a contiguous block of aligned multi-cell lines starting at `start` into a `Block::Table`.
fn try_extract_table(lines: &[VisualLine], start: usize, modal_font: f32) -> Option<(Block, usize)> {
    let first_cells = split_line_into_cells(&lines[start], modal_font);
    if first_cells.len() < 2 {
        return None;
    }

    let mut raw_rows: Vec<TableRowBand> = Vec::new();
    raw_rows.push((lines[start].top_y, lines[start].bottom_y, first_cells));

    let mut idx = start + 1;
    while idx < lines.len() {
        let gap = lines[idx].top_y - raw_rows.last().map(|r| r.1).unwrap_or(0.0);
        if gap > modal_font * 3.0 {
            break;
        }
        let cells = split_line_into_cells(&lines[idx], modal_font);
        if cells.len() >= 2 {
            raw_rows.push((lines[idx].top_y, lines[idx].bottom_y, cells));
            idx += 1;
        } else {
            break;
        }
    }

    if raw_rows.len() < 2 {
        return None;
    }

    // Cluster cell X-start positions into canonical columns (tolerance = 2.0 * modal_font).
    let mut col_anchors: Vec<f32> = Vec::new();
    for (_, _, cells) in &raw_rows {
        for &(x0, _, _) in cells {
            if !col_anchors.iter().any(|&a| (a - x0).abs() <= modal_font * 2.5) {
                col_anchors.push(x0);
            }
        }
    }
    col_anchors.sort_by(f32::total_cmp);
    let col_count = col_anchors.len();
    if !(2..=12).contains(&col_count) {
        return None;
    }

    // Reject false positives where columns don't actually align across rows.
    let aligned_rows: Vec<Vec<Vec<Inline>>> = raw_rows
        .iter()
        .map(|(_, _, cells)| {
            let mut row = vec![String::new(); col_count];
            for (x0, _, text) in cells {
                let best_col = col_anchors
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| (**a - *x0).abs().total_cmp(&(**b - *x0).abs()))
                    .map(|(c, _)| c)
                    .unwrap_or(0);
                if !row[best_col].is_empty() {
                    row[best_col].push(' ');
                }
                row[best_col].push_str(text.trim());
            }
            row.into_iter()
                .map(|c| {
                    if c.is_empty() {
                        Vec::new()
                    } else {
                        vec![Inline::Text(c)]
                    }
                })
                .collect()
        })
        .collect();

    let mut iter = aligned_rows.into_iter();
    let headers = iter.next().unwrap_or_default();
    let rows: Vec<Vec<Vec<Inline>>> = iter.collect();
    let alignments = vec![ColumnAlignment::Left; col_count];

    Some((
        Block::Table {
            headers,
            alignments,
            rows,
        },
        idx,
    ))
}

/// Renders a scanned PDF page at 300 DPI via PDFium and runs `tesseract` safely (`shell = false`)
/// with a strict timeout and RAII temporary directory cleanup.
fn run_page_ocr(
    page: &PdfPage<'_>,
    page_width_pts: f32,
    page_num: usize,
    requested_langs: &str,
    warnings: &mut Vec<String>,
) -> Vec<String> {
    let available_langs = match probe_tesseract_langs() {
        Some(langs) => langs,
        None => {
            warnings.push(format!(
                "tesseract binary unavailable; skipped OCR for scanned page {page_num}"
            ));
            return Vec::new();
        }
    };

    let effective_langs = resolve_ocr_languages(requested_langs, &available_langs, warnings);
    let target_px = ((page_width_pts / 72.0) * 300.0).clamp(1200.0, 3200.0) as i32;
    let png_bytes = match render_page_to_png(page, target_px) {
        Ok(bytes) => bytes,
        Err(err) => {
            warnings.push(format!("failed rendering page {page_num} for OCR: {err}"));
            return Vec::new();
        }
    };

    let tmp_dir = match TempDir::new() {
        Ok(d) => d,
        Err(err) => {
            warnings.push(format!("failed creating temp directory for OCR: {err}"));
            return Vec::new();
        }
    };
    let png_path = tmp_dir.path().join(format!("page_{page_num}.png"));
    if let Err(err) = std::fs::write(&png_path, &png_bytes) {
        warnings.push(format!("failed writing OCR PNG temp file: {err}"));
        return Vec::new();
    }

    let mut cmd = Command::new("tesseract");
    hide_tesseract_window(&mut cmd);
    cmd.arg(&png_path)
        .arg("stdout")
        .arg("-l")
        .arg(&effective_langs)
        .arg("--dpi")
        .arg("300")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            warnings.push(format!("failed spawning tesseract for page {page_num}: {err}"));
            return Vec::new();
        }
    };

    let deadline = Instant::now() + Duration::from_secs(OCR_TIMEOUT_SECS);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    warnings.push(format!(
                        "tesseract OCR timed out after {OCR_TIMEOUT_SECS}s on page {page_num}"
                    ));
                    return Vec::new();
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                warnings.push(format!("error waiting for tesseract on page {page_num}: {err}"));
                return Vec::new();
            }
        }
    }

    let output = match child.wait_with_output() {
        Ok(out) => out,
        Err(err) => {
            warnings.push(format!("failed reading tesseract output on page {page_num}: {err}"));
            return Vec::new();
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        warnings.push(format!(
            "tesseract OCR exited with status {} on page {page_num}: {}",
            output.status,
            stderr.trim()
        ));
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    warnings.push(format!(
        "page {page_num} extracted via tesseract OCR (languages: {effective_langs})"
    ));
    text.lines().map(str::to_string).collect()
}

#[cfg(windows)]
fn hide_tesseract_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_tesseract_window(_cmd: &mut Command) {}

fn probe_tesseract_langs() -> Option<Vec<String>> {
    let mut cmd = Command::new("tesseract");
    hide_tesseract_window(&mut cmd);
    let out = cmd
        .arg("--list-langs")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let langs: Vec<String> = stdout
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    Some(langs)
}

fn resolve_ocr_languages(
    requested: &str,
    available: &[String],
    warnings: &mut Vec<String>,
) -> String {
    let sanitized_parts: Vec<&str> = requested
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .collect();

    let mut matched = Vec::new();
    let mut missing = Vec::new();
    for lang in sanitized_parts {
        if available.iter().any(|a| a == lang) {
            matched.push(lang.to_string());
        } else {
            missing.push(lang.to_string());
        }
    }

    if !missing.is_empty() {
        warnings.push(format!(
            "requested tesseract language pack(s) not installed: {}",
            missing.join(", ")
        ));
    }

    if matched.is_empty() {
        if available.iter().any(|a| a == "eng") {
            "eng".to_string()
        } else {
            available
                .first()
                .cloned()
                .unwrap_or_else(|| "eng".to_string())
        }
    } else {
        matched.join("+")
    }
}

fn append_ocr_blocks(lines: &[String], out: &mut Vec<Block>) {
    let mut current = String::new();
    for raw in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            if !current.is_empty() {
                out.push(Block::Paragraph(vec![Inline::Text(std::mem::take(
                    &mut current,
                ))]));
            }
            continue;
        }
        if current.is_empty() {
            current.push_str(trimmed);
        } else if let Some(joined) = rejoin_soft_hyphen(&current, trimmed) {
            current = joined;
        } else {
            current.push(' ');
            current.push_str(trimmed);
        }
    }
    if !current.is_empty() {
        out.push(Block::Paragraph(vec![Inline::Text(current)]));
    }
}

#[cfg(test)]
mod tests {
    use super::rejoin_soft_hyphen;

    #[test]
    fn rejoin_soft_hyphen_repairs_spanish_line_breaks_safely() {
        assert_eq!(
            rejoin_soft_hyphen("informa-", "ción técnica"),
            Some("información técnica".to_string())
        );
        assert_eq!(
            rejoin_soft_hyphen("docu-", "mento"),
            Some("documento".to_string())
        );
        // Preserves non-lowercase continuations such as acronyms or digits.
        assert_eq!(rejoin_soft_hyphen("UTF-", "8"), None);
        assert_eq!(rejoin_soft_hyphen("Sección-", "General"), None);
    }
}

