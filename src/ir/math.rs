use crate::ir::Inline;
use crate::writers::html::escape_html_text;

/// Normalizes common LaTeX math delimiters in Markdown (`\[...\]`, `\(...\)`,
/// `\begin{equation|align|aligned|gather}...\end{...}`, and tight multi-line `$$...$$`)
/// into standard `$...$` / `$$...$$` syntax recognized deterministically by `pulldown-cmark`,
/// while strictly leaving fenced code blocks and inline code spans untouched.
pub fn preprocess_markdown_math(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 32);
    let lines: Vec<&str> = input.split('\n').collect();
    let mut i = 0usize;
    let mut active_fence: Option<(char, usize)> = None;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        // Track fenced code blocks (` ``` ` / ` ~~~ `) so code literals are never altered.
        if let Some((fch, flen)) = active_fence {
            out.push_str(line);
            if i + 1 < lines.len() {
                out.push('\n');
            }
            let run = trimmed.chars().take_while(|&c| c == fch).count();
            if run >= flen && trimmed.chars().all(|c| c == fch) {
                active_fence = None;
            }
            i += 1;
            continue;
        }
        if let Some((fch, flen)) = detect_code_fence_open(trimmed) {
            active_fence = Some((fch, flen));
            out.push_str(line);
            if i + 1 < lines.len() {
                out.push('\n');
            }
            i += 1;
            continue;
        }

        // Multi-line `\[` ... `\]` display math block.
        if trimmed == r"\[" {
            let mut body = Vec::new();
            let mut j = i + 1;
            let mut closed = false;
            while j < lines.len() {
                if lines[j].trim() == r"\]" {
                    closed = true;
                    break;
                }
                body.push(lines[j]);
                j += 1;
            }
            if closed {
                emit_display_math_block(&mut out, &body.join("\n"));
                i = j + 1;
                continue;
            }
        }

        // Single-line `\[ ... \]` display math block.
        if let Some(rest) = trimmed.strip_prefix(r"\[")
            && let Some(inner) = rest.strip_suffix(r"\]")
        {
            emit_display_math_block(&mut out, inner);
            i += 1;
            continue;
        }

        // Multi-line `$$` ... `$$` display math block (even without surrounding blank lines).
        if trimmed == "$$" {
            let mut body = Vec::new();
            let mut j = i + 1;
            let mut closed = false;
            while j < lines.len() {
                if lines[j].trim() == "$$" {
                    closed = true;
                    break;
                }
                body.push(lines[j]);
                j += 1;
            }
            if closed {
                emit_display_math_block(&mut out, &body.join("\n"));
                i = j + 1;
                continue;
            }
        }

        // Single-line `$$ ... $$` display math block without surrounding blank lines.
        if trimmed.len() > 4
            && let Some(rest) = trimmed.strip_prefix("$$")
            && let Some(inner) = rest.strip_suffix("$$")
            && !inner.contains("$$")
        {
            emit_display_math_block(&mut out, inner);
            i += 1;
            continue;
        }

        // Standalone `\begin{equation|align|gather|multline}` environment.
        if let Some(env_name) = detect_math_env_open(trimmed) {
            let close_tag = format!(r"\end{{{env_name}}}");
            let mut body = vec![line];
            let mut j = i + 1;
            let mut closed = trimmed.contains(&close_tag);
            while !closed && j < lines.len() {
                body.push(lines[j]);
                if lines[j].contains(&close_tag) {
                    closed = true;
                    break;
                }
                j += 1;
            }
            if closed {
                emit_display_math_block(&mut out, &body.join("\n"));
                i = if trimmed.contains(&close_tag) { i + 1 } else { j + 1 };
                continue;
            }
        }

        // Standalone bare LaTeX equation line (e.g. copy-pasted without `$$` delimiters)
        // containing unambiguous LaTeX math commands and math structure.
        if is_bare_latex_math_line(trimmed) {
            emit_display_math_block(&mut out, trimmed);
            i += 1;
            continue;
        }

        // Convert inline `\(...\)` and inline `\[...\]` outside backtick spans.
        out.push_str(&replace_inline_latex_delimiters(line));
        if i + 1 < lines.len() {
            out.push('\n');
        }
        i += 1;
    }

    out
}

fn emit_display_math_block(out: &mut String, inner: &str) {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str("$$\n");
    out.push_str(trimmed);
    out.push_str("\n$$\n\n");
}

fn detect_code_fence_open(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count >= 3 {
        Some((first, count))
    } else {
        None
    }
}

fn is_bare_latex_math_line(trimmed: &str) -> bool {
    if trimmed.len() < 5
        || trimmed.contains('$')
        || trimmed.contains('`')
        || trimmed.contains("://")
        || trimmed.contains("**")
        || trimmed.contains("__")
        || trimmed.starts_with(['#', '-', '*', '>', '|', '+'])
    {
        return false;
    }

    // Reject ordered list items (`1. ...`, `2) ...`, `10. ...`).
    let digit_prefix = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if digit_prefix > 0
        && let Some(rest) = trimmed.get(digit_prefix..)
        && (rest.starts_with(". ") || rest.starts_with(") "))
    {
        return false;
    }

    // Reject prose sentences ending in terminal punctuation or containing explanatory colons.
    if trimmed.ends_with(['.', ':', ';', '?', '!'])
        && !trimmed.ends_with(r"\dots")
        && !trimmed.ends_with(r"\ldots")
        && !trimmed.ends_with(r"\cdots")
    {
        return false;
    }
    if trimmed.contains(": ") {
        return false;
    }

    const UNAMBIGUOUS_CMDS: &[&str] = &[
        r"\times",
        r"\qquad",
        r"\quad",
        r"\frac{",
        r"\dfrac{",
        r"\tfrac{",
        r"\sqrt{",
        r"\sqrt[",
        r"\cdot",
        r"\pm",
        r"\neq",
        r"\leq",
        r"\geq",
        r"\approx",
        r"\equiv",
        r"\propto",
        r"\Rightarrow",
        r"\Leftrightarrow",
        r"\sum",
        r"\prod",
        r"\int",
        r"\partial",
        r"\infty",
        r"\Omega",
        r"\Phi",
        r"\Delta",
        r"\alpha",
        r"\beta",
        r"\gamma",
        r"\theta",
        r"\lambda",
        r"\mu",
        r"\pi",
        r"\sigma",
        r"\omega",
    ];
    let has_math_cmd = UNAMBIGUOUS_CMDS.iter().any(|cmd| trimmed.contains(cmd));
    let has_math_op = trimmed.contains(['=', '_', '^', '{', '+', '/']);
    if !has_math_cmd || !has_math_op {
        return false;
    }

    // Count human prose words (3+ alphabetic chars after stripping outer punctuation,
    // excluding LaTeX commands). Standalone display equations never contain full sentences.
    let mut prose_words = 0usize;
    for token in trimmed.split_whitespace() {
        if token.starts_with('\\') {
            continue;
        }
        let cleaned = token.trim_matches(|c: char| !c.is_alphanumeric());
        if cleaned.chars().count() >= 3 && cleaned.chars().all(char::is_alphabetic) {
            prose_words += 1;
        }
    }

    prose_words <= 2
}

