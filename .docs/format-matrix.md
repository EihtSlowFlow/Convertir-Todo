# Supported Format & Fidelity Matrix

## Pipeline 1 — Format Conversions (Hub-and-Spoke IR)

| Source -> Target | Engine Path | Expected Fidelity | Key Challenges to Handle |
|---|---|---|---|
| `MD -> PDF` | `pulldown-cmark -> IR -> Typst` | **Exact / Print-grade** | Pagination, widow/orphan control, multi-page table headers, code wrapping |
| `MD -> TXT (docs)` | `pulldown-cmark -> IR -> txt_docs` | **High (structural)** | 80-col wrapping, ruled headings, aligned monospace tables, link footnotes |
| `MD -> DOCX / HTML` | `pulldown-cmark -> IR -> docx-rs / HTML` | **High (lossless core)** | Semantic styles (`Heading 1..6`), nested lists, escaped text |
| `PDF -> MD` | `pdfium-render (boxes) -> IR -> MD` | **Medium-High** | Multi-column reading order, header/footer removal, broken hyphenation, tables |
| `PDF -> TXT (docs)` | `pdfium-render (boxes) -> IR -> txt_docs` | **Medium-High** | Reconstructing paragraphs vs. hard line wraps, preserving hierarchy & tables |
| `TXT (docs) -> MD / PDF` | `txt_docs reader -> IR -> MD / Typst` | **Medium-High** | Conservative heading/list/table inference without mangling prose |
| `DOCX / ODT / RTF <-> MD` | `docx-rs` or isolated `pandoc` bridge | **High** | Preserving semantic headings, tables, footnotes, UTF-8 accents |
| `Scanned PDF -> MD / TXT` | `pdfium -> PNG (300 DPI) -> tesseract` | **Best-effort (OCR)** | Explicit OCR warning, language packs (`spa+eng`), deskew/contrast |

## Pipeline 2 — In-Place PDF Form Completion (Zero-Shift)

| PDF Type | Engine Path | Visual Fidelity | How It Works |
|---|---|---|---|
| **Interactive AcroForm PDF** | `lopdf` / `pdfium-render` | **100 % Exact (1:1)** | Reads field names/types/rects, fills values in place, regenerates appearance streams, optional flatten |
| **Flat / Scanned PDF Form** | `pdfium-render` (preview) + `lopdf` (overlay) | **100 % Exact (1:1)** | Original page stays untouched; localhost UI captures exact `(x, y, font_size)` points and stamps overlay |

## Non-negotiable fidelity rules
- Never convert a PDF form through Markdown/HTML just to fill fields; always route form completion through Pipeline 2 (`pdf_forms`).
- Never silently drop text content; emit structured warnings in `ConversionResult.warnings` whenever a target format degrades a feature.
- Preserve UTF-8 characters (Spanish accents, `ñ`, `¿`, `¡`, em-dashes, symbols) across every reader, writer, and PDF overlay font.
