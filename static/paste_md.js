/**
 * Safely converts rich clipboard HTML (e.g. copied from Google Docs, NotebookLM,
 * Gemini, Word, or web tables) into clean GFM Markdown using an inert DOMParser
 * document. Returns null if the HTML has no rich table/heading/list structure so
 * normal plain-text paste runs untouched.
 */
export function htmlClipboardToMarkdown(html) {
  if (!html || typeof html !== "string") return null;
  const doc = new DOMParser().parseFromString(html, "text/html");
  const body = doc.body;
  if (!body) return null;

  // Only intercept paste when there is genuine table/heading/list structure worth preserving.
  const hasRichStructure = Boolean(body.querySelector("table, h1, h2, h3, h4, ul, ol"));
  if (!hasRichStructure) return null;

  const blocks = [];
  collectBlocks(body, blocks, 0);
  const result = blocks
    .map((b) => b.trimEnd())
    .filter((b) => b.trim().length > 0)
    .join("\n\n");

  return result.length > 0 ? result : null;
}

function isGoogleDocsDummyBold(el) {
  const id = el.getAttribute("id") || "";
  const style = (el.getAttribute("style") || "").toLowerCase();
  return id.startsWith("docs-internal-guid") || style.includes("font-weight:normal") || style.includes("font-weight: normal");
}

function collectBlocks(parent, out, listDepth) {
  let inlineBuf = "";

  const flushInline = () => {
    const cleaned = normalizeMarkdownEmphasis(collapseSpaces(inlineBuf)).trim();
    inlineBuf = "";
    if (cleaned) out.push(cleaned);
  };

  for (const node of parent.childNodes) {
    if (node.nodeType === Node.TEXT_NODE) {
      inlineBuf += node.nodeValue || "";
      continue;
    }
    if (node.nodeType !== Node.ELEMENT_NODE) continue;

    const tag = node.tagName.toLowerCase();
    if (tag === "script" || tag === "style" || tag === "meta" || tag === "link") {
      continue;
    }
    // Skip KaTeX visual duplicate layer when semantic MathML annotation is present.
    if (node.classList && node.classList.contains("katex-html")) {
      continue;
    }

    // Unwrap Google Docs root `<b id="docs-internal-guid-..." style="font-weight:normal">`.
    if (tag === "b" && isGoogleDocsDummyBold(node)) {
      flushInline();
      collectBlocks(node, out, listDepth);
      continue;
    }

    if (tag === "table") {
      flushInline();
      const mdTable = renderTable(node);
      if (mdTable) out.push(mdTable);
      continue;
    }

    if (/^h[1-6]$/.test(tag)) {
      flushInline();
      const lvl = Number(tag[1]);
      const text = normalizeMarkdownEmphasis(
        collapseSpaces(renderInlines(node, { bold: false, italic: false }))
      ).trim();
      if (text) out.push(`${"#".repeat(lvl)} ${text}`);
      continue;
    }

    if (tag === "ul" || tag === "ol") {
      flushInline();
      const listText = renderList(node, tag === "ol", listDepth);
      if (listText) out.push(listText);
      continue;
    }

    if (tag === "pre") {
      flushInline();
      const code = (node.textContent || "").replace(/\n$/, "");
      const fence = code.includes("```") ? "````" : "```";
      out.push(`${fence}\n${code}\n${fence}`);
      continue;
    }

    if (tag === "blockquote") {
      flushInline();
      const inner = [];
      collectBlocks(node, inner, 0);
      if (inner.length > 0) {
        out.push(
          inner
            .join("\n\n")
            .split("\n")
            .map((l) => (l ? `> ${l}` : ">"))
            .join("\n")
        );
      }
      continue;
    }

    if (tag === "hr") {
      flushInline();
      out.push("---");
      continue;
    }

    if (tag === "p") {
      flushInline();
      const text = normalizeMarkdownEmphasis(
        collapseSpaces(renderInlines(node, { bold: false, italic: false }))
      ).trim();
      if (text) out.push(text);
      continue;
    }

    if (
      tag === "div" ||
      tag === "section" ||
      tag === "article" ||
      tag === "main" ||
      tag === "header" ||
      tag === "footer"
    ) {
      // KaTeX display block container.
      const texAnn = node.classList?.contains("katex-display")
        ? node.querySelector('annotation[encoding="application/x-tex"]')
        : null;
      if (texAnn && texAnn.textContent) {
        flushInline();
        out.push(`$$\n${texAnn.textContent.trim()}\n$$`);
        continue;
      }
      flushInline();
      collectBlocks(node, out, listDepth);
      continue;
    }

    inlineBuf += renderInlineNode(node, { bold: false, italic: false });
  }

  flushInline();
}

function renderList(listEl, ordered, depth) {
  const lines = [];
  const indent = "  ".repeat(depth);
  let idx = Number(listEl.getAttribute("start")) || 1;

  for (const child of listEl.children) {
    if (child.tagName.toLowerCase() !== "li") continue;
    const prefix = ordered ? `${idx}. ` : "- ";
    idx += 1;

    const itemBlocks = [];
    collectBlocks(child, itemBlocks, depth + 1);
    if (itemBlocks.length === 0) continue;

    lines.push(`${indent}${prefix}${itemBlocks[0]}`);
    for (let k = 1; k < itemBlocks.length; k += 1) {
      const sub = itemBlocks[k];
      if (sub.startsWith(`${indent}  - `) || /^\s+\d+\.\s/.test(sub)) {
        lines.push(sub);
      } else {
        lines.push(`${indent}  ${sub}`);
      }
    }
  }
  return lines.join("\n");
}