fn detect_math_env_open(trimmed: &str) -> Option<&'static str> {
    for env in [
        "equation",
        "equation*",
        "align",
        "align*",
        "aligned",
        "gather",
        "gather*",
        "multline",
        "multline*",
    ] {
        let prefix = format!(r"\begin{{{env}}}");
        if trimmed.starts_with(&prefix) {
            return Some(env);
        }
    }
    None
}

/// Replaces `\(...\)` with `$...$` and inline `\[...\]` with `$$...$$`, skipping backtick code spans.
fn replace_inline_latex_delimiters(line: &str) -> String {
    if !line.contains(r"\(") && !line.contains(r"\[") {
        return line.to_string();
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    let mut in_code_ticks = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let run = i - start;
            out.push_str(&line[start..i]);
            if in_code_ticks == 0 {
                in_code_ticks = run;
            } else if in_code_ticks == run {
                in_code_ticks = 0;
            }
            continue;
        }

        if in_code_ticks == 0 && bytes[i] == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'('
                && let Some(end_rel) = line[i + 2..].find(r"\)")
            {
                let inner = line[i + 2..i + 2 + end_rel].trim();
                out.push('$');
                out.push_str(inner);
                out.push('$');
                i = i + 2 + end_rel + 2;
                continue;
            }
            if bytes[i + 1] == b'['
                && let Some(end_rel) = line[i + 2..].find(r"\]")
            {
                let inner = line[i + 2..i + 2 + end_rel].trim();
                out.push_str("$$");
                out.push_str(inner);
                out.push_str("$$");
                i = i + 2 + end_rel + 2;
                continue;
            }
        }

        if let Some(ch) = line[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

/// Renders a LaTeX math expression into clean, human-readable Unicode typography
/// (e.g. `W_t = V \times I \qquad W_p = W_s` -> `Wₜ = V × I    Wₚ = Wₛ`)
/// for plain-text targets (`txt_docs`, `txt_raw`) and fallback paths.
pub fn latex_to_unicode(tex: &str) -> String {
    let chars: Vec<char> = tex.trim().chars().collect();
    let (rendered, _) = render_unicode_slice(&chars, 0, false);
    collapse_math_spaces(&rendered)
}

fn render_unicode_slice(chars: &[char], mut i: usize, stop_on_brace: bool) -> (String, usize) {
    let mut out = String::new();
    while i < chars.len() {
        let ch = chars[i];
        if stop_on_brace && ch == '}' {
            return (out, i + 1);
        }
        if ch == '{' {
            let (inner, next_i) = render_unicode_slice(chars, i + 1, true);
            out.push_str(&inner);
            i = next_i;
            continue;
        }
        if ch == '}' {
            i += 1;
            continue;
        }
        if ch == '_' || ch == '^' {
            let is_sub = ch == '_';
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() {
                let (arg, next_i) = parse_math_group(chars, i);
                let rendered_arg = latex_to_unicode(&arg);
                if let Some(mapped) = map_script_unicode(&rendered_arg, is_sub) {
                    out.push_str(&mapped);
                } else {
                    out.push(if is_sub { '_' } else { '^' });
                    if rendered_arg.chars().count() > 1 {
                        out.push('(');
                        out.push_str(&rendered_arg);
                        out.push(')');
                    } else {
                        out.push_str(&rendered_arg);
                    }
                }
                i = next_i;
            }
            continue;
        }
        if ch == '\\' {
            let (cmd, next_i) = read_latex_command(chars, i);
            i = next_i;
            match cmd.as_str() {
                "frac" | "dfrac" | "tfrac" => {
                    let (num, i1) = parse_math_group(chars, skip_spaces(chars, i));
                    let (den, i2) = parse_math_group(chars, skip_spaces(chars, i1));
                    let num_u = latex_to_unicode(&num);
                    let den_u = latex_to_unicode(&den);
                    let fmt_num = wrap_if_compound(&num_u);
                    let fmt_den = wrap_if_compound(&den_u);
                    out.push_str(&fmt_num);
                    out.push('/');
                    out.push_str(&fmt_den);
                    i = i2;
                }
                "sqrt" => {
                    let mut pos = skip_spaces(chars, i);
                    let mut degree = None;
                    if pos < chars.len() && chars[pos] == '[' {
                        pos += 1;
                        let start = pos;
                        while pos < chars.len() && chars[pos] != ']' {
                            pos += 1;
                        }
                        degree = Some(chars[start..pos].iter().collect::<String>());
                        if pos < chars.len() && chars[pos] == ']' {
                            pos += 1;
                        }
                    }
                    let (rad, next_pos) = parse_math_group(chars, skip_spaces(chars, pos));
                    let rad_u = latex_to_unicode(&rad);
                    if let Some(deg) = degree {
                        if let Some(sup) = map_script_unicode(deg.trim(), false) {
                            out.push_str(&sup);
                        } else {
                            out.push_str(deg.trim());
                        }
                    }
                    out.push('√');
                    if rad_u.chars().count() > 1 {
                        out.push('(');
                        out.push_str(&rad_u);
                        out.push(')');
                    } else {
                        out.push_str(&rad_u);
                    }
                    i = next_pos;
                }
                "text" | "mathrm" | "operatorname" | "unit" | "si" => {
                    let (arg, next_pos) = parse_math_group(chars, skip_spaces(chars, i));
                    out.push_str(&arg.replace(r"\%", "%"));
                    i = next_pos;
                }
                "mathbf" | "textbf" | "mathit" | "mathcal" | "mathbb" => {
                    let (arg, next_pos) = parse_math_group(chars, skip_spaces(chars, i));
                    out.push_str(&latex_to_unicode(&arg));
                    i = next_pos;
                }
                "left" | "right" | "big" | "Big" | "bigg" | "Bigg" => {
                    let pos = skip_spaces(chars, i);
                    if pos < chars.len() && chars[pos] == '.' {
                        i = pos + 1;
                    }
                }
                "begin" | "end" => {
                    let (_env, next_pos) = parse_math_group(chars, skip_spaces(chars, i));
                    i = next_pos;
                }
                "qquad" => {
                    while out.ends_with(' ') {
                        out.pop();
                    }
                    out.push_str("    ");
                    i = skip_spaces(chars, i);
                }
                "quad" => {
                    while out.ends_with(' ') {
                        out.pop();
                    }
                    out.push_str("  ");
                    i = skip_spaces(chars, i);
                }
                "\\" => out.push('\n'),
                other => {
                    if let Some(sym) = latex_symbol_to_unicode(other) {
                        out.push_str(sym);
                    } else if !other.is_empty() {
                        out.push_str(other);
                    }
                }
            }
            continue;
        }
        if ch == '&' {
            out.push(' ');
            i += 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    (out, i)
}

/// Renders a LaTeX math expression into safe, offline semantic HTML with `<sub>`, `<sup>`,
/// `<span class="math-frac">`, and Unicode mathematical operators (all text strictly escaped).
pub fn latex_to_html(tex: &str) -> String {
    let chars: Vec<char> = tex.trim().chars().collect();
    let (rendered, _) = render_html_slice(&chars, 0, false);
    rendered.trim().to_string()
}

fn render_html_slice(chars: &[char], mut i: usize, stop_on_brace: bool) -> (String, usize) {
    let mut out = String::new();
    while i < chars.len() {
        let ch = chars[i];
        if stop_on_brace && ch == '}' {
            return (out, i + 1);
        }
        if ch == '{' {
            let (inner, next_i) = render_html_slice(chars, i + 1, true);
            out.push_str(&inner);
            i = next_i;
            continue;
        }
        if ch == '}' {
            i += 1;
            continue;
        }
        if ch == '_' || ch == '^' {
            let tag = if ch == '_' { "sub" } else { "sup" };
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() {
                let (arg, next_i) = parse_math_group(chars, i);
                let inner_html = latex_to_html(&arg);
                out.push('<');
                out.push_str(tag);
                out.push('>');
                out.push_str(&inner_html);
                out.push_str("</");
                out.push_str(tag);
                out.push('>');
                i = next_i;
            }
            continue;
        }
        if ch == '\\' {
            let (cmd, next_i) = read_latex_command(chars, i);
            i = next_i;
            match cmd.as_str() {
                "frac" | "dfrac" | "tfrac" => {
                    let (num, i1) = parse_math_group(chars, skip_spaces(chars, i));
                    let (den, i2) = parse_math_group(chars, skip_spaces(chars, i1));
                    out.push_str("<span class=\"math-frac\"><span class=\"math-num\">");
                    out.push_str(&latex_to_html(&num));
                    out.push_str("</span><span class=\"math-den\">");
                    out.push_str(&latex_to_html(&den));
                    out.push_str("</span></span>");
                    i = i2;
                }
                "sqrt" => {
                    let mut pos = skip_spaces(chars, i);
                    let mut degree = None;
                    if pos < chars.len() && chars[pos] == '[' {
                        pos += 1;
                        let start = pos;
                        while pos < chars.len() && chars[pos] != ']' {
                            pos += 1;
                        }
                        degree = Some(chars[start..pos].iter().collect::<String>());
                        if pos < chars.len() && chars[pos] == ']' {
                            pos += 1;
                        }
                    }
                    let (rad, next_pos) = parse_math_group(chars, skip_spaces(chars, pos));
                    if let Some(deg) = degree {
                        out.push_str("<sup>");
                        out.push_str(&escape_html_text(deg.trim()));
                        out.push_str("</sup>");
                    }
                    out.push_str("√<span class=\"math-rad\">");
                    out.push_str(&latex_to_html(&rad));
                    out.push_str("</span>");
                    i = next_pos;
                }
                "text" | "mathrm" | "operatorname" | "unit" | "si" => {
                    let (arg, next_pos) = parse_math_group(chars, skip_spaces(chars, i));
                    out.push_str("<span class=\"math-text\">");
                    out.push_str(&escape_html_text(&arg));
                    out.push_str("</span>");
                    i = next_pos;
                }
                "mathbf" | "textbf" => {
                    let (arg, next_pos) = parse_math_group(chars, skip_spaces(chars, i));
                    out.push_str("<strong>");
                    out.push_str(&latex_to_html(&arg));
                    out.push_str("</strong>");
                    i = next_pos;
                }
                "qquad" => out.push_str("<span class=\"math-qquad\"></span>"),
                "quad" => out.push_str("<span class=\"math-quad\"></span>"),
                "left" | "right" | "big" | "Big" | "bigg" | "Bigg" => {
                    let pos = skip_spaces(chars, i);
                    if pos < chars.len() && chars[pos] == '.' {
                        i = pos + 1;
                    }
                }
                "begin" | "end" => {
                    let (_env, next_pos) = parse_math_group(chars, skip_spaces(chars, i));
                    i = next_pos;
                }
                "\\" => out.push_str("<br>"),
                other => {
                    if let Some(sym) = latex_symbol_to_unicode(other) {
                        out.push_str(&escape_html_text(sym));
                    } else if !other.is_empty() {
                        out.push_str(&escape_html_text(other));
                    }
                }
            }
            continue;
        }
        if ch == '&' {
            out.push(' ');
            i += 1;
            continue;
        }
        out.push_str(&escape_html_text(&ch.to_string()));
        i += 1;
    }
    (out, i)
}

/// Translates common LaTeX math syntax into native Typst math expression markup
/// (without outer `$` delimiters).
pub fn latex_to_typst_math(tex: &str) -> String {
    let chars: Vec<char> = tex.trim().chars().collect();
    let (rendered, _) = render_typst_slice(&chars, 0, false);
    rendered.trim().to_string()
}

fn render_typst_slice(chars: &[char], mut i: usize, stop_on_brace: bool) -> (String, usize) {
    let mut out = String::new();
    while i < chars.len() {
        let ch = chars[i];
        if stop_on_brace && ch == '}' {
            return (out, i + 1);
        }
        if ch == '{' {
            let (inner, next_i) = render_typst_slice(chars, i + 1, true);
            let trimmed = inner.trim();
            // LaTeX Spanish decimal separator `{,}` or `{.}` must not gain parentheses in Typst.
            if matches!(trimmed, "," | ".") {
                out.push_str(trimmed);
            } else {
                out.push('(');
                out.push_str(trimmed);
                out.push(')');
            }
            i = next_i;
            continue;
        }
        if ch == '}' {
            i += 1;
            continue;
        }
        if ch == '_' || ch == '^' {
            out.push(ch);
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() {
                let (arg, next_i) = parse_math_group(chars, i);
                let inner = latex_to_typst_math(&arg);
                if inner.chars().count() == 1 && inner.chars().all(char::is_alphanumeric) {
                    out.push_str(&inner);
                } else {
                    out.push('(');
                    out.push_str(&inner);
                    out.push(')');
                }
                i = next_i;
            }
            continue;
        }
        if ch == '\\' {
            let (cmd, next_i) = read_latex_command(chars, i);
            i = next_i;
            match cmd.as_str() {
                "frac" | "dfrac" | "tfrac" => {
                    let (num, i1) = parse_math_group(chars, skip_spaces(chars, i));
                    let (den, i2) = parse_math_group(chars, skip_spaces(chars, i1));
                    let num_t = latex_to_typst_math(&num);
                    let den_t = latex_to_typst_math(&den);
                    out.push_str(&format!(" frac({num_t}, {den_t}) "));
                    i = i2;
                }
                "sqrt" => {
                    let mut pos = skip_spaces(chars, i);
                    let mut degree = None;
                    if pos < chars.len() && chars[pos] == '[' {
                        pos += 1;
                        let start = pos;
                        while pos < chars.len() && chars[pos] != ']' {
                            pos += 1;
                        }
                        degree = Some(chars[start..pos].iter().collect::<String>());
                        if pos < chars.len() && chars[pos] == ']' {
                            pos += 1;
                        }
                    }
                    let (rad, next_pos) = parse_math_group(chars, skip_spaces(chars, pos));
                    let rad_t = latex_to_typst_math(&rad);
                    if let Some(deg) = degree {
                        let deg_t = latex_to_typst_math(&deg);
                        out.push_str(&format!(" root({deg_t}, {rad_t}) "));
                    } else {
                        out.push_str(&format!(" sqrt({rad_t}) "));
                    }
                    i = next_pos;
                }
                "text" | "mathrm" | "operatorname" | "unit" | "si" => {
                    let (arg, next_pos) = parse_math_group(chars, skip_spaces(chars, i));
                    let escaped = arg.replace('\\', "\\\\").replace('"', "\\\"");
                    out.push_str(&format!(" \"{escaped}\" "));
                    i = next_pos;
                }
                "mathbf" | "textbf" => {
                    let (arg, next_pos) = parse_math_group(chars, skip_spaces(chars, i));
                    let inner = latex_to_typst_math(&arg);
                    out.push_str(&format!(" bold({inner}) "));
                    i = next_pos;
                }
                "left" | "right" | "big" | "Big" | "bigg" | "Bigg" => {
                    let pos = skip_spaces(chars, i);
                    if pos < chars.len() && chars[pos] == '.' {
                        i = pos + 1;
                    }
                }
                "begin" | "end" => {
                    let (_env, next_pos) = parse_math_group(chars, skip_spaces(chars, i));
                    i = next_pos;
                }
                "\\" => out.push_str(" \\ "),
                other => {
                    if let Some(typst_sym) = latex_symbol_to_typst(other) {
                        out.push(' ');
                        out.push_str(typst_sym);
                        out.push(' ');
                    } else if let Some(uni) = latex_symbol_to_unicode(other) {
                        let escaped = uni.replace('\\', "\\\\").replace('"', "\\\"");
                        out.push_str(&format!(" \"{escaped}\" "));
                    } else if !other.is_empty() {
                        out.push_str(&format!(" \"{other}\" "));
                    }
                }
            }
            continue;
        }
        // Quote characters that have special non-math meaning in Typst (`#`, `$`, `"`, `@`).
        if matches!(ch, '#' | '$' | '@' | '"') {
            out.push('\\');
        }
        out.push(ch);
        i += 1;
    }
    (out, i)
}

fn skip_spaces(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    i
}

/// Reads either a balanced `{...}` group, a `\command`, or a single character.
fn parse_math_group(chars: &[char], i: usize) -> (String, usize) {
    if i >= chars.len() {
        return (String::new(), i);
    }
    if chars[i] == '{' {
        let mut depth = 1usize;
        let mut j = i + 1;
        while j < chars.len() && depth > 0 {
            if chars[j] == '\\' && j + 1 < chars.len() {
                j += 2;
                continue;
            }
            if chars[j] == '{' {
                depth += 1;
            } else if chars[j] == '}' {
                depth -= 1;
            }
            j += 1;
        }
        let end = if depth == 0 { j - 1 } else { j };
        return (chars[i + 1..end].iter().collect(), j);
    }
    if chars[i] == '\\' {
        let (cmd, next_i) = read_latex_command(chars, i);
        return (format!("\\{cmd}"), next_i);
    }
    (chars[i].to_string(), i + 1)
}

fn read_latex_command(chars: &[char], i: usize) -> (String, usize) {
    // Assumes `chars[i] == '\\'`.
    if i + 1 >= chars.len() {
        return (String::new(), i + 1);
    }
    let next = chars[i + 1];
    if !next.is_ascii_alphabetic() {
        return (next.to_string(), i + 2);
    }
    let mut j = i + 1;
    while j < chars.len() && chars[j].is_ascii_alphabetic() {
        j += 1;
    }
    (chars[i + 1..j].iter().collect(), j)
}

fn wrap_if_compound(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.contains([' ', '+', '-', '×', '·']) {
        format!("({trimmed})")
    } else {
        trimmed.to_string()
    }
}

fn collapse_math_spaces(s: &str) -> String {
    // Preserve deliberate `\quad`/`\qquad` double+ space gaps while trimming edges.
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn map_script_unicode(s: &str, is_sub: bool) -> Option<String> {
    if s.is_empty() {
        return Some(String::new());
    }
    let mut out = String::with_capacity(s.len() * 3);
    for ch in s.chars() {
        let mapped = if is_sub {
            match ch {
                '0' => '₀', '1' => '₁', '2' => '₂', '3' => '₃', '4' => '₄',
                '5' => '₅', '6' => '₆', '7' => '₇', '8' => '₈', '9' => '₉',
                '+' => '₊', '-' => '₋', '=' => '₌', '(' => '₍', ')' => '₎',
                'a' => 'ₐ', 'e' => 'ₑ', 'h' => 'ₕ', 'i' => 'ᵢ', 'j' => 'ⱼ',
                'k' => 'ₖ', 'l' => 'ₗ', 'm' => 'ₘ', 'n' => 'ₙ', 'o' => 'ₒ',
                'p' => 'ₚ', 'r' => 'ᵣ', 's' => 'ₛ', 't' => 'ₜ', 'u' => 'ᵤ',
                'v' => 'ᵥ', 'x' => 'ₓ',
                _ => return None,
            }
        } else {
            match ch {
                '0' => '⁰', '1' => '¹', '2' => '²', '3' => '³', '4' => '⁴',
                '5' => '⁵', '6' => '⁶', '7' => '⁷', '8' => '⁸', '9' => '⁹',
                '+' => '⁺', '-' => '⁻', '=' => '⁼', '(' => '⁽', ')' => '⁾',
                'n' => 'ⁿ', 'i' => 'ⁱ', '°' => '°',
                _ => return None,
            }
        };
        out.push(mapped);
    }
    Some(out)
}

fn latex_symbol_to_unicode(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "times" => "×",
        "cdot" | "centerdot" => "·",
        "div" => "÷",
        "pm" => "±",
        "mp" => "∓",
        "neq" | "ne" => "≠",
        "leq" | "le" => "≤",
        "geq" | "ge" => "≥",
        "approx" => "≈",
        "equiv" => "≡",
        "propto" => "∝",
        "sim" => "∼",
        "infty" => "∞",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" => "⇒",
        "Leftarrow" => "⇐",
        "Leftrightarrow" | "iff" => "⇔",
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "oint" => "∮",
        "partial" => "∂",
        "nabla" => "∇",
        "circ" | "degree" => "°",
        "angle" => "∠",
        "perp" => "⊥",
        "parallel" => "∥",
        "in" => "∈",
        "notin" => "∉",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "cup" => "∪",
        "cap" => "∩",
        "forall" => "∀",
        "exists" => "∃",
        "therefore" => "∴",
        "because" => "∵",
        "dots" | "ldots" => "…",
        "cdots" => "⋯",
        "qquad" => "    ",
        "quad" => "  ",
        "," | ";" | ":" | " " => " ",
        "!" => "",
        "%" => "%",
        "$" => "$",
        "_" => "_",
        "{" => "{",
        "}" => "}",
        "alpha" => "α", "beta" => "β", "gamma" => "γ", "delta" => "δ",
        "epsilon" | "varepsilon" => "ε", "zeta" => "ζ", "eta" => "η",
        "theta" | "vartheta" => "θ", "iota" => "ι", "kappa" => "κ",
        "lambda" => "λ", "mu" => "μ", "nu" => "ν", "xi" => "ξ",
        "pi" => "π", "rho" => "ρ", "sigma" => "σ", "tau" => "τ",
        "upsilon" => "υ", "phi" | "varphi" => "φ", "chi" => "χ",
        "psi" => "ψ", "omega" => "ω",
        "Gamma" => "Γ", "Delta" => "Δ", "Theta" => "Θ", "Lambda" => "Λ",
        "Xi" => "Ξ", "Pi" => "Π", "Sigma" => "Σ", "Phi" => "Φ",
        "Psi" => "Ψ", "Omega" => "Ω",
        "sin" => "sin", "cos" => "cos", "tan" => "tan", "log" => "log", "ln" => "ln",
        "lim" => "lim", "max" => "max", "min" => "min",
        _ => return None,
    })
}

fn latex_symbol_to_typst(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "times" => "times",
        "cdot" | "centerdot" => "dot",
        "div" => "div",
        "pm" => "plus.minus",
        "mp" => "minus.plus",
        "neq" | "ne" => "!=",
        "leq" | "le" => "<=",
        "geq" | "ge" => ">=",
        "approx" => "approx",
        "equiv" => "equiv",
        "propto" => "prop",
        "sim" => "tilde.op",
        "infty" => "infinity",
        "to" | "rightarrow" => "->",
        "leftarrow" => "<-",
        "leftrightarrow" => "<->",
        "Rightarrow" => "=>",
        "Leftarrow" => "arrow.l.double",
        "Leftrightarrow" | "iff" => "<=>",
        "sum" => "sum",
        "prod" => "product",
        "int" => "integral",
        "oint" => "integral.cont",
        "partial" => "diff",
        "nabla" => "nabla",
        "circ" | "degree" => "degree",
        "angle" => "angle",
        "perp" => "perp",
        "parallel" => "parallel",
        "in" => "in",
        "notin" => "in.not",
        "subset" => "subset",
        "subseteq" => "subset.eq",
        "cup" => "union",
        "cap" => "sect",
        "forall" => "forall",
        "exists" => "exists",
        "therefore" => "therefore",
        "because" => "because",
        "dots" | "ldots" => "dots.h",
        "cdots" => "dots.h.c",
        "qquad" => "quad quad",
        "quad" => "quad",
        "," => "thin",
        ";" | ":" => "med",
        " " => "space",
        "!" => "",
        "alpha" => "alpha", "beta" => "beta", "gamma" => "gamma", "delta" => "delta",
        "epsilon" | "varepsilon" => "epsilon", "zeta" => "zeta", "eta" => "eta",
        "theta" | "vartheta" => "theta", "iota" => "iota", "kappa" => "kappa",
        "lambda" => "lambda", "mu" => "mu", "nu" => "nu", "xi" => "xi",
        "pi" => "pi", "rho" => "rho", "sigma" => "sigma", "tau" => "tau",
        "upsilon" => "upsilon", "phi" | "varphi" => "phi", "chi" => "chi",
        "psi" => "psi", "omega" => "omega",
        "Gamma" => "Gamma", "Delta" => "Delta", "Theta" => "Theta", "Lambda" => "Lambda",
        "Xi" => "Xi", "Pi" => "Pi", "Sigma" => "Sigma", "Phi" => "Phi",
        "Psi" => "Psi", "Omega" => "Omega",
        "sin" => "sin", "cos" => "cos", "tan" => "tan", "log" => "log", "ln" => "ln",
        "lim" => "lim", "max" => "max", "min" => "min",
        _ => return None,
    })
}

