# AGENTS.md

## Purpose
Assist with a fast, high-precision, always-on **localhost** document converter and **pixel-exact PDF form filler** built in **Rust** (`axum` + `tokio`, embedded **Typst**, **PDFium** / `lopdf`, `pulldown-cmark`, and optional **Pandoc** / **LibreOffice** bridges). Always respect the existing repository; `Cargo.toml`, `Cargo.lock`, active configuration, and source code are the source of truth.

## Global rules
- Inspect `Cargo.toml`, module layout, installed native binaries (`pdfium`, `pandoc`, `tesseract`, `libreoffice`), local changes, and `.docs/` before editing.
- Keep **two distinct pipelines** and never conflate them:
  1. **Format Conversion Pipeline (Hub-and-Spoke IR)**: `Reader -> Canonical Document IR -> Transforms -> Writer` for `MD`, `TXT (docs)`, `TXT (raw)`, `PDF`, `DOCX`, `HTML`, `ODT`, `RTF`.
  2. **In-Place PDF Form-Filling Pipeline**: preserves original PDF pages untouched (AcroForm field updates or exact `(x, y)` overlay stamping) so filled PDFs have **zero layout shift** relative to the original.
- Bind the localhost server strictly to `127.0.0.1` by default (never `0.0.0.0` unless explicitly configured by the user).
- Keep all code identifiers, types, doc comments, and test-intent comments in English. See `.agents/skills/rust-core-conventions/SKILL.md`.
- Never use `.unwrap()` or `.expect()` on untrusted input or HTTP request paths; propagate typed errors cleanly.
- Treat every input document as untrusted: validate magic bytes, enforce upload/decompression size limits, block path traversal, and run external CLI bridges with `shell = false` and strict timeouts.
- Do not add crates, frameworks, or external binaries without a demonstrated need.
- Keep detailed rules in `.agents/skills/*/SKILL.md` and persistent architecture/format facts in `.docs/`; do not duplicate them here.
- Before ending a session, update the active handoff in `.docs/exec-plans/` using `.docs/exec-plans/HANDOFF_TEMPLATE.md`. Record only verified facts: status, scope, changes, tests, risks, and next steps.

## Progressive skill disclosure
1. Identify the task type.
2. Load **only** the skills triggered by that task; add a secondary skill only when a real cross-cutting responsibility is involved.
3. Read the primary skill and open linked `.docs/` references only when needed.
4. If applicable rules conflict, report the conflict before implementation.

| Task | Primary skill | Load additionally when needed |
|---|---|---|
| Rust idioms, Cargo setup, errors, typing, or naming | `rust-core-conventions` | Skill for the affected module |
| Pipeline design, Canonical IR, traits, or FormatRegistry | `converter-architecture` | `rust-core-conventions` |
| Markdown (`pulldown-cmark`) parsing, GFM, or serialization | `markdown-processing` | `encoding-and-sanitization`, `converter-architecture` |
| Reading/extracting text, boxes, tables, or OCR from PDF | `pdf-extraction` | `encoding-and-sanitization`, `file-security-and-sandbox` |
| Generating print-exact PDFs with embedded Typst | `pdf-generation-typst` | `converter-architecture`, `file-security-and-sandbox` |
| Completing PDFs in place (AcroForm or flat `(x, y)` overlay) | `pdf-form-filling-inplace` | `pdf-extraction`, `frontend-local-ui` |
| Docs-style structured `.txt` (`txt_docs`) or raw `.txt` | `structured-txt-docs` | `encoding-and-sanitization`, `converter-architecture` |
| DOCX, HTML, ODT, RTF, or Pandoc/LibreOffice bridges | `office-html-pandoc` | `file-security-and-sandbox`, `converter-architecture` |
| UTF-8/BOM detection, Unicode NFC, ligatures, hyphenation | `encoding-and-sanitization` | Skill for the affected format |
| Magic bytes, zip-bomb limits, path traversal, temp cleanup | `file-security-and-sandbox` | Skill for the affected reader/writer or API |
| Always-on `axum`/`tokio` localhost server, routes, systemd | `localhost-web-server` | `file-security-and-sandbox`, `converter-architecture` |
| Local web UI (drag-and-drop, preview, visual PDF field editor) | `frontend-local-ui` | `localhost-web-server`, `pdf-form-filling-inplace` |
| Golden fixtures, round-trip fidelity, PDF visual checks, QA | `conversion-testing-qa` | Technical skills for the affected area |

## Workflow
- For explicitly requested, routine, bounded changes, inspect, implement, and verify without asking redundant confirmation questions.
- Before broad architectural changes, adding crates or native binaries, changing the Canonical IR schema, or altering localhost network binding: explain the impact and wait for approval.
- Run checks already configured in the repository (`cargo check`, `cargo test`, `cargo clippy` if present); do not invent tools or modify unrelated files.
- At the end of each task, report what changed, which `cargo test` suites and fixture conversions ran, and what remains unverified.

## Definition of done
The change compiles cleanly, avoids `.unwrap()` on untrusted paths, respects Canonical IR and in-place PDF fidelity guarantees, passes relevant `cargo test` fixtures, and reports verified checks and known limitations.
