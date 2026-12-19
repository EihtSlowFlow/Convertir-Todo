---
name: localhost-web-server
description: Use this skill when building or configuring the always-on axum/tokio localhost HTTP server, routes, upload/download endpoints, or systemd user service.
---
# Name: Always-On Localhost Web Server (Axum)

## Description
Use this skill when implementing HTTP routes, multipart upload handling, streaming downloads, graceful shutdown, and local background service configuration.

## Universal Rules (Mandatory)
- Bind strictly to `127.0.0.1` (default port e.g. `127.0.0.1:7878`, configurable via `HOST`/`PORT` env vars); never expose the server on `0.0.0.0` by default.
- Enforce explicit `DefaultBodyLimit` on multipart upload routes and attach security headers (`X-Content-Type-Options: nosniff`, `Content-Security-Policy`, `Referrer-Policy: no-referrer`).
- Offload blocking/CPU-intensive conversions (Typst, PDFium, `lopdf`, `docx-rs`) to `tokio::task::spawn_blocking` so the localhost server stays responsive under concurrent tabs.
- Implement graceful shutdown on `SIGINT`/`SIGTERM` so temp directories flush cleanly when stopping the daemon.
- Return converted files with accurate `Content-Type`, safe `Content-Disposition: attachment`, and structured warnings in a response header or JSON envelope.

## Guidelines & Patterns
- Keep the API minimal and cohesive: `GET /api/health`, `GET /api/formats`, `POST /api/convert`, `POST /api/pdf-forms/inspect`, `POST /api/pdf-forms/fill`, and static UI at `/`.
- Provide an optional Linux `systemd --user` unit file (`docs/deploy/text-converter.service`) so the user can keep `http://127.0.0.1:7878` running automatically on login with minimal idle RAM.

## Code Example (Minimal and Atomic)
```rust
use axum::{routing::get, Json, Router};
use serde_json::json;

pub fn health_router() -> Router {
    Router::new().route("/api/health", get(|| async { Json(json!({ "status": "ok" })) }))
}
```