/// Splits inline bare LaTeX fragments (such as `10\text{ A}`, `0{,}23\text{ A}`,
/// `220.000\text{ V}`, `W_p`, `P_1`, `V_s`, `R_{eq}`, `10^3`, `\frac{a}{b}`, `\sqrt{x}`,
/// spaced `$ 10\text{ A} $`, or bare math symbols) out of `Inline::Text` into `Inline::Math` nodes.
///
/// Idempotent and conservative: never alters `snake_case` identifiers (`txt_docs`, `e_mail`,
/// `a_b_c`), code spans, or currency amounts (`$100`).
pub fn split_inline_bare_latex(text: &str) -> Vec<Inline> {
    if !text.contains('\\')
        && !text.contains("{,}")
        && !text.contains("{.}")
        && !text.contains('_')
        && !text.contains('^')
    {
        return vec![Inline::Text(text.to_string())];
    }

    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<Inline> = Vec::new();
    let mut plain = String::new();
    let mut i = 0usize;

    while i < chars.len() {
        // 1. Spaced `$ ... $` that contains an explicit LaTeX token (`\` or `{,}`).
        if chars[i] == '$'
            && let Some((inner, next_i)) = try_consume_spaced_dollar_math(&chars, i)
        {
            flush_plain(&mut plain, &mut out);
            out.push(Inline::Math(inner));
            i = next_i;
            continue;
        }

        // 2. Numeric/quantity prefix followed by `{,}`/`{.}` and/or `\text{...}`/`\mathrm{...}`/`\unit{...}`
        //    e.g. `0{,}23\text{ A}`, `220.000\text{ V}`, `10\text{ A}`, `220\text{ VCA}`, `0{,}23`.
        if chars[i].is_ascii_digit()
            && let Some((expr, next_i)) = try_consume_latex_quantity(&chars, i)
        {
            flush_plain(&mut plain, &mut out);
            out.push(Inline::Math(expr));
            i = next_i;
            continue;
        }

        // 3. Bare math variable/number with subscript or superscript (`W_p`, `P_1`, `V_s`, `I_s`,
        //    `W_t`, `R_{eq}`, `10^3`, `10^{-3}`, `R^2`, `V_p^2`).
        if (chars[i].is_ascii_alphabetic() || chars[i].is_ascii_digit())
            && is_math_token_left_boundary(&chars, i)
            && let Some((expr, next_i)) = try_consume_bare_script_token(&chars, i)
        {
            flush_plain(&mut plain, &mut out);
            out.push(Inline::Math(expr));
            i = next_i;
            continue;
        }

        // 4. Bare LaTeX commands (`\text{...}`, `\frac{...}{...}`, `\sqrt{...}`, `\times`, `\Omega`, etc.).
        if chars[i] == '\\'
            && let Some((expr, next_i)) = try_consume_bare_latex_command(&chars, i)
        {
            flush_plain(&mut plain, &mut out);
            out.push(Inline::Math(expr));
            i = next_i;
            continue;
        }

        plain.push(chars[i]);
        i += 1;
    }

    flush_plain(&mut plain, &mut out);
    out
}

