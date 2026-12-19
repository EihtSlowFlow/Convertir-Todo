---
name: pdf-extraction
description: Use this skill when extracting text, bounding boxes, multi-column reading order, tables, or OCR content from PDFs using PDFium.
---
# Name: PDF Extraction and Layout Reconstruction

## Description
Use this skill when building `pdf -> md`, `pdf -> txt_docs`, or `pdf -> docx/html` readers using `pdfium-render` geometry and optional OCR fallback.

## Universal Rules (Mandatory)
- Inspect whether each PDF page has an extractable text layer vs. image-only scanned content; never silently emit empty text on a scanned PDF without emitting a structured warning or invoking OCR.
- Reconstruct logical reading order from character/word bounding boxes (`top -> bottom`, column-aware `left -> right`) instead of trusting raw PDF content-stream order.
- Detect repeating running headers, footers, and page numbers via cross-page position and frequency heuristics, never fixed hardcoded margins that clip content.
- Repair PDF soft line wraps and end-of-line word hyphenation (`docu-\nmento` -> `documento`) while preserving intentional paragraph breaks, list items, and tables.
- Enforce maximum page-count and memory bounds before rendering or extracting pages, and run PDFium work inside `spawn_blocking`.

## Guidelines & Patterns
- Infer `Heading` levels (`H1`..`H4`) relative to the document's modal body font size and bold weight rather than fixed point thresholds.
- Group aligned horizontal/vertical text spans or ruling lines into `Block::Table` and exclude table regions from paragraph extraction to avoid duplicated text.
- When OCR is requested for scanned pages, render at 300 DPI via PDFium, invoke `tesseract` with explicit language packs (`spa+eng`) and `shell = false`, and tag the result with an OCR warning.

## Code Example (Minimal and Atomic)
```rust
pub fn rejoin_soft_hyphen(prev_line: &str, next_line: &str) -> Option<String> {
    let stem = prev_line.strip_suffix('-')?;
    let first_next = next_line.chars().next()?;
    if stem.chars().last()?.is_alphabetic() && first_next.is_lowercase() {
        Some(format!("{stem}{next_line}"))
    } else {
        None
    }
}
```
