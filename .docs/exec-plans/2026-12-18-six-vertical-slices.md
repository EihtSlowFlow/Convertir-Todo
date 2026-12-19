# Handoff — Full 6-Slice Bootstrap, Conversion Pipelines, In-Place PDF Form Filler & Localhost Daemon

- **Date:** 2026-12-18
- **Branch:** `main`
- **Status:** Completed

## Scope
Implemented all 6 vertical incremental slices for the Rust `text-converter` localhost service:
1. Cargo project bootstrap (`axum` + `tokio`), strict loopback binding (`127.0.0.1:7878`), graceful `SIGINT`/`SIGTERM` shutdown, security headers, typed errors (`thiserror`), and `GET /api/health`.
2. Canonical Document IR (`src/ir/`), UTF-8/BOM + legacy encoding detection (`encoding_rs`, `chardetng`), NFC/LF normalization, `FormatRegistry`, `MD ↔ TXT (docs / raw)`, `GET /api/formats`, and `POST /api/convert`.
3. Embedded Typst 0.15 PDF generation (`src/writers/typst_pdf.rs`) with a strictly sandboxed `World`, bundled UTF-8 fonts (`DejaVuSans` + `typst-assets`), safe markup escaping, and `clean-doc` / `compact` / `academic` profiles.
4. PDFium-based PDF extraction (`src/pdfium_runtime.rs`, `src/readers/pdf.rs`) with bounding-box multi-column reading order, table extraction, modal font-size heading inference, soft-hyphen rejoining, repeating header/footer suppression, and scanned-page detection with optional `tesseract` OCR fallback.
5. Separate in-place PDF Form-Filling Pipeline (`src/pdf_forms/`, `src/server/pdf_forms.rs`) supporting AcroForm inspection/filling/flattening, flat-PDF `(x, y)` overlays with embedded `DejaVuSans` Type0/CIDFontType2 + `/ToUnicode` CMap (zero page shift), reusable JSON coordinate templates, and lightweight localhost UI in `static/`.
6. Native HTML (`scraper` + `ammonia`) and DOCX (`docx-rs`) adapters, isolated Pandoc/LibreOffice bridge for ODT/RTF, `infer` + zip-bomb/path-traversal validation (`src/security.rs`), release build (`target/release/text-converter`), and always-on `systemd --user` service.