function renderTable(tableEl) {
  const rows = [];
  for (const tr of tableEl.querySelectorAll("tr")) {
    // Only take rows belonging directly to this table (avoid nested tables duplicating cells).
    if (tr.closest("table") !== tableEl) continue;
    const cells = [];
    for (const cell of tr.children) {
      const name = cell.tagName.toLowerCase();
      if (name !== "td" && name !== "th") continue;
      const cellText = normalizeMarkdownEmphasis(
        collapseSpaces(renderInlines(cell, { bold: false, italic: false }))
      )
        .trim()
        .replace(/\|/g, "\\|");
      cells.push(cellText);
    }
    if (cells.length > 0) rows.push(cells);
  }
  if (rows.length === 0) return "";

  const colCount = Math.max(...rows.map((r) => r.length));
  const lines = [];
  rows.forEach((row, rIdx) => {
    const padded = [];
    for (let c = 0; c < colCount; c += 1) {
      padded.push(row[c] || "");
    }
    lines.push(`| ${padded.join(" | ")} |`);
    if (rIdx === 0) {
      lines.push(`| ${Array(colCount).fill("---").join(" | ")} |`);
    }
  });
  return lines.join("\n");
}

function renderInlines(parent, ctx = { bold: false, italic: false }) {
  let out = "";
  for (const node of parent.childNodes) {
    if (node.nodeType === Node.TEXT_NODE) {
      out += node.nodeValue || "";
    } else if (node.nodeType === Node.ELEMENT_NODE) {
      out += renderInlineNode(node, ctx);
    }
  }
  return out;
}

function wrapEmphasis(raw, marker) {
  const m = raw.match(/^(\s*)([\s\S]*?)(\s*)$/);
  if (!m) return raw;
  const [, lead, core, trail] = m;
  const trimmed = collapseSpaces(core).trim();
  if (!trimmed) return lead || trail ? " " : "";
  return `${lead}${marker}${trimmed}${marker}${trail}`;
}

function normalizeMarkdownEmphasis(str) {
  let prev = "";
  let cur = str;
  // Fuse adjacent bold segments (`**foo** **bar**` -> `**foo bar**`, `**foo****bar**` -> `**foobar**`)
  // so multi-span HTML bold from Google Docs / NotebookLM never emits broken `****` delimiters.
  while (cur !== prev) {
    prev = cur;
    cur = cur.replace(/\*\*\*\*/g, "").replace(/\*\*(\s+)\*\*/g, "$1");
  }
  return cur;
}

function hasCssBold(el) {
  const style = (el.getAttribute("style") || "").toLowerCase();
  return /font-weight\s*:\s*(bold|[6-9]00)\b/.test(style);
}

function hasCssItalic(el) {
  const style = (el.getAttribute("style") || "").toLowerCase();
  return /font-style\s*:\s*italic\b/.test(style);
}

function renderInlineNode(el, ctx = { bold: false, italic: false }) {
  const tag = el.tagName.toLowerCase();
  if (tag === "script" || tag === "style") return "";
  if (el.classList && el.classList.contains("katex-html")) return "";

  // Extract raw LaTeX from KaTeX / MathJax MathML annotations when available.
  if (tag === "math" || (el.classList && el.classList.contains("katex"))) {
    const ann = el.querySelector('annotation[encoding="application/x-tex"]');
    if (ann && ann.textContent) {
      return `$${ann.textContent.trim()}$`;
    }
  }

  if (tag === "br") return " ";
  if (tag === "code") return `\`${el.textContent || ""}\``;
  if (tag === "sub") {
    const t = collapseSpaces(renderInlines(el, ctx)).trim();
    return t ? `_{${t}}` : "";
  }
  if (tag === "sup") {
    const t = collapseSpaces(renderInlines(el, ctx)).trim();
    return t ? `^{${t}}` : "";
  }

  const wantsBold =
    !ctx.bold &&
    (((tag === "strong" || tag === "b") && !isGoogleDocsDummyBold(el)) ||
      (tag === "span" && hasCssBold(el)));
  const wantsItalic =
    !ctx.italic && (tag === "em" || tag === "i" || (tag === "span" && hasCssItalic(el)));

  if (wantsBold || wantsItalic) {
    const nextCtx = {
      bold: ctx.bold || wantsBold,
      italic: ctx.italic || wantsItalic,
    };
    let inner = renderInlines(el, nextCtx);
    if (wantsItalic) inner = wrapEmphasis(inner, "*");
    if (wantsBold) inner = wrapEmphasis(inner, "**");
    return inner;
  }

  if (tag === "a") {
    const href = (el.getAttribute("href") || "").trim();
    const label = collapseSpaces(renderInlines(el, ctx)).trim();
    if (href && /^https?:\/\//i.test(href) && label) {
      return `[${label}](${href})`;
    }
    return label;
  }
  if (tag === "p" || tag === "div") {
    const inner = renderInlines(el, ctx);
    return inner ? `${inner} ` : "";
  }
  return renderInlines(el, ctx);
}

function collapseSpaces(str) {
  return str.replace(/\u00a0/g, " ").replace(/[ \t\r\n]+/g, " ");
}