fn is_math_token_left_boundary(chars: &[char], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = chars[idx - 1];
    !prev.is_alphanumeric() && prev != '_'
}

/// Conservatively matches a single-letter math variable with subscript/superscript
/// (`W_p`, `P_1`, `V_s`, `I_s`, `W_t`, `R_{eq}`, `V_p^2`), a short SI unit with exponent
/// (`mm^2`, `cm^3`, `km^2`), or a number with exponent/degree (`10^3`, `10^{-3}`, `20^\circ`,
/// `20^\circ C`, `20^\circ\text{C}`), while strictly rejecting programming `snake_case` tokens
/// (`txt_docs`, `e_mail`, `a_b_c`, `v_max`).
fn try_consume_bare_script_token(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut j = start;
    if chars[j].is_ascii_digit() {
        while j < chars.len() && chars[j].is_ascii_digit() {
            j += 1;
        }
        // Numbers only trigger on superscript `^` (e.g. `10^3`, `10^{-6}`, `20^\circ`), never `_`.
        if j >= chars.len() || chars[j] != '^' {
            return None;
        }
    } else if chars[j].is_ascii_alphabetic() {
        let mut letters = 0usize;
        while j < chars.len() && chars[j].is_ascii_alphabetic() && letters < 4 {
            j += 1;
            letters += 1;
        }
        if j >= chars.len() {
            return None;
        }
        // `_` only matches single-letter bases (`W_p`, `R_{carga}`) so `snake_case` never matches.
        // `^` also allows short 1..=3 letter SI unit bases (`mm^2`, `cm^3`, `km^2`).
        if chars[j] == '_' {
            if letters != 1 {
                return None;
            }
        } else if chars[j] == '^' {
            if !(1..=3).contains(&letters) {
                return None;
            }
        } else {
            return None;
        }
    } else {
        return None;
    }

    let (next_j, matched_any) = consume_attached_scripts(chars, j);
    if !matched_any {
        return None;
    }

    let expr: String = chars[start..next_j].iter().collect();
    Some((expr, next_j))
}