## Verified changes
- `Cargo.toml`, `Cargo.lock`, `.gitignore`: Rust edition 2024 crate configuration, lean dev/release profiles (`[profile.dev.package."*"] debug = false`, `[profile.release] strip = "symbols"`), and dependencies.
- `src/error.rs`, `src/lib.rs`, `src/main.rs`: top-level `AppError` HTTP mapping and binary entry point.
- `src/ir/{mod.rs,encoding.rs,math.rs,transforms.rs}`: Canonical IR types (including `Block::MathDisplay` and `Inline::Math`), deterministic decoding/NFC normalization, LaTeX math delimiter preprocessor + inline bare LaTeX extraction (`10\text{ A}`, `0{,}23\text{ A}`, `220.000\text{ V}`, `W_p`, `P_1`, `V_s`, `I_s`, `W_t`, `R_{carga}`, `R_{\text{carga}}`, `R_{eq}`, `10^3`, `$ ... $`, `\frac`, `\sqrt`, Greek/math operators) without touching `snake_case` identifiers or code spans, Unicode/HTML/Typst math translators, and two-pass `normalize_inlines` (coalesces adjacent `Inline::Text` fragments from `pulldown-cmark` before splitting bare inline LaTeX).
- `src/pipeline/mod.rs`, `src/security.rs`: `FormatRegistry`, deterministic 3-tier format detection (`explicit > magic bytes > extension`), `infer` sniffing, and ZIP container zip-bomb + path-traversal validation.
- `src/readers/{mod.rs,markdown.rs,txt.rs,pdf.rs,html.rs,docx.rs,office_bridge.rs}`: readers for `md`, `txt_docs`, `txt_raw`, `pdf`, `html`, `docx`, `odt`, `rtf` (including TSV table parsing in `MarkdownReader` and `TxtDocsReader`, embedded HTML `<table>` parsing in `MarkdownReader`, and Pandoc pipe-table flags on DOCX/ODT/RTF reads).
- `src/writers/{mod.rs,markdown.rs,txt_docs.rs,txt_raw.rs,typst_pdf.rs,html.rs,docx.rs,office_bridge.rs}`: writers for all 8 formats (including full native DOCX print styling in `DocxWriter`: A4 geometry with 20 mm margins, `Arial` 11 pt default typography, `keepNext` headings, post-table paragraph spacing, proportional content-weighted table column widths summing to `9638` twips, explicit `0.75 pt` `#B8C4D4` table & cell borders with `1 pt` header divider, `#EEF2F6` header shading, `#F8FAFC` zebra striping, cell padding, and matching `0.75 pt` `<w:tblBorders>` + `<w:tblCellMar>` injection for Pandoc DOCX tables).
- `src/bridges/mod.rs`: isolated subprocess runner (`shell = false`, RAII temp dir, isolated `HOME`/LibreOffice profile, `--standalone`, `--resource-path=<tmp>`, `--sandbox` where compatible with Ubuntu `pandoc-data`, 30 s timeout) for `pandoc` and `libreoffice`.
- `src/pdfium_runtime.rs`: thread-safe process-wide PDFium dynamic loader and PNG renderer.
- `src/pdf_forms/{mod.rs,utf8_font.rs,templates.rs}`: Pipeline 2 in-place AcroForm & flat-PDF overlay stamper, Type0 UTF-8 TrueType embedding, and JSON template persistence.
- `src/server/{mod.rs,convert.rs,pdf_forms.rs}`: Axum HTTP router, security headers middleware, `spawn_blocking` offload, embedded UI & `.icons/` favicon/brand icon routes (`/favicon.ico`, `/static/icons/*`), and graceful shutdown.
- `static/{index.html,tokens.css,styles.css,app.js,coords.js,paste_md.js}`: vanilla HTML5/CSS/ES6 localhost UI with **Convertir Formatos** (full-width widescreen `.main-shell`, expanded `1.15fr / 1fr` stretched panels with taller flex-grow textarea & preview box, dedicated **Nombre del documento de salida** panel with dynamic `.ext` chip and safe filename sanitization in both tabs, global `[hidden] { display: none !important; }` fix, dynamic `window.location.host` status text, `white-space: pre` on `.preview-box`, and inert `DOMParser`-based rich HTML clipboard paste in `paste_md.js`) and **Completar PDF Exacto** tabs.
- `assets/fonts/DejaVuSans*.ttf`: bundled UTF-8 sans-serif fonts for Typst and PDF overlays.
- `docs/deploy/text-converter.service`: Linux `systemd --user` service unit running `/home/ramiro/.local/bin/text-converter` (installed and enabled at `~/.config/systemd/user/text-converter.service`).
- `tests/{health.rs,convert_md_txt.rs,typst_pdf.rs,pdf_extraction.rs,pdf_forms.rs,office_and_security.rs,math_conversion.rs}` and `tests/fixtures/spanish_sample.md`: automated test suites and golden Spanish fixture.

## Tests & fixture verification
- Commands run:
  - `cargo test` -> **33 passed, 0 failed, 0 ignored** (including live Pandoc `MD ↔ ODT`, `MD ↔ RTF`, `MD ↔ DOCX` native OMML equations `<m:oMathPara>`/`<m:oMath>`/`<m:sSub>`, bare inline subscripts `W_p`/`P_1`/`V_s`/`I_s`/`W_t`/`R_{carga}`/`R_{\text{carga}}` without breaking `snake_case`, TSV tables + DOCX `<w:tblBorders>`, embedded HTML `<table>` parsing, inline bare LaTeX units/Spanish decimals `0{,}23\text{ A}` & `DOCX -> txt_docs` table preservation, Typst/HTML/TXT math rendering, and `tesseract` `spa+eng` OCR).
  - `cargo clippy --all-targets -- -D warnings` -> **0 warnings**.
  - `cargo build --release` -> produced stripped 63 MB binary installed at `~/.local/bin/text-converter`; `cargo clean` reclaimed 5.5 GiB (`target/` removed; 31 GB free).
  - `grep -rn '\.unwrap()\|\.expect(' src/` -> **0 matches** in `src/`.
