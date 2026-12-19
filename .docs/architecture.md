# Project Architecture and Constraints

## Dual-pipeline architecture
A single pipeline cannot serve both **format conversion** and **exact PDF form completion**: converting a PDF to Markdown/DOCX and re-rendering it will always alter typography and field coordinates. This project therefore separates two explicit pipelines inside one Rust binary:

1. **Format Conversion Pipeline (Hub-and-Spoke Canonical IR)**
   - `Reader (Format -> IR)`: parses `.md`, `.pdf`, `.txt`, `.docx`, `.html` into a validated `Document` IR (`Metadata` + ordered `Block` nodes: `Heading`, `Paragraph`, `List`, `Table`, `CodeBlock`, `BlockQuote`, `HorizontalRule`, `ImageRef`, `PageBreak`).
   - `Transforms (IR -> IR)`: pure normalization passes (Unicode NFC, PDF hyphenation/ligature repair, heading normalization).
   - `Writer (IR -> Format)`: renders the IR into `.md`, `txt_docs`, `txt_raw`, `.pdf` (via embedded **Typst**), `.docx`, or `.html`.
2. **In-Place PDF Form-Filling Pipeline (Zero-Shift Preservation)**
   - **AcroForm PDFs**: inspects interactive widgets (`text`, `checkbox`, `radio`, `dropdown`) via `pdfium-render` / `lopdf`, writes values directly into the form dictionary, updates appearance streams, and optionally flattens.
   - **Flat / Scanned PDFs**: keeps every original PDF page untouched as the base layer; renders preview PNGs via PDFium for the localhost UI so fields can be positioned visually, then stamps text/checkmarks/signatures at exact PDF-point `(x, y)` coordinates via `lopdf` / `printpdf`.

## Target stack (Rust localhost)
- **Language & Runtime:** Rust (stable, edition 2021/2024), async runtime `tokio`.
- **Always-on Localhost Server:** `axum` + `tower-http` bound to `127.0.0.1:<port>`, optional Linux `systemd --user` unit for automatic startup with minimal RAM (~15–40 MB idle).
- **Frontend (Localhost UI):** semantic HTML5, CSS3 custom properties (`var(--token)`), and vanilla ES6 JS served directly by `axum` (single-binary friendly via embedded or static assets).
- **Core Format Engines:**
  - Markdown: `pulldown-cmark` (CommonMark + GFM tables/task lists/footnotes).
  - PDF Generation: embedded **Typst** (`typst` crates) for deterministic, millisecond-fast print layout.
  - PDF Reading & Rendering: `pdfium-render` (Chrome's PDFium engine) for accurate text bounding boxes and page-to-PNG preview rendering; `lopdf` for low-level AcroForm/overlay manipulation.
  - Office & HTML: `scraper` + `ammonia` (HTML), `docx-rs` (DOCX), plus optional isolated `pandoc` / `libreoffice` / `tesseract` subprocess bridges for extended formats and OCR.
- **Encoding & Security:** `encoding_rs`, `chardetng`, `unicode-normalization`, `infer`, `tempfile`.

## Suggested repository layout
- `src/ir/`: Canonical Document IR types and pure transforms.
- `src/readers/`: `markdown.rs`, `pdf.rs`, `txt.rs`, `html.rs`, `docx.rs`.
- `src/writers/`: `markdown.rs`, `txt_docs.rs`, `txt_raw.rs`, `typst_pdf.rs`, `html.rs`, `docx.rs`.
- `src/pdf_forms/`: AcroForm inspector/filler and flat-PDF coordinate overlay stamper.
- `src/pipeline/`: `FormatRegistry`, format sniffing, limits, and execution orchestration.
- `src/server/`: `axum` router, upload/download handlers, PDF preview endpoint, graceful shutdown.
- `src/cli/`: optional CLI subcommands sharing the exact same `pipeline` and `pdf_forms` crates/modules.
- `static/`: lightweight localhost HTML/CSS/JS UI.
- `tests/fixtures/`: compact golden fixtures for conversions and sample AcroForm/flat PDFs.

Do not create unused modules ahead of need; introduce each adapter as its format is implemented.

## Source of truth
1. `Cargo.toml` and `Cargo.lock` for dependencies and Rust edition.
2. Active source code in `src/`.
3. Golden fixtures and tests in `tests/`.
4. This document and `.docs/format-matrix.md`, followed by applicable skills.