/// Consumes one or more immediately attached `_...` / `^...` script expressions starting at `j`,
/// including braced groups (`_{carga}`, `^{\circ}`), `\circ`/`\degree` (plus optional `C`/`F`/`K`
/// or `\text{C}`), and single-character scripts with clean right boundaries.
fn consume_attached_scripts(chars: &[char], mut j: usize) -> (usize, bool) {
    let mut matched_any = false;
    while j < chars.len() && matches!(chars[j], '_' | '^') {
        let is_sub = chars[j] == '_';
        let op_pos = j;
        j += 1;
        if j >= chars.len() {
            j = op_pos;
            break;
        }

        if chars[j] == '{' {
            let (inner, after_brace) = parse_math_group(chars, j);
            if inner.trim().is_empty() {
                j = op_pos;
                break;
            }
            j = after_brace;
            matched_any = true;
            if !is_sub && matches!(inner.trim(), r"\circ" | r"\degree" | "°") {
                j = consume_optional_temp_unit(chars, j);
            }
            continue;
        }

        // Support `^\circ` / `^\degree` (e.g. `20^\circ C`, `20^\circ\text{C}`, `90^\circ`).
        if !is_sub && chars[j] == '\\' {
            let (cmd, after_cmd) = read_latex_command(chars, j);
            if matches!(cmd.as_str(), "circ" | "degree") {
                j = consume_optional_temp_unit(chars, after_cmd);
                matched_any = true;
                continue;
            }
        }

        // Unbraced single character script (`_p`, `_1`, `^2`, `^n`):
        // must be followed by a non-alphanumeric, non-`_` boundary (rejects `e_mail`, `a_b_c`).
        let ch = chars[j];
        let valid_single = if is_sub {
            ch.is_ascii_digit() || map_script_unicode(&ch.to_string(), true).is_some()
        } else {
            ch.is_ascii_digit() || map_script_unicode(&ch.to_string(), false).is_some()
        };
        let next_pos = j + 1;
        let clean_right_boundary = next_pos >= chars.len()
            || (!chars[next_pos].is_alphanumeric() && chars[next_pos] != '_');

        if valid_single && clean_right_boundary {
            j = next_pos;
            matched_any = true;
        } else {
            j = op_pos;
            break;
        }
    }
    (j, matched_any)
}

