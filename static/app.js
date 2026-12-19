import { clickToNormalizedCoords, nudgeNormalizedByPoints } from "/static/coords.js";
import { htmlClipboardToMarkdown } from "/static/paste_md.js";

const state = {
  formats: [],
  convertFile: null,
  lastConvertedBlob: null,
  lastConvertedFilename: "converted.txt",
  lastConvertedExtension: "txt",

  pdfFile: null,
  pdfInspect: null,
  currentPage: 1,
  acroValues: {},
  overlays: [],
  selectedOverlayId: null,
  previewMode: "edit", // "edit" | "filled"
  filledPreviewPages: [],
  lastFilledBlob: null,
  lastFilledFilename: "filled_form.pdf",
  templates: [],
};

// ---------------- Tab navigation ----------------
const tabButtons = document.querySelectorAll(".tab-btn");
for (const btn of tabButtons) {
  btn.addEventListener("click", () => {
    const targetId = btn.dataset.tab;
    for (const other of tabButtons) {
      const active = other === btn;
      other.setAttribute("aria-selected", String(active));
    }
    for (const panel of document.querySelectorAll(".panel")) {
      panel.hidden = panel.id !== targetId;
    }
  });
}

// ---------------- Helpers ----------------
function setBanner(el, kind, messages) {
  el.textContent = "";
  const list = Array.isArray(messages) ? messages.filter(Boolean) : [messages].filter(Boolean);
  if (list.length === 0) {
    el.hidden = true;
    return;
  }
  el.className = `banner banner-${kind}`;
  if (list.length === 1) {
    el.textContent = list[0];
  } else {
    const ul = document.createElement("ul");
    ul.style.margin = "0";
    ul.style.paddingLeft = "1.2rem";
    for (const msg of list) {
      const li = document.createElement("li");
      li.textContent = msg;
      ul.appendChild(li);
    }
    el.appendChild(ul);
  }
  el.hidden = false;
}

function base64ToBlob(base64, mimeType) {
  const raw = atob(base64);
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i += 1) {
    bytes[i] = raw.charCodeAt(i);
  }
  return new Blob([bytes], { type: mimeType });
}

function triggerDownload(blob, filename) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function fileStem(filename) {
  const base = String(filename || "").trim();
  const dot = base.lastIndexOf(".");
  return dot > 0 ? base.slice(0, dot) : base;
}

function fileExtension(filename) {
  const base = String(filename || "").trim();
  const dot = base.lastIndexOf(".");
  return dot > 0 && dot < base.length - 1 ? base.slice(dot + 1).toLowerCase() : "";
}

function getSelectedTargetExtension() {
  const targetId = document.getElementById("target-format").value;
  const fmt = state.formats.find((f) => f.id === targetId);
  if (fmt && Array.isArray(fmt.extensions) && fmt.extensions.length > 0) {
    return String(fmt.extensions[0]).toLowerCase();
  }
  return targetId === "txt_docs" || targetId === "txt_raw" ? "txt" : targetId || "txt";
}

