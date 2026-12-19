---
name: conversion-testing-qa
description: Use this skill when writing cargo test suites, golden fixtures, round-trip fidelity checks, or coordinate/visual verification for filled PDFs.
---
# Name: Conversion Testing and Fidelity QA

## Description
Use this skill to verify reader/writer fidelity, round-trip structural invariants, in-place PDF form accuracy, and regression safety via `cargo test`.

## Universal Rules (Mandatory)
- Maintain small, deterministic golden fixtures in `tests/fixtures/` covering headings, nested lists, tables, code blocks, Spanish diacritics (`ñ`, `á`, `¿`), corrupted inputs, an AcroForm PDF, and a flat PDF form.
- Test every reader/writer across three levels: (1) valid golden fixture, (2) structural IR / semantic assertions, and (3) malformed or oversized input rejection.
- For **in-place PDF form filling**, verify that (a) original page count and dimensions are unchanged, (b) AcroForm values persist on re-read, and (c) flat-PDF overlay text is extractable at the expected page coordinates via PDFium.
- Never commit private, copyrighted, or multi-megabyte real documents to `tests/fixtures/`; generate compact synthetic fixtures instead.
- Report exact `cargo test` commands executed, passed/ignored counts, and any optional system binaries absent in the test environment.

## Guidelines & Patterns
- Assert semantic invariants (headings, paragraph text, table dimensions, UTF-8 preservation) on round-trips (`MD -> Typst PDF -> PDFium -> MD`) rather than brittle byte-for-byte PDF hashes.
- Mark tests requiring optional external binaries (`pandoc`, `tesseract`) with clear feature flags or runtime checks so `cargo test` stays green on clean machines.
- Add a minimal regression test reproducing any reported layout shift, broken table, or encoding bug before fixing it.

## Code Example (Minimal and Atomic)
```rust
#[test]
fn normalized_coords_map_bottom_left_correctly() {
    let (x, y) = crate::pdf_forms::normalized_ui_to_pdf_points(0.5, 0.25, 595.0, 842.0);
    assert!((x - 297.5).abs() < 0.01);
    assert!((y - 631.5).abs() < 0.01);
}
```