/// Consumes an optional trailing temperature scale (`C`, `F`, `K`, `\text{C}`, `\mathrm{C}`)
/// immediately after `^\circ` / `^{\circ}` / `\degree`.
fn consume_optional_temp_unit(chars: &[char], start: usize) -> usize {
    let mut k = start;
    while k < chars.len() && chars[k] == ' ' {
        k += 1;
    }
    if k < chars.len() && chars[k] == '\\' {
        let (cmd, after_cmd) = read_latex_command(chars, k);
        if matches!(cmd.as_str(), "text" | "mathrm" | "unit" | "si") {
            let brace_pos = skip_spaces(chars, after_cmd);
            if brace_pos < chars.len() && chars[brace_pos] == '{' {
                let (inner, after_group) = parse_math_group(chars, brace_pos);
                if matches!(inner.trim(), "C" | "F" | "K") {
                    return after_group;
                }
            }
        }
    }
    if k < chars.len() && matches!(chars[k], 'C' | 'F' | 'K') {
        let next_pos = k + 1;
        if next_pos >= chars.len() || !chars[next_pos].is_alphanumeric() {
            return next_pos;
        }
    }
    start
}

fn flush_plain(plain: &mut String, out: &mut Vec<Inline>) {
    if !plain.is_empty() {
        out.push(Inline::Text(std::mem::take(plain)));
    }
}

fn try_consume_spaced_dollar_math(chars: &[char], start: usize) -> Option<(String, usize)> {
    // Do not match `$$` here.
    if start + 1 >= chars.len() || chars[start + 1] == '$' {
        return None;
    }
    let mut j = start + 1;
    while j < chars.len() {
        if chars[j] == '\\' && j + 1 < chars.len() {
            j += 2;
            continue;
        }
        if chars[j] == '$' {
            let inner: String = chars[start + 1..j].iter().collect();
            let trimmed = inner.trim();
            if !trimmed.is_empty()
                && (trimmed.contains('\\') || trimmed.contains("{,}") || trimmed.contains("{.}"))
            {
                return Some((trimmed.to_string(), j + 1));
            }
            return None;
        }
        j += 1;
    }
    None
}