function resolveOutputFilename(customRaw, fallbackFilename, ext) {
  const sanitized = String(customRaw || "")
    .replace(/[<>:"/\\|?*\u0000-\u001f]+/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .replace(/^\.+|\.+$/g, "")
    .trim();

  if (!sanitized) {
    return fallbackFilename;
  }

  const cleanExt = String(ext || "")
    .replace(/^\.+/, "")
    .toLowerCase();
  if (!cleanExt) {
    return sanitized;
  }
  if (sanitized.toLowerCase().endsWith(`.${cleanExt}`)) {
    return sanitized;
  }
  return `${sanitized}.${cleanExt}`;
}

// ---------------- Format registry bootstrap ----------------
async function loadFormats() {
  const sourceSel = document.getElementById("source-format");
  const targetSel = document.getElementById("target-format");
  const statusEl = document.getElementById("server-status");

  try {
    const resp = await fetch("/api/formats");
    if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
    const data = await resp.json();
    state.formats = data.formats || [];

    sourceSel.textContent = "";
    const autoOpt = document.createElement("option");
    autoOpt.value = "";
    autoOpt.textContent = "Detección automática (magic bytes / extensión)";
    sourceSel.appendChild(autoOpt);

    targetSel.textContent = "";
    for (const fmt of state.formats) {
      if (fmt.can_read) {
        const opt = document.createElement("option");
        opt.value = fmt.id;
        opt.textContent = fmt.available
          ? `${fmt.label} (${fmt.id})`
          : `${fmt.label} (${fmt.id} — requiere ${fmt.requires_external_tool})`;
        opt.disabled = !fmt.available;
        sourceSel.appendChild(opt);
      }
      if (fmt.can_write) {
        const opt = document.createElement("option");
        opt.value = fmt.id;
        opt.textContent = fmt.available
          ? `${fmt.label} (${fmt.id})`
          : `${fmt.label} (${fmt.id} — requiere ${fmt.requires_external_tool})`;
        opt.disabled = !fmt.available;
        targetSel.appendChild(opt);
      }
    }

    if (targetSel.querySelector('option[value="txt_docs"]')) {
      targetSel.value = "txt_docs";
    }
    updateConversionOptionVisibility();
    statusEl.textContent = `${window.location.host} listo · ${state.formats.length} formatos registrados`;
  } catch (err) {
    statusEl.textContent = `Error consultando /api/formats: ${err.message}`;
  }
}

function updateConversionOptionVisibility() {
  const target = document.getElementById("target-format").value;
  document.getElementById("opts-txt-docs").hidden = target !== "txt_docs";
  document.getElementById("opts-typst-pdf").hidden = target !== "pdf";
  const extChip = document.getElementById("opt-output-ext");
  if (extChip) {
    extChip.textContent = `.${getSelectedTargetExtension()}`;
  }
}

document
  .getElementById("target-format")
  .addEventListener("change", updateConversionOptionVisibility);

// ---------------- Tab 1: Format Converter ----------------
const convertDrop = document.getElementById("convert-dropzone");
const convertFileInput = document.getElementById("convert-file-input");
const convertFilePill = document.getElementById("convert-file-pill");
const convertTextarea = document.getElementById("convert-text");

// Preserve tables, headings, lists, and KaTeX math when pasting from Google Docs / NotebookLM / Gemini.
convertTextarea.addEventListener("paste", (ev) => {
  const html = ev.clipboardData?.getData("text/html");
  if (!html) return;
  const converted = htmlClipboardToMarkdown(html);
  if (!converted) return;

  ev.preventDefault();
  const start = convertTextarea.selectionStart ?? convertTextarea.value.length;
  const end = convertTextarea.selectionEnd ?? start;
  const before = convertTextarea.value.slice(0, start);
  const after = convertTextarea.value.slice(end);
  convertTextarea.value = before + converted + after;
  const cursor = start + converted.length;
  convertTextarea.setSelectionRange(cursor, cursor);
});

function setConvertFile(file) {
  state.convertFile = file;
  const outputNameInput = document.getElementById("opt-output-name");
  if (file) {
    convertFilePill.textContent = `${file.name} (${(file.size / 1024).toFixed(1)} KB)`;
    convertFilePill.hidden = false;
    if (outputNameInput) {
      const stem = fileStem(file.name);
      outputNameInput.placeholder = stem
        ? `${stem} (vacío = usa este nombre)`
        : "Ej: apunte_unidad_4 (vacío = nombre automático)";
    }
  } else {
    convertFilePill.hidden = true;
    if (outputNameInput) {
      outputNameInput.placeholder = "Ej: apunte_unidad_4 (vacío = nombre automático)";
    }
  }
}

convertDrop.addEventListener("click", () => convertFileInput.click());
convertDrop.addEventListener("keydown", (ev) => {
  if (ev.key === "Enter" || ev.key === " ") {
    ev.preventDefault();
    convertFileInput.click();
  }
});
convertFileInput.addEventListener("change", () => {
  if (convertFileInput.files && convertFileInput.files[0]) {
    setConvertFile(convertFileInput.files[0]);
  }
});
convertDrop.addEventListener("dragover", (ev) => {
  ev.preventDefault();
  convertDrop.classList.add("is-dragover");
});
convertDrop.addEventListener("dragleave", () => convertDrop.classList.remove("is-dragover"));
convertDrop.addEventListener("drop", (ev) => {
  ev.preventDefault();
  convertDrop.classList.remove("is-dragover");
  if (ev.dataTransfer.files && ev.dataTransfer.files[0]) {
    setConvertFile(ev.dataTransfer.files[0]);
  }
});

document.getElementById("btn-convert").addEventListener("click", async () => {
  const errBanner = document.getElementById("convert-error");
  const warnBanner = document.getElementById("convert-warnings");
  const okBanner = document.getElementById("convert-ok");
  const previewEl = document.getElementById("convert-preview");
  const dlBtn = document.getElementById("btn-download-converted");

  setBanner(errBanner, "error", []);
  setBanner(warnBanner, "warn", []);
  setBanner(okBanner, "ok", []);

  const rawText = document.getElementById("convert-text").value;
  if (!state.convertFile && !rawText.trim()) {
    setBanner(errBanner, "error", "Subí un archivo o pegá texto para convertir.");
    return;
  }

  const form = new FormData();
  if (state.convertFile) {
    form.append("file", state.convertFile, state.convertFile.name);
  } else {
    form.append("text", rawText);
  }
  const sourceFmt = document.getElementById("source-format").value;
  if (sourceFmt) form.append("source_format", sourceFmt);
  form.append("target_format", document.getElementById("target-format").value);
  form.append("max_width", document.getElementById("opt-max-width").value || "80");
  form.append("link_style", document.getElementById("opt-link-style").value || "inline");
  form.append("line_ending", document.getElementById("opt-line-ending").value || "lf");
  form.append("profile", document.getElementById("opt-typst-profile").value || "clean-doc");
  form.append("ocr", document.getElementById("opt-ocr").checked ? "true" : "false");
  form.append("response_mode", "json");

  const btn = document.getElementById("btn-convert");
  btn.disabled = true;
  btn.textContent = "Convirtiendo…";

  try {
    const resp = await fetch("/api/convert", { method: "POST", body: form });
    const data = await resp.json();
    if (!resp.ok) {
      throw new Error(data.error?.message || `Error HTTP ${resp.status}`);
    }

    const blob = base64ToBlob(data.content_base64, data.mime_type);
    state.lastConvertedBlob = blob;
    state.lastConvertedFilename = data.filename || "converted.bin";
    state.lastConvertedExtension =
      fileExtension(state.lastConvertedFilename) || getSelectedTargetExtension();
    dlBtn.disabled = false;

    const downloadName = resolveOutputFilename(
      document.getElementById("opt-output-name")?.value,
      state.lastConvertedFilename,
      state.lastConvertedExtension
    );

    setBanner(
      okBanner,
      "ok",
      `Convertido ${data.source_format} → ${data.target_format} (${(blob.size / 1024).toFixed(1)} KB) · archivo: ${downloadName}`
    );
    if (data.warnings && data.warnings.length > 0) {
      setBanner(warnBanner, "warn", data.warnings);
    }

    if (typeof data.text_preview === "string") {
      previewEl.textContent = data.text_preview;
    } else {
      previewEl.textContent = `[Archivo binario listo: ${downloadName} (${data.mime_type}, ${blob.size} bytes). Usá "Descargar resultado" para guardarlo.]`;
    }
  } catch (err) {
    setBanner(errBanner, "error", err.message);
  } finally {
    btn.disabled = false;
    btn.textContent = "Convertir";
  }
});

document.getElementById("btn-download-converted").addEventListener("click", () => {
  if (state.lastConvertedBlob) {
    const filename = resolveOutputFilename(
      document.getElementById("opt-output-name")?.value,
      state.lastConvertedFilename,
      state.lastConvertedExtension
    );
    triggerDownload(state.lastConvertedBlob, filename);
  }
});

// ---------------- Tab 2: Exact In-Place PDF Form Filler ----------------
const pdfDrop = document.getElementById("pdf-dropzone");
const pdfInput = document.getElementById("pdf-file-input");

pdfDrop.addEventListener("click", () => pdfInput.click());
pdfDrop.addEventListener("keydown", (ev) => {
  if (ev.key === "Enter" || ev.key === " ") {
    ev.preventDefault();
    pdfInput.click();
  }
});
pdfDrop.addEventListener("dragover", (ev) => {
  ev.preventDefault();
  pdfDrop.classList.add("is-dragover");
});
pdfDrop.addEventListener("dragleave", () => pdfDrop.classList.remove("is-dragover"));
pdfDrop.addEventListener("drop", (ev) => {
  ev.preventDefault();
  pdfDrop.classList.remove("is-dragover");
  if (ev.dataTransfer.files && ev.dataTransfer.files[0]) {
    inspectUploadedPdf(ev.dataTransfer.files[0]);
  }
});
pdfInput.addEventListener("change", () => {
  if (pdfInput.files && pdfInput.files[0]) {
    inspectUploadedPdf(pdfInput.files[0]);
  }
});

async function inspectUploadedPdf(file) {
  const errEl = document.getElementById("pdf-error");
  const warnEl = document.getElementById("pdf-warnings");
  const okEl = document.getElementById("pdf-ok");
  setBanner(errEl, "error", []);
  setBanner(warnEl, "warn", []);
  setBanner(okEl, "ok", []);

  state.pdfFile = file;
  state.previewMode = "edit";
  state.filledPreviewPages = [];
  state.lastFilledBlob = null;
  document.getElementById("btn-download-filled").disabled = true;
  const pdfOutInput = document.getElementById("pdf-output-name");
  if (pdfOutInput) {
    const stem = fileStem(file.name);
    pdfOutInput.placeholder = stem
      ? `${stem}_filled (vacío = usa este nombre)`
      : "Ej: formulario_completado (vacío = nombre automático)";
  }

  const form = new FormData();
  form.append("file", file, file.name);
  form.append("preview_width", "1000");

  try {
    const resp = await fetch("/api/pdf-forms/inspect", { method: "POST", body: form });
    const data = await resp.json();
    if (!resp.ok) {
      throw new Error(data.error?.message || `Error HTTP ${resp.status}`);
    }

    state.pdfInspect = data;
    state.currentPage = 1;
    state.acroValues = {};
    for (const f of data.fields || []) {
      state.acroValues[f.name] = f.value || "";
    }
    state.overlays = [];
    state.selectedOverlayId = null;

    document.getElementById("pdf-mode-badge").textContent = data.has_acroform
      ? `AcroForm (${data.fields.length} campos)`
      : "PDF plano (overlay exacto)";
    document.getElementById("pdf-hash-badge").textContent = `hash ${data.doc_hash}`;
    document.getElementById("btn-preview-filled").disabled = false;
    document.getElementById("btn-save-template").disabled = false;

    if (data.warnings && data.warnings.length > 0) {
      setBanner(warnEl, "warn", data.warnings);
    }

    // Auto-apply a saved template matching this document hash if one exists.
    const matchingTpl = state.templates.find((t) => t.doc_hash === data.doc_hash);
    if (matchingTpl) {
      state.overlays = structuredClone(matchingTpl.fields || []);
      setBanner(okEl, "ok", `Plantilla "${matchingTpl.name}" cargada automáticamente por hash.`);
    }

    renderAcroFormSidebar();
    renderOverlayList();
    renderPdfStage();
  } catch (err) {
    setBanner(errEl, "error", err.message);
  }
}

function renderAcroFormSidebar() {
  const section = document.getElementById("acro-fields-section");
  const container = document.getElementById("acro-fields-list");
  container.textContent = "";

  const fields = state.pdfInspect?.fields || [];
  section.hidden = fields.length === 0;

  for (const field of fields) {
    const group = document.createElement("div");
    group.className = "field-group";

    if (field.field_type === "checkbox") {
      const label = document.createElement("label");
      label.className = "inline-check";
      const input = document.createElement("input");
      input.type = "checkbox";
      input.checked = state.acroValues[field.name] === "true";
      input.addEventListener("change", () => {
        state.acroValues[field.name] = input.checked ? "true" : "false";
      });
      const span = document.createElement("span");
      span.textContent = `${field.name} (pág. ${field.page})`;
      label.append(input, span);
      group.appendChild(label);
    } else if (field.field_type === "dropdown" && field.options.length > 0) {
      const label = document.createElement("label");
      label.textContent = `${field.name} (pág. ${field.page})`;
      const select = document.createElement("select");
      for (const optVal of field.options) {
        const opt = document.createElement("option");
        opt.value = optVal;
        opt.textContent = optVal;
        select.appendChild(opt);
      }
      select.value = state.acroValues[field.name] || field.options[0];
      select.addEventListener("change", () => {
        state.acroValues[field.name] = select.value;
      });
      group.append(label, select);
    } else {
      const label = document.createElement("label");
      label.textContent = `${field.name} (pág. ${field.page})`;
      const input = document.createElement("input");
      input.type = "text";
      input.value = state.acroValues[field.name] || "";
      input.disabled = Boolean(field.read_only);
      input.addEventListener("input", () => {
        state.acroValues[field.name] = input.value;
      });
      group.append(label, input);
    }
    container.appendChild(group);
  }
}

function renderPdfStage() {
  const stage = document.getElementById("pdf-stage");
  const pageLabel = document.getElementById("pdf-page-label");
  const prevBtn = document.getElementById("btn-prev-page");
  const nextBtn = document.getElementById("btn-next-page");
  const modeToggle = document.getElementById("btn-toggle-preview-mode");

  stage.textContent = "";
  const pages =
    state.previewMode === "filled" && state.filledPreviewPages.length > 0
      ? state.filledPreviewPages
      : state.pdfInspect?.pages || [];

  if (pages.length === 0) {
    const empty = document.createElement("p");
    empty.className = "muted";
    empty.textContent = "Subí un PDF para ver sus páginas y posicionar campos con exactitud.";
    stage.appendChild(empty);
    pageLabel.textContent = "Sin documento";
    prevBtn.disabled = true;
    nextBtn.disabled = true;
    modeToggle.hidden = true;
    return;
  }

  state.currentPage = Math.min(Math.max(1, state.currentPage), pages.length);
  const pageData = pages[state.currentPage - 1];
  pageLabel.textContent = `Página ${state.currentPage} / ${pages.length} (${Math.round(
    pageData.width_pt
  )}×${Math.round(pageData.height_pt)} pt)`;
  prevBtn.disabled = state.currentPage <= 1;
  nextBtn.disabled = state.currentPage >= pages.length;

  modeToggle.hidden = state.filledPreviewPages.length === 0;
  modeToggle.textContent =
    state.previewMode === "filled" ? "Volver a edición" : "Ver resultado renderizado";

  const container = document.createElement("div");
  container.className = "pdf-page-container";

  const img = document.createElement("img");
  img.className = "pdf-page-img";
  img.alt = `Vista previa página ${state.currentPage}`;
  img.src = `data:image/png;base64,${pageData.preview_png_base64}`;
  container.appendChild(img);

  if (state.previewMode === "edit") {
    // Highlight existing AcroForm rects on this page.
    for (const f of state.pdfInspect.fields || []) {
      if (f.page !== state.currentPage) continue;
      const box = document.createElement("div");
      box.className = "acro-highlight";
      box.style.left = `${f.rect_norm[0] * 100}%`;
      box.style.top = `${f.rect_norm[1] * 100}%`;
      box.style.width = `${f.rect_norm[2] * 100}%`;
      box.style.height = `${f.rect_norm[3] * 100}%`;
      box.title = `AcroForm: ${f.name}`;
      container.appendChild(box);
    }

    // Render placed overlay fields anchored at exact normalized coordinates.
    for (const ov of state.overlays) {
      if (ov.page !== state.currentPage) continue;
      const pin = document.createElement("button");
      pin.type = "button";
      pin.className =
        "overlay-pin" + (ov.id === state.selectedOverlayId ? " is-selected" : "");
      pin.style.left = `${ov.norm_x * 100}%`;
      pin.style.top = `${ov.norm_y * 100}%`;
      pin.style.fontSize = `${Math.max(10, ov.font_size)}px`;
      pin.textContent =
        ov.kind === "check" ? "✓" : ov.kind === "cross" ? "✗" : ov.text || "[Texto]";
      pin.addEventListener("click", (ev) => {
        ev.stopPropagation();
        state.selectedOverlayId = ov.id;
        renderOverlayList();
        renderPdfStage();
      });
      container.appendChild(pin);
    }

    // Click anywhere on the page image to place a new overlay field at exact normalized coords.
    img.addEventListener("click", (ev) => {
      const coords = clickToNormalizedCoords(ev, img);
      const kind = document.getElementById("new-overlay-kind").value || "text";
      const fontSize = Number(document.getElementById("new-overlay-size").value) || 11;
      const defaultText =
        kind === "text"
          ? document.getElementById("new-overlay-text").value || "Texto"
          : "";
      const id = `ov_${Date.now()}_${Math.floor(Math.random() * 1000)}`;
      state.overlays.push({
        id,
        label: `Campo ${state.overlays.length + 1}`,
        page: state.currentPage,
        kind,
        text: defaultText,
        norm_x: coords.norm_x,
        norm_y: coords.norm_y,
        font_size: fontSize,
        color_hex: "#111827",
      });
      state.selectedOverlayId = id;
      renderOverlayList();
      renderPdfStage();
    });
  }

  stage.appendChild(container);
}

function renderOverlayList() {
  const list = document.getElementById("overlay-fields-list");
  list.textContent = "";

  if (state.overlays.length === 0) {
    const empty = document.createElement("p");
    empty.className = "muted";
    empty.textContent =
      "Hacé clic sobre la página del PDF para ubicar texto, tildes (✓) o cruces (✗).";
    list.appendChild(empty);
    return;
  }

  const pages = state.pdfInspect?.pages || [];

  for (const ov of state.overlays) {
    const pageInfo = pages[ov.page - 1] || { width_pt: 595, height_pt: 842 };
    const card = document.createElement("div");
    card.className =
      "overlay-item" + (ov.id === state.selectedOverlayId ? " is-selected" : "");

    const head = document.createElement("div");
    head.className = "overlay-item-head";
    const title = document.createElement("span");
    const xPt = (ov.norm_x * pageInfo.width_pt).toFixed(1);
    const yPt = ((1 - ov.norm_y) * pageInfo.height_pt).toFixed(1);
    title.textContent = `Pág. ${ov.page} · (${xPt}, ${yPt}) pt · ${ov.kind}`;

    const delBtn = document.createElement("button");
    delBtn.type = "button";
    delBtn.className = "btn btn-sm";
    delBtn.textContent = "Quitar";
    delBtn.addEventListener("click", () => {
      state.overlays = state.overlays.filter((item) => item.id !== ov.id);
      if (state.selectedOverlayId === ov.id) state.selectedOverlayId = null;
      renderOverlayList();
      renderPdfStage();
    });
    head.append(title, delBtn);
    card.appendChild(head);

    if (ov.kind === "text") {
      const txtInput = document.createElement("input");
      txtInput.type = "text";
      txtInput.value = ov.text;
      txtInput.setAttribute("aria-label", "Valor del campo");
      txtInput.addEventListener("focus", () => {
        state.selectedOverlayId = ov.id;
      });
      txtInput.addEventListener("input", () => {
        ov.text = txtInput.value;
        renderPdfStage();
      });
      card.appendChild(txtInput);
    }

    const nudgeBar = document.createElement("div");
    nudgeBar.className = "nudge-bar";
    const nudges = [
      ["←1pt", -1, 0],
      ["→1pt", 1, 0],
      ["↑1pt", 0, -1],
      ["↓1pt", 0, 1],
    ];
    for (const [label, dx, dy] of nudges) {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "btn btn-sm";
      b.textContent = label;
      b.addEventListener("click", () => {
        const next = nudgeNormalizedByPoints(ov, dx, dy, pageInfo.width_pt, pageInfo.height_pt);
        ov.norm_x = next.norm_x;
        ov.norm_y = next.norm_y;
        state.selectedOverlayId = ov.id;
        renderOverlayList();
        renderPdfStage();
      });
      nudgeBar.appendChild(b);
    }

    const sizeInput = document.createElement("input");
    sizeInput.type = "number";
    sizeInput.min = "6";
    sizeInput.max = "48";
    sizeInput.step = "0.5";
    sizeInput.value = String(ov.font_size);
    sizeInput.style.width = "70px";
    sizeInput.title = "Tamaño de fuente (pt)";
    sizeInput.addEventListener("change", () => {
      ov.font_size = Number(sizeInput.value) || 11;
      renderPdfStage();
    });
    nudgeBar.appendChild(sizeInput);

    card.appendChild(nudgeBar);
    list.appendChild(card);
  }
}

document.getElementById("btn-prev-page").addEventListener("click", () => {
  state.currentPage = Math.max(1, state.currentPage - 1);
  renderPdfStage();
});
document.getElementById("btn-next-page").addEventListener("click", () => {
  state.currentPage += 1;
  renderPdfStage();
});
document.getElementById("btn-toggle-preview-mode").addEventListener("click", () => {
  state.previewMode = state.previewMode === "filled" ? "edit" : "filled";
  renderPdfStage();
});

document.getElementById("btn-preview-filled").addEventListener("click", async () => {
  if (!state.pdfFile) return;
  const errEl = document.getElementById("pdf-error");
  const warnEl = document.getElementById("pdf-warnings");
  const okEl = document.getElementById("pdf-ok");
  setBanner(errEl, "error", []);
  setBanner(warnEl, "warn", []);
  setBanner(okEl, "ok", []);

  const payload = {
    acro_values: state.acroValues,
    overlays: state.overlays,
    flatten: document.getElementById("opt-flatten").checked,
  };

  const form = new FormData();
  form.append("file", state.pdfFile, state.pdfFile.name);
  form.append("payload", JSON.stringify(payload));
  form.append("response_mode", "preview");
  form.append("preview_width", "1000");

  const btn = document.getElementById("btn-preview-filled");
  btn.disabled = true;
  btn.textContent = "Renderizando vista previa…";

  try {
    const resp = await fetch("/api/pdf-forms/fill", { method: "POST", body: form });
    const data = await resp.json();
    if (!resp.ok) {
      throw new Error(data.error?.message || `Error HTTP ${resp.status}`);
    }
    state.filledPreviewPages = data.pages || [];
    state.lastFilledBlob = base64ToBlob(data.pdf_base64, "application/pdf");
    state.lastFilledFilename = data.filename || "filled_form.pdf";
    state.previewMode = "filled";

    document.getElementById("btn-download-filled").disabled = false;
    setBanner(
      okEl,
      "ok",
      `PDF completado in-place (AcroForm: ${data.acro_fields_updated}, Overlays: ${data.overlays_stamped}). Revisá la vista previa antes de descargar.`
    );
    if (data.warnings && data.warnings.length > 0) {
      setBanner(warnEl, "warn", data.warnings);
    }
    renderPdfStage();
  } catch (err) {
    setBanner(errEl, "error", err.message);
  } finally {
    btn.disabled = false;
    btn.textContent = "Previsualizar PDF completado";
  }
});

document.getElementById("btn-download-filled").addEventListener("click", () => {
  if (state.lastFilledBlob) {
    const filename = resolveOutputFilename(
      document.getElementById("pdf-output-name")?.value,
      state.lastFilledFilename,
      "pdf"
    );
    triggerDownload(state.lastFilledBlob, filename);
  }
});

// ---------------- Templates (JSON coordinate maps) ----------------
async function loadTemplates() {
  const select = document.getElementById("template-select");
  try {
    const resp = await fetch("/api/pdf-forms/templates");
    if (!resp.ok) return;
    const data = await resp.json();
    state.templates = data.templates || [];
    select.textContent = "";
    const blank = document.createElement("option");
    blank.value = "";
    blank.textContent =
      state.templates.length > 0
        ? "Seleccionar plantilla guardada…"
        : "Sin plantillas guardadas";
    select.appendChild(blank);

    for (const tpl of state.templates) {
      const opt = document.createElement("option");
      opt.value = tpl.id;
      opt.textContent = `${tpl.name} (${(tpl.fields || []).length} campos)`;
      select.appendChild(opt);
    }
  } catch {
    // Non-blocking template refresh failure.
  }
}

document.getElementById("btn-save-template").addEventListener("click", async () => {
  const errEl = document.getElementById("pdf-error");
  const okEl = document.getElementById("pdf-ok");
  setBanner(errEl, "error", []);

  const nameInput = document.getElementById("template-name");
  const rawName = (nameInput.value || "").trim();
  if (!rawName) {
    setBanner(errEl, "error", "Ingresá un nombre para guardar la plantilla.");
    return;
  }
  const safeId = rawName
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "_")
    .replace(/^_+|_+$/g, "") || `tpl_${Date.now()}`;

  const body = {
    id: safeId,
    name: rawName,
    doc_hash: state.pdfInspect?.doc_hash || null,
    fields: state.overlays,
  };

  try {
    const resp = await fetch("/api/pdf-forms/templates", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    const data = await resp.json();
    if (!resp.ok) throw new Error(data.error?.message || `HTTP ${resp.status}`);
    setBanner(okEl, "ok", `Plantilla "${data.name}" guardada (${data.id}.json).`);
    nameInput.value = "";
    await loadTemplates();
  } catch (err) {
    setBanner(errEl, "error", err.message);
  }
});

document.getElementById("btn-load-template").addEventListener("click", () => {
  const id = document.getElementById("template-select").value;
  const tpl = state.templates.find((t) => t.id === id);
  if (!tpl) return;
  state.overlays = structuredClone(tpl.fields || []);
  state.previewMode = "edit";
  renderOverlayList();
  renderPdfStage();
});

// Boot
loadFormats();
loadTemplates();

