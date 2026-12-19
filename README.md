# Agent Harness — Rust Localhost Text Converter & Exact PDF Form Filler

Modular `AGENTS.md` + `.agents/skills/` + `.docs/` harness tailored for a high-precision **Rust** always-on localhost application that both converts across text/document formats (`MD`, `TXT tipo docs`, `TXT raw`, `PDF`, `DOCX`, `HTML`, `ODT`, `RTF`) and completes PDFs **in place** with zero layout shift.

## How to install in your new repository
1. Extract this archive into the **root** of your new Rust repository so `AGENTS.md`, `.agents/`, and `.docs/` sit next to `Cargo.toml`.
2. Review `.docs/architecture.md` and `.docs/format-matrix.md` to confirm the native libraries/engines you want enabled (`pdfium`, embedded `typst`, optional `pandoc`/`tesseract`).
3. Keep `AGENTS.md` concise as the routing map; place detailed crate/format rules inside `.agents/skills/<skill>/SKILL.md`.
4. Copy `.docs/exec-plans/HANDOFF_TEMPLATE.md` when starting each feature or milestone to keep continuity across sessions.

## Contents
- `AGENTS.md`: concise global rules, dual-pipeline invariant, and progressive skill-activation matrix.
- `.docs/architecture.md`: Rust + Axum localhost architecture, Hub-and-Spoke Canonical IR, and In-Place PDF Form-Filling pipeline.
- `.docs/format-matrix.md`: conversion and form-filling fidelity matrix with exact engine choices.
- `.docs/exec-plans/HANDOFF_TEMPLATE.md`: session handoff template.
- `.agents/skills/*/SKILL.md`: 13 focused Rust/document skills with mandatory rules, patterns, and atomic examples.
- `SKILL-LINE-COUNTS.txt`: auditable line counts for every skill file.

## Design principle
`AGENTS.md` answers **what to load**; each `SKILL.md` answers **how to act on that task**; `.docs/` holds persistent architectural facts and conversion matrices that must not be repeated in every skill.