/// Consumes a number with optional LaTeX `{,}`/`{.}` decimal grouping and/or trailing
/// unit macro (`\text{...}`, `\mathrm{...}`, `\unit{...}`, `\si{...}`, `\,\Omega`),
/// returning `Some` ONLY when at least one genuine LaTeX construct was matched.
fn try_consume_latex_quantity(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut j = start;
    let mut has_latex = false;

    while j < chars.len() {
        if chars[j].is_ascii_digit() || matches!(chars[j], '.' | ',') {
            j += 1;
            continue;
        }
        if j + 2 < chars.len()
            && chars[j] == '{'
            && matches!(chars[j + 1], ',' | '.')
            && chars[j + 2] == '}'
        {
            has_latex = true;
            j += 3;
            continue;
        }
        break;
    }

    // Do not absorb a trailing sentence punctuation `.` or `,`.
    while j > start && matches!(chars[j - 1], '.' | ',') {
        j -= 1;
    }

    // Check for optional scripts (`^\circ\text{C}`, `^2`), spacing macros (`\,`, `\;`, `\ `),
    // and trailing unit macros (`\text{ mm}^2`, `\Omega`, etc.).
    let mut k = j;
    loop {
        let before = k;
        if k < chars.len() && chars[k] == '^' {
            let (after_script, matched) = consume_attached_scripts(chars, k);
            if matched {
                has_latex = true;
                k = after_script;
                continue;
            }
        }
        while k < chars.len() && chars[k] == ' ' {
            // Only bridge space if immediately followed by a unit macro.
            if k + 1 < chars.len() && chars[k + 1] == '\\' {
                k += 1;
            } else {
                break;
            }
        }
        if k < chars.len() && chars[k] == '\\' {
            let (cmd, after_cmd) = read_latex_command(chars, k);
            if matches!(cmd.as_str(), "," | ";" | ":" | " ") {
                has_latex = true;
                k = after_cmd;
                continue;
            }
            if matches!(
                cmd.as_str(),
                "text" | "mathrm" | "mathbf" | "operatorname" | "unit" | "si"
            ) {
                let brace_pos = skip_spaces(chars, after_cmd);
                if brace_pos < chars.len() && chars[brace_pos] == '{' {
                    let (_, after_group) = parse_math_group(chars, brace_pos);
                    let (after_scripts, _) = consume_attached_scripts(chars, after_group);
                    has_latex = true;
                    k = after_scripts;
                    continue;
                }
            }
            if matches!(cmd.as_str(), "degree" | "circ") {
                has_latex = true;
                k = consume_optional_temp_unit(chars, after_cmd);
                continue;
            }
            if matches!(cmd.as_str(), "Omega" | "mu" | "Phi" | "pi") {
                let (after_scripts, _) = consume_attached_scripts(chars, after_cmd);
                has_latex = true;
                k = after_scripts;
                continue;
            }
        }
        k = before;
        break;
    }

    if !has_latex {
        return None;
    }
    let expr: String = chars[start..k].iter().collect();
    Some((expr, k))
}

/// Consumes an unambiguous bare inline LaTeX command (`\text{mm}^2`, `\frac{a}{b}`, `\sqrt{x}`,
/// `\times`, `\Omega`, etc.), including immediately attached scripts (`^2`, `_0`).
fn try_consume_bare_latex_command(chars: &[char], start: usize) -> Option<(String, usize)> {
    let (cmd, after_cmd) = read_latex_command(chars, start);
    if cmd.is_empty() {
        return None;
    }

    match cmd.as_str() {
        "text" | "mathrm" | "mathbf" | "textbf" | "mathit" | "operatorname" | "unit" | "si" => {
            let brace_pos = skip_spaces(chars, after_cmd);
            if brace_pos < chars.len() && chars[brace_pos] == '{' {
                let (_, after_group) = parse_math_group(chars, brace_pos);
                let (end, _) = consume_attached_scripts(chars, after_group);
                let expr: String = chars[start..end].iter().collect();
                return Some((expr, end));
            }
            None
        }
        "frac" | "dfrac" | "tfrac" => {
            let p1 = skip_spaces(chars, after_cmd);
            if p1 < chars.len() && chars[p1] == '{' {
                let (_, after_num) = parse_math_group(chars, p1);
                let p2 = skip_spaces(chars, after_num);
                if p2 < chars.len() && chars[p2] == '{' {
                    let (_, after_den) = parse_math_group(chars, p2);
                    let expr: String = chars[start..after_den].iter().collect();
                    return Some((expr, after_den));
                }
            }
            None
        }
        "sqrt" => {
            let mut pos = skip_spaces(chars, after_cmd);
            if pos < chars.len() && chars[pos] == '[' {
                while pos < chars.len() && chars[pos] != ']' {
                    pos += 1;
                }
                if pos < chars.len() && chars[pos] == ']' {
                    pos += 1;
                }
                pos = skip_spaces(chars, pos);
            }
            if pos < chars.len() && chars[pos] == '{' {
                let (_, after_rad) = parse_math_group(chars, pos);
                let expr: String = chars[start..after_rad].iter().collect();
                return Some((expr, after_rad));
            }
            None
        }
        "times" | "cdot" | "centerdot" | "div" | "pm" | "mp" | "neq" | "ne" | "leq" | "le"
        | "geq" | "ge" | "approx" | "equiv" | "propto" | "infty" | "Rightarrow"
        | "Leftrightarrow" | "rightarrow" | "leftarrow" | "leftrightarrow" | "sum" | "prod"
        | "int" | "oint" | "partial" | "nabla" | "degree" | "circ" | "angle" | "qquad" | "quad"
        | "alpha" | "beta" | "gamma" | "delta" | "epsilon" | "varepsilon" | "theta" | "lambda"
        | "mu" | "pi" | "rho" | "sigma" | "tau" | "phi" | "varphi" | "omega" | "Gamma"
        | "Delta" | "Theta" | "Lambda" | "Pi" | "Sigma" | "Phi" | "Psi" | "Omega" => {
            // Ensure the command ends on a non-alphabetic boundary.
            if after_cmd < chars.len() && chars[after_cmd].is_ascii_alphabetic() {
                return None;
            }
            let (end, _) = consume_attached_scripts(chars, after_cmd);
            let expr: String = chars[start..end].iter().collect();
            Some((expr, end))
        }
        _ => None,
    }
}

