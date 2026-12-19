---
name: rust-core-conventions
description: Use this skill when establishing Rust idioms, Cargo workspace/crate organization, error types, naming, comments, or formatting in this repository.
---
# Name: Rust Core Conventions

## Description
Use this skill when writing new Rust modules, defining error enums, refactoring public APIs, or enforcing repository coding standards.

## Universal Rules (Mandatory)
- Inspect `Cargo.toml`, `rustfmt.toml`, and nearby modules before introducing new patterns or dependencies.
- Never call `.unwrap()`, `.expect()`, or indexing (`slice[i]`) on untrusted document bytes, parsed fields, or HTTP request inputs; return `Result<T, E>` with typed errors (`thiserror`).
- Write all identifiers (crates, modules, structs, traits, functions, variables) and comments consistently in English.
- Keep comments concise and focused on invariants, coordinate systems, or format quirks; never narrate straightforward code.
- Do not add crates or run repo-wide formatting across unrelated files without justification.

## Guidelines & Patterns
- Define module-scoped domain error enums using `thiserror::Error` and convert them cleanly at the `axum` / CLI boundary.
- Keep CPU-heavy document parsing, PDFium rendering, and Typst compilation off the `tokio` async worker threads via `tokio::task::spawn_blocking`.
- Name reader and writer modules symmetrically (`readers/markdown.rs`, `writers/markdown.rs`) and keep pure IR logic decoupled from filesystem and HTTP I/O.
- Prefer explicit borrowing (`&[u8]`, `&str`) over unnecessary `.clone()` on large document buffers.

## Code Example (Minimal and Atomic)
```rust
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConversionError {
    #[error("unsupported format: {0}")]
    UnsupportedFormat(String),
    #[error("input exceeds maximum allowed size of {limit} bytes")]
    InputTooLarge { limit: usize },
}
```
