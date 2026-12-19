---
name: frontend-local-ui
description: Use this skill when building the lightweight localhost web UI for drag-and-drop conversions, format selection, and visual PDF form field placement.
---
# Name: Localhost Web UI and Visual PDF Form Editor

## Description
Use this skill when authoring HTML5, CSS3 design tokens, and vanilla ES6 JS for the local browser interface, including the interactive PDF page canvas for exact field placement.

## Universal Rules (Mandatory)
- Build with semantic HTML5, CSS3 custom properties (`var(--token)` in a single `tokens.css`), and vanilla ES6 JavaScript; do not introduce heavy SPA bundlers or frameworks unless explicitly requested.
- Populate source/target format dropdowns dynamically from `GET /api/formats` so the UI never drifts from backend capabilities.
- For the **PDF Form Editor**, render each page preview PNG at exact aspect ratio and transmit field positions as normalized `(0.0..=1.0)` coordinates relative to the rendered page box so backend PDF-point mapping stays 100 % exact regardless of browser zoom.
- Meet WCAG 2.1 AA contrast, keyboard accessibility, and clear non-blocking warning banners when a conversion reports lossy degradation.
- Never insert untrusted document text via `innerHTML`; use `textContent` or safe DOM element creation.

## Guidelines & Patterns
- Provide two clear top-level tabs in the localhost UI: **Convertir Formatos** (drag-and-drop + options + instant download/preview) and **Completar PDF Exacto** (AcroForm list + click-to-place overlay fields on flat PDFs + template save/load).
- Show an instant visual diff or page preview of the filled PDF before downloading so the user can nudge any field by 1–2 pt if needed.

## Code Example (Minimal and Atomic)
```js
export function clickToNormalizedCoords(event, imgElement) {
  const rect = imgElement.getBoundingClientRect();
  return {
    norm_x: Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width)),
    norm_y: Math.min(1, Math.max(0, (event.clientY - rect.top) / rect.height)),
  };
}
```