- Live daemon verifications against `http://127.0.0.1:7878` and `http://convertidor-formatos:7878` (`127.0.0.1 convertidor-formatos` in `/etc/hosts`; `text-converter.service` active and enabled):
  - `GET /api/health` (via both `127.0.0.1:7878` and `convertidor-formatos:7878`) -> `200 OK`
  - `GET /api/formats` -> all 8 formats (`md`, `txt_docs`, `txt_raw`, `pdf`, `html`, `docx`, `odt`, `rtf`) reporting `available: true`
  - `GET /` -> `200 OK` with `nosniff`, `no-referrer`, and CSP headers; `GET /static/paste_md.js` -> `200 OK` (`application/javascript; charset=utf-8`, `nosniff`)
  - `POST /api/convert` (`spanish_sample.md -> txt_docs`, `-> pdf`, `-> odt`, `-> rtf`) -> verified valid UTF-8, `%PDF-1.7`, `OpenDocument Text`, and `{\rtf1...`
  - `POST /api/convert` (transformer power equation snippet `-> docx`) -> verified `word/document.xml` contains `1 <m:oMathPara>`, `1 <m:oMath>`, `7 <m:sSub>`, `3 ×`, and zero raw `\times` / `\qquad` leakage.
  - `POST /api/convert` (`(R_{carga})` + `(R_{\text{carga}})` + TSV table `-> docx`) -> verified `word/document.xml` contains `3 <m:sSub>`, `1 <w:tbl>`, `1 <w:tblBorders>`, and zero `{carga}` leakage.
  - Visual UI layout update (`static/{styles.css,index.html,app.js}`) built via `cargo build --release` (skipped `cargo test` per user instruction for visual-only edits), deployed to `~/.local/bin/text-converter`, `cargo clean` reclaimed 2.1 GiB (`31G` free), and verified live at `http://convertidor-formatos:7878/static/styles.css`.
  - Native DOCX table styling update (`src/writers/docx.rs`, `tests/office_and_security.rs`): `cargo clippy --lib --test office_and_security -- -D warnings` (0 warnings), `cargo test --release --test office_and_security` (4/4 passed), `cargo build --release` deployed to `~/.local/bin/text-converter`, `cargo clean` reclaimed 2.1 GiB (`31G` free), `grep` confirmed 0 `.unwrap()`/`.expect()` in `src/`, and live 5-column DOCX conversion verified proportional `<w:gridCol>` widths (`1202 / 1202 / 2186 / 1619 / 3429` twips = `9638`), `25 <w:tcBorders>`, `1 <w:tblBorders>`, `1 <w:tblCellMar>`, `5 w:fill="EEF2F6"`, `10 w:fill="F8FAFC"`, and `5 <w:cantSplit>`.
  - Brand/favicon icons update (`src/server/mod.rs`, `static/index.html`, `static/styles.css`): embedded and routed 5 icons from `.icons/` (`favicon.ico`, `favicon-16x16.png`, `favicon-32x32.png`, `apple-touch-icon.png`, `logo-buena-carajo-icono.png`; left `logo-buena-carajo.png` unused since no splash/wordmark slot exists). Built via `cargo build --release` (skipped `cargo test` per user instruction for visual-only edits), deployed to `~/.local/bin/text-converter`, `cargo clean` reclaimed 1.5 GiB (`31G` free), and verified all 5 routes returned `200 OK` with matching MIME types and byte lengths on `http://convertidor-formatos:7878`.
  - Output filename panel (`static/{index.html,styles.css,app.js}`): verified JS syntax via `node --check static/app.js`, built via `cargo build --release` (skipped `cargo test` per user instruction for UI edits), deployed to `~/.local/bin/text-converter`, `cargo clean` reclaimed 1.5 GiB (`31G` free), and verified live HTML/JS at `http://convertidor-formatos:7878/` serves `#opt-output-name`, `#opt-output-ext`, `#pdf-output-name`, and `resolveOutputFilename`.
  - GitHub `README.md` (committed on `main`) and new `windows` branch (`src/pdfium_runtime.rs`, `src/bridges/mod.rs`, `src/readers/pdf.rs`, `src/pdf_forms/templates.rs`, `docs/deploy/windows/{setup-windows.ps1,uninstall-windows.ps1}`): `grep` confirmed 0 `.unwrap()`/`.expect()` in `src/`, `cargo clippy --all-targets -- -D warnings` (0 warnings), `cargo test --lib` (8/8 passed, including `formats_file_uri_for_unix_and_windows_paths`), and `cargo clean` reclaimed 2.1 GiB (`30G` free). Note: Windows-target compilation (`#[cfg(windows)]` branches) and PowerShell execution were audited statically on Linux and remain to be verified on a Windows host.
  - `POST /api/pdf-forms/inspect` and `POST /api/pdf-forms/fill` -> verified PDFium PNG preview and UTF-8 overlay `"Aprobado por Ramiro Núñez — 2026"` extracted cleanly via `pdftotext`
  - `ss -tlnp | grep 7878` -> confirmed listening exclusively on `127.0.0.1:7878`

## Known limitations & risks
- `pandoc` 3.7.0.2 and `tesseract-ocr-spa` are now installed and verified live; `libreoffice` is not installed (not required since `pandoc` handles `odt` and `rtf`).
- `libpdfium.so` is installed at `~/.local/lib/pdfium/lib/libpdfium.so` and wired via `PDFIUM_LIB_DIR` in the `systemd --user` unit.
- Interactive visual verification of the two browser tabs via a real browser session was not run manually; all UI routes, JS coordinate helpers, and backing APIs were verified via automated tests and `curl`.

## Next steps
1. Open `http://127.0.0.1:7878` in a browser to try drag-and-drop conversions (all 8 formats enabled) and interactive click-to-place PDF form overlays.
2. Review `git status` and commit the repository changes when ready.

