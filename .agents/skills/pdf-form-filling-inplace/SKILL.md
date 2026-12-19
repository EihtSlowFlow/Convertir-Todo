---
name: pdf-form-filling-inplace
description: Use this skill when inspecting, filling, overlaying, or flattening PDF forms in place with zero visual shift relative to the original PDF.
---
# Name: In-Place Exact PDF Form Filling

## Description
Use this skill when completing official or user-supplied PDF forms so the output remains **100 % visually identical** to the original PDF with zero margin or layout shift.

## Universal Rules (Mandatory)
- Never convert a PDF form to Markdown/HTML/DOCX and regenerate it to fill fields; always modify or overlay the **original PDF** in place.
- Detect automatically whether the PDF contains interactive **AcroForm** widgets (`/AcroForm` + `/Fields`) or is a **flat / scanned** PDF with no interactive fields.
- For **AcroForm PDFs**: preserve all original page content streams untouched, set field values (`/V`) with UTF-8/PDFDocEncoding-safe encoding, regenerate widget appearance streams (`/AP` or `/NeedAppearances`), and support optional flattening.
- For **Flat PDFs**: keep every original page vector/raster stream intact and append an overlay content stream stamping text, checkmarks, or signature images at exact PDF-point `(x, y)` coordinates (accounting for page `MediaBox`/`CropBox` and `/Rotate` transforms).
- Embed a UTF-8 TrueType font (or subset) in overlay streams so Spanish characters (`á, é, í, ó, ú, ñ, ü, °`) render accurately in every PDF viewer.

## Guidelines & Patterns
- Expose a `POST /api/pdf-forms/inspect` endpoint that returns page dimensions in PDF points, page preview PNG URLs (rendered via PDFium), and any detected AcroForm fields (`name`, `type`, `rect`, `value`).
- Normalize UI click coordinates (top-left origin in browser pixels) cleanly into PDF coordinates (bottom-left origin in points, `1 pt = 1/72 in`) in a single tested helper function.
- Support saving and reloading reusable **form field templates** (JSON coordinate maps per document hash) so recurring official forms can be filled repeatedly in seconds.
- Always verify filled PDFs by re-rendering filled pages via PDFium and checking that fields land inside their target bounding boxes without clipping.

## Code Example (Minimal and Atomic)
```rust
/// Convert top-left normalized browser coordinates (0.0..=1.0) to PDF points (bottom-left origin).
pub fn normalized_ui_to_pdf_points(
    norm_x: f32,
    norm_y: f32,
    page_width_pt: f32,
    page_height_pt: f32,
) -> (f32, f32) {
    let pdf_x = (norm_x.clamp(0.0, 1.0)) * page_width_pt;
    let pdf_y = (1.0 - norm_y.clamp(0.0, 1.0)) * page_height_pt;
    (pdf_x, pdf_y)
}
```