/// Returns `true` when an inline LaTeX expression represents a simple typographic quantity,
/// decimal number, degree, SI unit, or standalone symbol (e.g. `0{,}015`, `20^\circ\text{C}`,
/// `\Omega \cdot \text{mm}^2 / \text{m}`, `220\text{ V}`, `0{,}23\text{ A}`, `\rho`) that
/// renders more cleanly in DOCX as crisp upright Unicode text than as Cambria Math OMML italics.
///
/// Always returns `false` for algebraic formulas, equations, fractions, roots, and subscripted
/// variables (`W_p`, `I_s`, `R_{carga}`, `R = \rho \cdot \frac{L}{S}`, `Z = \sqrt{R^2 + X^2}`).
pub fn is_plain_typographic_math(tex: &str) -> bool {
    let trimmed = tex.trim();
    if trimmed.is_empty() {
        return false;
    }

    // Any algebraic operator, subscript, relation, or structural math command stays native OMML.
    if trimmed.contains(['_', '=', '<', '>', '+', '-', '!', '|']) {
        return false;
    }
    for complex_cmd in [
        r"\frac", r"\dfrac", r"\tfrac", r"\sqrt", r"\sum", r"\prod", r"\int", r"\oint",
        r"\lim", r"\qquad", r"\quad", r"\left", r"\right", r"\begin", r"\binom", r"\vec",
        r"\hat", r"\bar", r"\overline", r"\times", r"\pm", r"\mp", r"\leq", r"\geq", r"\neq",
        r"\approx", r"\equiv", r"\Rightarrow", r"\Leftrightarrow", r"\rightarrow",
    ] {
        if trimmed.contains(complex_cmd) {
            return false;
        }
    }

    let chars: Vec<char> = trimmed.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace()
            || ch.is_ascii_digit()
            || matches!(
                ch,
                ',' | '.' | '%' | '/' | '(' | ')' | '{' | '}' | '°' | '·' | 'Ω' | 'ρ' | 'μ'
            )
        {
            i += 1;
            continue;
        }
        if ch == '^' {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i >= chars.len() {
                return false;
            }
            let (arg, next_i) = parse_math_group(&chars, i);
            let arg_unicode = latex_to_unicode(&arg);
            if arg_unicode.is_empty() || map_script_unicode(&arg_unicode, false).is_none() {
                return false;
            }
            i = next_i;
            continue;
        }
        if ch == '\\' {
            let (cmd, next_i) = read_latex_command(&chars, i);
            match cmd.as_str() {
                "text" | "mathrm" | "mathbf" | "textbf" | "unit" | "si" => {
                    let brace_pos = skip_spaces(&chars, next_i);
                    if brace_pos >= chars.len() || chars[brace_pos] != '{' {
                        return false;
                    }
                    let (_, after_group) = parse_math_group(&chars, brace_pos);
                    i = after_group;
                    continue;
                }
                "," | ";" | ":" | " " | "%" | "cdot" | "centerdot" | "circ" | "degree"
                | "Omega" | "mu" | "rho" | "pi" | "phi" | "varphi" | "omega" | "alpha"
                | "beta" | "gamma" | "delta" | "Delta" | "Phi" | "theta" | "lambda" | "sigma"
                | "eta" | "tau" => {
                    i = next_i;
                    continue;
                }
                _ => return false,
            }
        }
        if ch.is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphabetic() {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            if is_known_si_unit(&word) {
                continue;
            }
            return false;
        }
        return false;
    }

    true
}

/// If `tex` is a standalone `\mathbf{...}` or `\textbf{...}` wrapping a simple typographic
/// quantity/unit (e.g. `\mathbf{2{,}3\%}`, `\mathbf{10\text{ A}}`), returns the rendered
/// Unicode text so DOCX can emit a crisp bold body run instead of Cambria Math OMML.
pub fn unwrap_bold_plain_math(tex: &str) -> Option<String> {
    let trimmed = tex.trim();
    let rest = trimmed
        .strip_prefix(r"\mathbf")
        .or_else(|| trimmed.strip_prefix(r"\textbf"))?;
    let chars: Vec<char> = rest.trim_start().chars().collect();
    if chars.first().copied() != Some('{') {
        return None;
    }
    let (inner, end_idx) = parse_math_group(&chars, 0);
    if end_idx != chars.len() {
        return None;
    }
    if is_plain_typographic_math(&inner) {
        Some(latex_to_unicode(&inner))
    } else {
        None
    }
}

/// Escapes bare `%` inside LaTeX math as `\%` while keeping already-escaped `\%` intact,
/// preventing Pandoc/LaTeX from treating `%` as a comment that eats the closing `$`.
pub fn escape_unescaped_percent_in_tex(tex: &str) -> String {
    if !tex.contains('%') {
        return tex.to_string();
    }
    let mut out = String::with_capacity(tex.len() + 4);
    let mut backslashes = 0usize;
    for ch in tex.chars() {
        if ch == '\\' {
            backslashes += 1;
            out.push(ch);
            continue;
        }
        if ch == '%' && backslashes.is_multiple_of(2) {
            out.push('\\');
        }
        backslashes = 0;
        out.push(ch);
    }
    out
}

fn is_known_si_unit(word: &str) -> bool {
    matches!(
        word,
        "mm" | "cm"
            | "dm"
            | "km"
            | "m"
            | "g"
            | "kg"
            | "mg"
            | "s"
            | "ms"
            | "Hz"
            | "kHz"
            | "MHz"
            | "V"
            | "mV"
            | "kV"
            | "VCA"
            | "VCC"
            | "A"
            | "mA"
            | "kA"
            | "W"
            | "mW"
            | "kW"
            | "MW"
            | "VA"
            | "kVA"
            | "var"
            | "kvar"
            | "J"
            | "kJ"
            | "Wh"
            | "kWh"
            | "C"
            | "F"
            | "K"
            | "N"
            | "Pa"
            | "kPa"
            | "MPa"
            | "bar"
            | "L"
            | "ml"
            | "h"
            | "min"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transformer_power_formula_converts_cleanly_to_unicode_and_typst() {
        let tex = r"W_t = V \times I \qquad W_p = W_s \qquad V_p \times I_p = V_s \times I_s";
        assert_eq!(
            latex_to_unicode(tex),
            "Wₜ = V × I    Wₚ = Wₛ    Vₚ × Iₚ = Vₛ × Iₛ"
        );
        let typst = latex_to_typst_math(tex);
        assert!(typst.contains("W_t = V"));
        assert!(typst.contains("times"));
        assert!(typst.contains("quad quad"));
    }

    #[test]
    fn preprocess_markdown_math_handles_tight_delimiters_and_skips_code() {
        let md = "sobre la potencia:\n\\[\nW_t = V \\times I\n\\]\nEn línea \\(V_p / V_s\\) y código `\\(no\\)`.\n";
        let pre = preprocess_markdown_math(md);
        assert!(pre.contains("$$\nW_t = V \\times I\n$$"));
        assert!(pre.contains("$V_p / V_s$"));
        assert!(pre.contains("`\\(no\\)`"));
    }
}
