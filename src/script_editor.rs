//! Script editor tabs: Luau syntax highlighting, line numbers, live compile
//! check, fullscreen maximize, Portrait/Landscape orientation toggle,
//! touch-friendly Luau autocomplete, and smart bracket/quote/block auto-closing.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, RichText, Stroke};
use rbx_dom_weak::types::{Ref, Variant};

use crate::app::Editor;
use crate::icons;
use rostudio_engine::runtime;

const KEYWORDS: &[&str] = &[
    "and", "break", "const", "continue", "do", "else", "elseif", "end", "false", "for",
    "function", "if", "in", "local", "nil", "not", "or", "repeat", "return", "then", "true",
    "type", "until", "while",
];

const GLOBALS: &[&str] = &[
    "game",
    "workspace",
    "Workspace",
    "script",
    "Instance",
    "Vector3",
    "Vector2",
    "CFrame",
    "Color3",
    "BrickColor",
    "UDim",
    "UDim2",
    "TweenInfo",
    "RaycastParams",
    "Enum",
    "task",
    "print",
    "warn",
    "error",
    "require",
    "typeof",
    "type",
    "math",
    "string",
    "table",
    "pcall",
    "xpcall",
    "pairs",
    "ipairs",
    "next",
    "select",
    "tostring",
    "tonumber",
    "setmetatable",
    "getmetatable",
    "assert",
    "wait",
    "spawn",
    "delay",
    "tick",
    "time",
    "coroutine",
    "buffer",
    "bit32",
    "utf8",
    "os",
    "debug",
    "self",
    "shared",
    "_G",
    "rawget",
    "rawset",
    "rawequal",
    "unpack",
];

// ------------------------------------------------------------------ autocomplete catalog

use crate::luau_intellisense::{AcContext, AcItem, AcKind};

#[inline]
fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

#[inline]
fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

#[inline]
fn is_valid_luau_ident(word: &str) -> bool {
    let mut chars = word.chars();
    chars.next().is_some_and(is_ident_start) && chars.all(is_ident_char)
}

/// Converts a 0-based character index to a byte offset if `char_idx <= char_len`.
fn char_to_byte_idx(s: &str, char_idx: usize) -> Option<usize> {
    if char_idx == 0 {
        return Some(0);
    }
    let mut seen = 0usize;
    for (byte_idx, _) in s.char_indices() {
        if seen == char_idx {
            return Some(byte_idx);
        }
        seen += 1;
    }
    (seen == char_idx).then_some(s.len())
}

/// Converts a 0-based character index to a byte offset, clamped to `s.len()`.
fn char_to_byte_clamped(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map_or(s.len(), |(bi, _)| bi)
}

/// Extracts comma-separated Luau identifier bindings (stripping optional `: Type` suffixes).
fn collect_typed_bindings(list: &str, emit: &mut impl FnMut(&str)) {
    for entry in list.split(',') {
        let ident = entry.split(':').next().unwrap_or("").trim();
        if is_valid_luau_ident(ident) {
            emit(ident);
        }
    }
}

/// Extracts parameter names from the text immediately following an opening `(`.
fn collect_paren_params(after_open: &str, emit: &mut impl FnMut(&str)) {
    if let Some(close_idx) = after_open.find(')') {
        collect_typed_bindings(&after_open[..close_idx], emit);
    }
}

/// Scans `code` for any anonymous `function(...)` or `function (...)` callbacks
/// and collects their parameter names.
fn collect_anonymous_fn_params(mut code: &str, emit: &mut impl FnMut(&str)) {
    while let Some(pos) = code.find("function") {
        let after_kw = &code[pos + "function".len()..];
        let trimmed = after_kw.trim_start_matches([' ', '\t']);
        if let Some(after_paren) = trimmed.strip_prefix('(') {
            collect_paren_params(after_paren, emit);
        }
        code = after_kw;
    }
}

/// Collects locally declared variables, functions, loop counters, and callback
/// parameters from Luau source text for dynamic autocomplete suggestions.
fn scrape_dynamic_identifiers(src: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut emit = |ident: &str| {
        if ident.len() >= 2
            && !KEYWORDS.contains(&ident)
            && !GLOBALS.contains(&ident)
            && seen.insert(ident.to_owned())
        {
            names.push(ident.to_owned());
        }
    };

    const FN_PREFIXES: &[&str] = &["export function ", "local function ", "function "];
    const COND_BIND_PREFIXES: &[&str] = &[
        "if local ",
        "if const ",
        "elseif local ",
        "elseif const ",
        "while local ",
        "while const ",
    ];
    const DECL_PREFIXES: &[&str] = &["export local ", "export const ", "local ", "const "];

    for raw_line in src.lines() {
        let code = strip_line_comment(raw_line).trim();
        if code.is_empty() {
            continue;
        }

        if let Some(rest) = FN_PREFIXES.iter().find_map(|p| code.strip_prefix(p)) {
            let rest = rest.trim_start();
            let (name_part, param_part) = match rest.find('(') {
                Some(open) => (&rest[..open], Some(&rest[open + 1..])),
                None => (rest, None),
            };
            let qualified = name_part.trim();
            for segment in qualified.split(['.', ':']) {
                let seg = segment.trim();
                if is_valid_luau_ident(seg) {
                    emit(seg);
                }
            }
            if let Some(params) = param_part {
                collect_paren_params(params, &mut emit);
            }
            continue;
        }

        if let Some(rest) = COND_BIND_PREFIXES.iter().find_map(|p| code.strip_prefix(p)) {
            let lhs = rest.split('=').next().unwrap_or(rest);
            collect_typed_bindings(lhs, &mut emit);
            continue;
        }

        if let Some(rest) = DECL_PREFIXES.iter().find_map(|p| code.strip_prefix(p)) {
            let (lhs, rhs) = match rest.split_once('=') {
                Some((l, r)) => (l, Some(r.trim())),
                None => (rest, None),
            };
            collect_typed_bindings(lhs, &mut emit);
            if let Some(rhs_code) = rhs {
                if let Some(inner) = rhs_code
                    .strip_prefix("if local ")
                    .or_else(|| rhs_code.strip_prefix("if const "))
                {
                    let inner_lhs = inner.split('=').next().unwrap_or(inner);
                    collect_typed_bindings(inner_lhs, &mut emit);
                }
                collect_anonymous_fn_params(rhs_code, &mut emit);
            }
            continue;
        }

        if let Some(rest) = code.strip_prefix("for ") {
            let vars = rest
                .split(" in ")
                .next()
                .and_then(|s| s.split('=').next())
                .unwrap_or("");
            collect_typed_bindings(vars, &mut emit);
        }

        collect_anonymous_fn_params(code, &mut emit);
    }

    names
}

/// Builds ranked Luau IntelliSense completions for `src` at character offset `cursor`.
fn build_completions_with_doc(
    src: &str,
    cursor: usize,
    doc: Option<&rostudio_core::doc::Document>,
    script_ref: Option<Ref>,
    plugin_items: &[(String, String)],
) -> Option<(AcContext, Vec<AcItem>)> {
    let dynamic_idents = scrape_dynamic_identifiers(src);
    crate::luau_intellisense::build_completions(
        src,
        cursor,
        doc,
        script_ref,
        plugin_items,
        &dynamic_idents,
    )
}

#[cfg(test)]
fn build_completions(
    src: &str,
    cursor: usize,
    plugin_items: &[(String, String)],
) -> Option<(AcContext, Vec<AcItem>)> {
    build_completions_with_doc(src, cursor, None, None, plugin_items)
}

// ------------------------------------------------------------------ auto-closing & smart blocks

const DELIM_PAIRS: &[(char, char)] = &[
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
];

/// Returns the portion of `line` before any single-line `--` comment outside string literals.
fn strip_line_comment(line: &str) -> &str {
    enum Quote {
        None,
        Active(u8),
    }

    let bytes = line.as_bytes();
    let mut state = Quote::None;
    let mut idx = 0usize;
    while idx < bytes.len() {
        let b = bytes[idx];
        match state {
            Quote::Active(delim) => {
                if b == b'\\' {
                    idx += 2;
                    continue;
                }
                if b == delim {
                    state = Quote::None;
                }
                idx += 1;
            }
            Quote::None => {
                if matches!(b, b'"' | b'\'' | b'`') {
                    state = Quote::Active(b);
                    idx += 1;
                } else if b == b'-' && bytes.get(idx + 1) == Some(&b'-') {
                    return &line[..idx];
                } else {
                    idx += 1;
                }
            }
        }
    }
    line
}

fn starts_with_keyword(s: &str, kw: &str) -> bool {
    match s.strip_prefix(kw) {
        Some(rest) => rest.chars().next().is_none_or(|c| !is_ident_char(c)),
        None => false,
    }
}

fn ends_with_keyword(s: &str, kw: &str) -> bool {
    match s.strip_suffix(kw) {
        Some(prefix) => prefix.chars().next_back().is_none_or(|c| !is_ident_char(c)),
        None => false,
    }
}

/// Determines whether `raw_line` opens a new Luau block and returns its expected closer.
fn line_block_closer(raw_line: &str) -> Option<&'static str> {
    let code = strip_line_comment(raw_line).trim();
    if code.is_empty() || starts_with_keyword(code, "elseif") {
        return None;
    }
    if ends_with_keyword(code, "repeat") {
        return Some("until ");
    }
    if ends_with_keyword(code, "then") || ends_with_keyword(code, "do") {
        return Some("end");
    }
    if !ends_with_keyword(code, "end") && code.contains('(') && code.contains(')') {
        let mut saw_function = false;
        let mut saw_end = false;
        for (span, kind) in tokenize(code) {
            if kind == Tok::Keyword {
                match &code[span] {
                    "function" => saw_function = true,
                    "end" => saw_end = true,
                    _ => {}
                }
            }
        }
        if saw_function && !saw_end {
            return Some("end");
        }
    }
    None
}

/// Computes net unclosed `(end_blocks, repeat_blocks)` across `src`.
/// Positive values indicate more block openers than closers.
fn block_balance(src: &str) -> (isize, isize) {
    let mut end_delta: isize = 0;
    let mut repeat_delta: isize = 0;
    let mut last_sig: Option<(Tok, &str)> = None;

    for (span, kind) in tokenize(src) {
        let lexeme = &src[span];
        if kind == Tok::Comment || (kind == Tok::Plain && lexeme.trim().is_empty()) {
            continue;
        }
        if kind == Tok::Keyword {
            match lexeme {
                "if" => {
                    let expr_context = matches!(
                        last_sig,
                        Some((Tok::Op, "=" | "(" | "," | "{" | "[" | "+" | "-" | "*" | "/" | ".."))
                            | Some((Tok::Keyword, "return" | "and" | "or" | "not"))
                    );
                    if !expr_context {
                        end_delta += 1;
                    }
                }
                "do" | "function" => end_delta += 1,
                "end" => end_delta -= 1,
                "repeat" => repeat_delta += 1,
                "until" => repeat_delta -= 1,
                _ => {}
            }
        }
        last_sig = Some((kind, lexeme));
    }

    (end_delta, repeat_delta)
}

fn matching_closer(open: char) -> Option<char> {
    DELIM_PAIRS
        .iter()
        .find_map(|&(o, c)| (o == open).then_some(c))
}

fn is_closing_pair_char(c: char) -> bool {
    DELIM_PAIRS.iter().any(|&(_, close)| close == c)
}

/// Returns true when `raw_line` continues an existing block (`else`, `elseif ... then`)
/// and should indent the next line one level deeper without adding a closing keyword.
fn line_opens_indent(raw_line: &str) -> bool {
    let code = strip_line_comment(raw_line).trim();
    if code.is_empty() {
        return false;
    }
    ends_with_keyword(code, "else")
        || (starts_with_keyword(code, "elseif") && ends_with_keyword(code, "then"))
}

fn insert_at_byte(
    text: &str,
    byte_pos: usize,
    cursor_chars: usize,
    insertion: &str,
    cursor_advance_chars: usize,
) -> (String, usize) {
    let mut out = String::with_capacity(text.len() + insertion.len());
    out.push_str(&text[..byte_pos]);
    out.push_str(insertion);
    out.push_str(&text[byte_pos..]);
    (out, cursor_chars + cursor_advance_chars)
}

/// Applies smart newline auto-indentation and Luau block/bracket auto-closing
/// after a manual newline (`\n`) ending at `new_cursor`.
///
/// Supports both single-char desktop Enter and multi-char Android IME commits
/// while ignoring multi-line pastes and backspaces.
fn apply_newline_auto_indent(
    prev_text: &str,
    new_text: &str,
    new_cursor: usize,
) -> Option<(String, usize)> {
    if new_cursor == 0 {
        return None;
    }
    let cursor_byte = char_to_byte_idx(new_text, new_cursor)?;
    if cursor_byte == 0 || new_text.as_bytes()[cursor_byte - 1] != b'\n' {
        return None;
    }

    // Confirm the suffix after the cursor is identical and identify the inserted chunk.
    let tail = &new_text[cursor_byte..];
    let prev_head = prev_text.strip_suffix(tail)?;
    let new_head = &new_text[..cursor_byte];
    let common_bytes = prev_head
        .char_indices()
        .zip(new_head.char_indices())
        .take_while(|((_, a), (_, b))| a == b)
        .last()
        .map_or(0, |((bi, ch), _)| bi + ch.len_utf8());

    let inserted = &new_head[common_bytes..];
    if inserted.is_empty() {
        return None;
    }
    if inserted.chars().count() > 32 || inserted[..inserted.len() - 1].contains('\n') {
        return None;
    }

    let line_end_byte = cursor_byte - 1;
    let line_start_byte = new_text[..line_end_byte]
        .rfind('\n')
        .map_or(0, |pos| pos + 1);
    let prev_line = &new_text[line_start_byte..line_end_byte];
    let indent_len = prev_line
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count();
    let base_indent = &prev_line[..indent_len];
    let step = if base_indent.contains('\t') { "\t" } else { "    " };
    let deeper_indent = format!("{base_indent}{step}");
    let deeper_chars = deeper_indent.chars().count();
    let next_ch = tail.chars().next();

    // 1. Opening bracket at end of previous line (`{`, `(`, `[`).
    if let Some(open @ ('{' | '(' | '[')) =
        strip_line_comment(prev_line).trim_end().chars().next_back()
    {
        if next_ch == matching_closer(open) {
            let snippet = format!("{deeper_indent}\n{base_indent}");
            return Some(insert_at_byte(new_text, cursor_byte, new_cursor, &snippet, deeper_chars));
        }
        return Some(insert_at_byte(
            new_text,
            cursor_byte,
            new_cursor,
            &deeper_indent,
            deeper_chars,
        ));
    }

    // 2. Luau block opener (`then`, `do`, `function(...)`, `repeat`).
    if let Some(closer) = line_block_closer(prev_line) {
        let (end_bal, repeat_bal) = block_balance(new_text);
        let needs_closer = if closer == "until " {
            repeat_bal > 0
        } else {
            end_bal > 0
        };
        if needs_closer {
            let snippet = format!("{deeper_indent}\n{base_indent}{closer}");
            return Some(insert_at_byte(new_text, cursor_byte, new_cursor, &snippet, deeper_chars));
        }
        return Some(insert_at_byte(
            new_text,
            cursor_byte,
            new_cursor,
            &deeper_indent,
            deeper_chars,
        ));
    }

    // 3. Block continuation (`else`, `elseif ... then`).
    if line_opens_indent(prev_line) {
        return Some(insert_at_byte(
            new_text,
            cursor_byte,
            new_cursor,
            &deeper_indent,
            deeper_chars,
        ));
    }

    // 4. Preserve existing indentation on regular Enter.
    if !base_indent.is_empty() {
        let base_chars = base_indent.chars().count();
        return Some(insert_at_byte(
            new_text,
            cursor_byte,
            new_cursor,
            base_indent,
            base_chars,
        ));
    }

    None
}

/// Applies auto-closing pairs, closing-delimiter skip-over, empty-pair backspace,
/// and smart Luau newline auto-indent/block-close by comparing pre- and post-edit state.
fn apply_auto_edit(
    prev_text: &str,
    prev_cursor: usize,
    new_text: &str,
    new_cursor: usize,
) -> Option<(String, usize)> {
    let prev_len = prev_text.chars().count();
    let new_len = new_text.chars().count();

    // Case 1: Single character inserted right at `prev_cursor`.
    if new_len == prev_len + 1 && new_cursor == prev_cursor + 1 && new_cursor >= 1 {
        let cur_byte = char_to_byte_idx(new_text, new_cursor)?;
        let before_cur = &new_text[..cur_byte];
        let after_cur = &new_text[cur_byte..];
        let typed_ch = before_cur.chars().next_back()?;
        let typed_start = cur_byte - typed_ch.len_utf8();
        let prev_ch = new_text[..typed_start].chars().next_back();
        let next_ch = after_cur.chars().next();

        // 1a. Skip over an existing identical closing delimiter.
        if is_closing_pair_char(typed_ch) && next_ch == Some(typed_ch) {
            let escaped_quote = matches!(typed_ch, '"' | '\'') && prev_ch == Some('\\');
            if !escaped_quote {
                let mut out = String::with_capacity(new_text.len() - typed_ch.len_utf8());
                out.push_str(&new_text[..typed_start]);
                out.push_str(after_cur);
                return Some((out, new_cursor));
            }
        }

        // 1b. Auto-close opening delimiter or quote.
        if let Some(closer) = matching_closer(typed_ch) {
            let is_quote = matches!(typed_ch, '"' | '\'');
            let suppress = if is_quote {
                prev_ch.is_some_and(|c| c == '\\' || is_ident_char(c))
                    || next_ch.is_some_and(is_ident_char)
            } else {
                next_ch.is_some_and(is_ident_char)
            };
            if !suppress {
                let mut buf = [0u8; 4];
                let closer_str = closer.encode_utf8(&mut buf);
                return Some(insert_at_byte(new_text, cur_byte, new_cursor, closer_str, 0));
            }
        }

        // 1c. Enter key newline auto-indent & block closing.
        if typed_ch == '\n' {
            return apply_newline_auto_indent(prev_text, new_text, new_cursor);
        }
    }

    // Case 2: Single backspace deleting the opening char of an empty delimiter pair.
    if new_len + 1 == prev_len && prev_cursor == new_cursor + 1 && new_cursor < prev_len {
        let prev_del_byte = char_to_byte_idx(prev_text, new_cursor)?;
        let deleted_ch = prev_text[prev_del_byte..].chars().next()?;
        if let Some(expected_closer) = matching_closer(deleted_ch) {
            let new_cur_byte = char_to_byte_idx(new_text, new_cursor)?;
            if new_text[new_cur_byte..].chars().next() == Some(expected_closer) {
                let closer_len = expected_closer.len_utf8();
                let mut out = String::with_capacity(new_text.len() - closer_len);
                out.push_str(&new_text[..new_cur_byte]);
                out.push_str(&new_text[new_cur_byte + closer_len..]);
                return Some((out, new_cursor));
            }
        }
    }

    // Case 3: Multi-char or Android IME commit ending with `\n`.
    if new_cursor >= 1 {
        if let Some(cur_byte) = char_to_byte_idx(new_text, new_cursor) {
            if cur_byte > 0 && new_text.as_bytes()[cur_byte - 1] == b'\n' {
                return apply_newline_auto_indent(prev_text, new_text, new_cursor);
            }
        }
    }

    None
}

// ------------------------------------------------------------------ syntax highlighting

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tok {
    Plain,
    Keyword,
    Global,
    Str,
    Num,
    Comment,
    Op,
    Directive,
    Attribute,
    Type,
}

const LUAU_TYPE_NAMES: &[&str] = &[
    // Primitive & built-in Luau types
    "number",
    "string",
    "boolean",
    "table",
    "any",
    "unknown",
    "never",
    "thread",
    "buffer",
    // Core Roblox engine types
    "Vector3",
    "Vector2",
    "CFrame",
    "Color3",
    "UDim2",
    "UDim",
    "Instance",
    "BasePart",
    "Model",
    "Player",
    "Script",
    "LocalScript",
    "ModuleScript",
    "EnumItem",
    "RBXScriptSignal",
    "RBXScriptConnection",
];

fn is_luau_directive(comment_body: &str) -> bool {
    let Some(after_bang) = comment_body.strip_prefix('!') else {
        return false;
    };
    let head = after_bang
        .trim_start()
        .split_whitespace()
        .next()
        .unwrap_or("");
    matches!(
        head,
        "strict" | "nonstrict" | "nocheck" | "native" | "nolint" | "optimize"
    )
}

fn is_contextual_export(after_word: &str) -> bool {
    let rest = after_word.trim_start_matches([' ', '\t']);
    let end = rest
        .find(|c: char| !is_ident_char(c))
        .unwrap_or(rest.len());
    matches!(&rest[..end], "local" | "const" | "function" | "type")
}

fn is_type_annotation_position(before_word: &str, after_word: &str) -> bool {
    let prev = before_word.trim_end_matches([' ', '\t']);
    let next = after_word.trim_start_matches([' ', '\t']);
    let after_type_sep = prev.ends_with(':')
        || prev.ends_with("->")
        || prev.ends_with('|')
        || prev.ends_with('&');
    let looks_like_value_use = next.starts_with('(') || next.starts_with('.');
    after_type_sep && !looks_like_value_use
}

/// Splits Luau source into coloured spans (byte ranges).
fn tokenize(src: &str) -> Vec<(std::ops::Range<usize>, Tok)> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    // `[[ ... ]]` / `[==[ ... ]==]` long brackets; returns the end index.
    let long_bracket = |at: usize| -> Option<usize> {
        if b.get(at) != Some(&b'[') {
            return None;
        }
        let mut j = at + 1;
        let mut level = 0;
        while b.get(j) == Some(&b'=') {
            level += 1;
            j += 1;
        }
        if b.get(j) != Some(&b'[') {
            return None;
        }
        let close: String = format!("]{}]", "=".repeat(level));
        Some(
            src[j + 1..]
                .find(&close)
                .map(|p| j + 1 + p + close.len())
                .unwrap_or(src.len()),
        )
    };
    while i < b.len() {
        let c = b[i];
        let start = i;
        if c == b'-' && b.get(i + 1) == Some(&b'-') {
            let long_end = long_bracket(i + 2);
            i = long_end
                .unwrap_or_else(|| src[i..].find('\n').map(|p| i + p).unwrap_or(src.len()));
            let tok = if long_end.is_none() && is_luau_directive(&src[start + 2..i]) {
                Tok::Directive
            } else {
                Tok::Comment
            };
            out.push((start..i, tok));
        } else if c == b'@'
            && b.get(i + 1)
                .is_some_and(|ch| ch.is_ascii_alphabetic() || *ch == b'_')
        {
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push((start..i, Tok::Attribute));
        } else if c == b'"' || c == b'\'' || c == b'`' {
            i += 1;
            while i < b.len() && b[i] != c && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
            out.push((start..i, Tok::Str));
        } else if let Some(end) = (c == b'[').then(|| long_bracket(i)).flatten() {
            i = end;
            out.push((start..i, Tok::Str));
        } else if c.is_ascii_digit()
            || (c == b'.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.' || b[i] == b'_') {
                i += 1;
            }
            out.push((start..i, Tok::Num));
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let word = &src[start..i];
            let after_dot = start > 0 && matches!(b[start - 1], b'.' | b':');
            let t = if KEYWORDS.contains(&word)
                || (word == "export" && !after_dot && is_contextual_export(&src[i..]))
            {
                Tok::Keyword
            } else if !after_dot
                && LUAU_TYPE_NAMES.contains(&word)
                && is_type_annotation_position(&src[..start], &src[i..])
            {
                Tok::Type
            } else if GLOBALS.contains(&word) && !after_dot {
                Tok::Global
            } else {
                Tok::Plain
            };
            out.push((start..i, t));
        } else if c.is_ascii_punctuation() {
            i += 1;
            out.push((start..i, Tok::Op));
        } else {
            // Whitespace and anything else (including multi-byte UTF-8).
            i += 1;
            while i < b.len() && !src.is_char_boundary(i) {
                i += 1;
            }
            out.push((start..i, Tok::Plain));
        }
    }
    out
}

/// Byte range of a 1-based line.
fn line_range(src: &str, line: usize) -> Option<std::ops::Range<usize>> {
    let mut start = 0;
    for (n, l) in src.split('\n').enumerate() {
        if n + 1 == line {
            return Some(start..start + l.len());
        }
        start += l.len() + 1;
    }
    None
}

/// Finds all non-overlapping occurrences of `query` in `text`, returning
/// `(byte_range, char_range)` pairs for arbitrary UTF-8 input.
pub(crate) fn find_matches_in_text(
    text: &str,
    query: &str,
    match_case: bool,
) -> Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    if query.is_empty() || text.is_empty() {
        return Vec::new();
    }

    // Collect non-overlapping byte ranges first, then map to char ranges in one sweep.
    let byte_ranges: Vec<std::ops::Range<usize>> = if match_case {
        text.match_indices(query)
            .map(|(start, slice)| start..start + slice.len())
            .collect()
    } else if query.is_ascii() {
        let haystack = text.as_bytes();
        let needle = query.as_bytes();
        let qlen = needle.len();
        let mut hits = Vec::new();
        let mut pos = 0usize;
        while pos + qlen <= haystack.len() {
            if haystack[pos..pos + qlen].eq_ignore_ascii_case(needle) {
                hits.push(pos..pos + qlen);
                pos += qlen;
            } else {
                pos += 1;
            }
        }
        hits
    } else {
        let needle: Vec<char> = query.to_lowercase().chars().collect();
        if needle.is_empty() {
            return Vec::new();
        }
        let indexed: Vec<(usize, char)> = text.char_indices().collect();
        let mut out = Vec::new();
        let mut start_ci = 0usize;
        while start_ci < indexed.len() {
            let mut ni = 0usize;
            let mut cur_ci = start_ci;
            'scan: while cur_ci < indexed.len() && ni < needle.len() {
                for lc in indexed[cur_ci].1.to_lowercase() {
                    if ni >= needle.len() || lc != needle[ni] {
                        ni = 0;
                        break 'scan;
                    }
                    ni += 1;
                }
                cur_ci += 1;
            }
            if ni == needle.len() && cur_ci > start_ci {
                let b0 = indexed[start_ci].0;
                let b1 = indexed.get(cur_ci).map_or(text.len(), |&(b, _)| b);
                out.push((b0..b1, start_ci..cur_ci));
                start_ci = cur_ci;
            } else {
                start_ci += 1;
            }
        }
        return out;
    };

    let mut results = Vec::with_capacity(byte_ranges.len());
    let mut prev_byte = 0usize;
    let mut prev_char = 0usize;
    for br in byte_ranges {
        let start_char = prev_char + text[prev_byte..br.start].chars().count();
        let len_chars = text[br.start..br.end].chars().count();
        prev_byte = br.end;
        prev_char = start_char + len_chars;
        results.push((br, start_char..prev_char));
    }
    results
}

/// Replaces all non-overlapping matches of `query` in `text` with `replacement`.
/// Returns `(updated_text, replacement_count)`.
pub(crate) fn replace_all_in_text(
    text: &str,
    query: &str,
    replacement: &str,
    match_case: bool,
) -> (String, usize) {
    let hits = find_matches_in_text(text, query, match_case);
    if hits.is_empty() {
        return (text.to_owned(), 0);
    }
    let count = hits.len();
    let mut rebuilt = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (br, _) in hits {
        rebuilt.push_str(&text[cursor..br.start]);
        rebuilt.push_str(replacement);
        cursor = br.end;
    }
    rebuilt.push_str(&text[cursor..]);
    (rebuilt, count)
}

/// Toggles `-- ` Luau line comments across all lines covered by character range
/// `sel_start..=sel_end`, returning `(updated_text, mapped_lo, mapped_hi)`.
fn toggle_comment_lines(text: &str, sel_start: usize, sel_end: usize) -> (String, usize, usize) {
    let total_chars = text.chars().count();
    let lo = sel_start.min(sel_end).min(total_chars);
    let hi = sel_start.max(sel_end).min(total_chars);

    let raw_lines: Vec<&str> = text.split('\n').collect();
    let mut starts = Vec::with_capacity(raw_lines.len());
    let mut offset = 0usize;
    for line in &raw_lines {
        starts.push(offset);
        offset += line.chars().count() + 1;
    }

    let line_of_char = |ci: usize| -> usize {
        starts
            .binary_search(&ci)
            .unwrap_or_else(|next| next.saturating_sub(1))
    };

    let first_ln = line_of_char(lo);
    let mut last_ln = line_of_char(hi);
    if hi > lo && last_ln > first_ln && hi == starts[last_ln] {
        last_ln -= 1;
    }

    let is_single = first_ln == last_ln;
    let any_nonblank = (first_ln..=last_ln).any(|i| !raw_lines[i].trim().is_empty());
    let should_uncomment = (first_ln..=last_ln)
        .filter(|&i| !any_nonblank || !raw_lines[i].trim().is_empty())
        .all(|i| raw_lines[i].trim_start().starts_with("--"));

    let shared_indent = if !should_uncomment && any_nonblank {
        (first_ln..=last_ln)
            .filter(|&i| !raw_lines[i].trim().is_empty())
            .map(|i| {
                raw_lines[i]
                    .bytes()
                    .take_while(|&b| b == b' ' || b == b'\t')
                    .count()
            })
            .min()
            .unwrap_or(0)
    } else {
        0
    };

    let mut updated_lines = Vec::with_capacity(raw_lines.len());
    let mut line_edits: Vec<(usize, isize)> = Vec::with_capacity(raw_lines.len());

    for (idx, &line) in raw_lines.iter().enumerate() {
        if idx < first_ln || idx > last_ln {
            updated_lines.push(line.to_owned());
            line_edits.push((0, 0));
            continue;
        }
        if should_uncomment {
            let lead = line.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
            let rest = &line[lead..];
            if let Some(stripped) = rest.strip_prefix("-- ") {
                updated_lines.push(format!("{}{}", &line[..lead], stripped));
                line_edits.push((lead, -3));
            } else if let Some(stripped) = rest.strip_prefix("--") {
                updated_lines.push(format!("{}{}", &line[..lead], stripped));
                line_edits.push((lead, -2));
            } else {
                updated_lines.push(line.to_owned());
                line_edits.push((0, 0));
            }
        } else if is_single || !line.trim().is_empty() {
            let col = shared_indent.min(line.len());
            let mut buf = String::with_capacity(line.len() + 3);
            buf.push_str(&line[..col]);
            buf.push_str("-- ");
            buf.push_str(&line[col..]);
            updated_lines.push(buf);
            line_edits.push((col, 3));
        } else {
            updated_lines.push(line.to_owned());
            line_edits.push((0, 0));
        }
    }

    let result_text = updated_lines.join("\n");
    let result_chars = result_text.chars().count();

    let remap = |char_pos: usize| -> usize {
        let ln = line_of_char(char_pos);
        let prior_delta: isize = line_edits[..ln].iter().map(|&(_, d)| d).sum();
        let (col_edit, delta) = line_edits[ln];
        let col = char_pos.saturating_sub(starts[ln]);
        let local_shift = if delta > 0 {
            if col >= col_edit { delta } else { 0 }
        } else if delta < 0 {
            let removed = (-delta) as usize;
            if col >= col_edit + removed {
                delta
            } else if col > col_edit {
                -((col - col_edit) as isize)
            } else {
                0
            }
        } else {
            0
        };
        ((char_pos as isize + prior_delta + local_shift).max(0) as usize).min(result_chars)
    };

    (result_text, remap(lo), remap(hi))
}

/// Returns the 1-based line number containing `byte_idx` in `text`.
fn line_of_byte(text: &str, byte_idx: usize) -> usize {
    let clamped = byte_idx.min(text.len());
    text.as_bytes()[..clamped]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

/// A highlighted layout job; the error line gets a red wavy-looking underline.
pub fn highlight(src: &str, error_line: Option<usize>, font: FontId) -> LayoutJob {
    highlight_with_matches(src, error_line, font, &[], None)
}

fn syntax_token_color(
    tok: Tok,
    pal: &crate::studio_ui::theme::ThemePalette,
    sc: &crate::studio_settings::ScriptColors,
    use_light_syntax: bool,
    type_col: Color32,
) -> Color32 {
    if use_light_syntax {
        match tok {
            Tok::Plain => pal.text,
            Tok::Keyword => Color32::from_rgb(180, 45, 110),
            Tok::Global => pal.accent,
            Tok::Str => Color32::from_rgb(24, 128, 72),
            Tok::Num => Color32::from_rgb(176, 98, 16),
            Tok::Comment => pal.text_dim,
            Tok::Op => pal.text_muted,
            Tok::Directive => Color32::from_rgb(138, 43, 180),
            Tok::Attribute => Color32::from_rgb(176, 108, 12),
            Tok::Type => Color32::from_rgb(16, 124, 148),
        }
    } else {
        match tok {
            Tok::Plain => sc.text,
            Tok::Keyword => sc.keyword,
            Tok::Global => sc.builtin,
            Tok::Str => sc.string,
            Tok::Num => sc.number,
            Tok::Comment => sc.comment,
            Tok::Op => sc.operator,
            Tok::Directive => Color32::from_rgb(198, 120, 221),
            Tok::Attribute => Color32::from_rgb(229, 192, 123),
            Tok::Type => type_col,
        }
    }
}

fn highlight_with_matches(
    src: &str,
    error_line: Option<usize>,
    font: FontId,
    matches: &[std::ops::Range<usize>],
    active_match: Option<usize>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let err_span = error_line.and_then(|l| line_range(src, l));
    let pal = crate::studio_ui::theme::current();
    let sc = crate::studio_settings::script_colors();
    let type_col =
        crate::studio_settings::color("Studio", "TypeColor", Color32::from_rgb(82, 139, 255));
    let default_dark_bg = Color32::from_rgb(32, 34, 39);
    let default_dark_text = Color32::from_rgb(188, 190, 200);
    let use_light_syntax =
        pal.is_light && sc.background == default_dark_bg && sc.text == default_dark_text;

    let active_bg = Color32::from_rgba_unmultiplied(
        pal.warning.r(),
        pal.warning.g(),
        pal.warning.b(),
        if pal.is_light { 135 } else { 115 },
    );
    let inactive_bg = Color32::from_rgba_unmultiplied(
        pal.warning.r(),
        pal.warning.g(),
        pal.warning.b(),
        if pal.is_light { 70 } else { 55 },
    );
    let err_bg = pal.danger.linear_multiply(0.14);

    let mut match_head = 0usize;
    let mut splits: Vec<usize> = Vec::with_capacity(8);

    for (span, tok) in tokenize(src) {
        let fg = syntax_token_color(tok, &pal, &sc, use_light_syntax, type_col);

        while match_head < matches.len() && matches[match_head].end <= span.start {
            match_head += 1;
        }

        splits.clear();
        splits.push(span.start);
        splits.push(span.end);
        if let Some(ref err) = err_span {
            if err.start > span.start && err.start < span.end {
                splits.push(err.start);
            }
            if err.end > span.start && err.end < span.end {
                splits.push(err.end);
            }
        }
        for m in &matches[match_head..] {
            if m.start >= span.end {
                break;
            }
            if m.start > span.start && m.start < span.end {
                splits.push(m.start);
            }
            if m.end > span.start && m.end < span.end {
                splits.push(m.end);
            }
        }
        splits.sort_unstable();
        splits.dedup();

        for seg in splits.windows(2) {
            let (a, z) = (seg[0], seg[1]);
            if a == z {
                continue;
            }
            let in_err = err_span
                .as_ref()
                .is_some_and(|e| e.start != e.end && a >= e.start && z <= e.end);
            let mut bg = if in_err { err_bg } else { Color32::TRANSPARENT };
            for (offset, m) in matches[match_head..].iter().enumerate() {
                if m.start >= z {
                    break;
                }
                if m.start != m.end && a >= m.start && z <= m.end {
                    let idx = match_head + offset;
                    bg = if active_match == Some(idx) {
                        active_bg
                    } else {
                        inactive_bg
                    };
                    break;
                }
            }
            job.append(
                &src[a..z],
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    color: fg,
                    italics: tok == Tok::Comment,
                    underline: if in_err {
                        Stroke::new(1.5, pal.danger)
                    } else {
                        Stroke::NONE
                    },
                    background: bg,
                    ..Default::default()
                },
            );
        }
    }
    job
}

// ------------------------------------------------------------------ state structs

#[derive(Default)]
struct AutocompleteState {
    open: bool,
    items: Vec<AcItem>,
    selected: usize,
    /// True once the user explicitly moves selection with arrow keys.
    user_navigated: bool,
    /// True when the typed token already matches a local identifier verbatim.
    exact_local_match: bool,
    replace_start: usize,
    /// Character cursor position for which `items` were computed.
    cursor: usize,
    /// Caret anchor coordinates for popup placement.
    caret_bottom: Option<egui::Pos2>,
    caret_top: Option<egui::Pos2>,
    /// Consecutive backspace edit count.
    consecutive_backspaces: u8,
    /// Suppresses automatic popup opening after 2+ consecutive backspaces until
    /// an identifier char is typed or the caret moves to a new word/line.
    suppressed_by_backspace: bool,
    suppressed_line: Option<usize>,
    suppressed_word_start: Option<usize>,
}

impl AutocompleteState {
    fn clear_suppression(&mut self) {
        self.suppressed_by_backspace = false;
        self.suppressed_line = None;
        self.suppressed_word_start = None;
    }

    fn cursor_line_and_word_start(text: &str, cursor: usize) -> (usize, usize) {
        let byte_pos = char_to_byte_clamped(text, cursor);
        let prefix = &text[..byte_pos];
        let line = prefix.as_bytes().iter().filter(|&&b| b == b'\n').count();
        let cur_chars = prefix.chars().count();
        let ident_tail = prefix.chars().rev().take_while(|&c| is_ident_char(c)).count();
        (line, cur_chars - ident_tail)
    }

    fn is_backspace_edit(
        prev_text: &str,
        prev_cursor: Option<usize>,
        new_text: &str,
        new_cursor: Option<usize>,
        backspace_key_pressed: bool,
    ) -> bool {
        if backspace_key_pressed && new_text.len() <= prev_text.len() {
            return true;
        }
        let (Some(pc), Some(nc)) = (prev_cursor, new_cursor) else {
            return false;
        };
        if nc >= pc || new_text.len() >= prev_text.len() {
            return false;
        }
        let (Some(prev_pc_b), Some(prev_nc_b), Some(new_nc_b)) = (
            char_to_byte_idx(prev_text, pc),
            char_to_byte_idx(prev_text, nc),
            char_to_byte_idx(new_text, nc),
        ) else {
            return false;
        };
        if prev_text[..prev_nc_b] != new_text[..new_nc_b] {
            return false;
        }
        let new_tail = &new_text[new_nc_b..];
        let prev_tail = &prev_text[prev_pc_b..];
        if prev_tail == new_tail {
            return true;
        }
        // Smart-pair backspace also removes the immediately following closing delimiter.
        prev_tail
            .chars()
            .next()
            .is_some_and(|ch| &prev_tail[ch.len_utf8()..] == new_tail)
    }

    fn record_edit(
        &mut self,
        prev_text: &str,
        prev_cursor: Option<usize>,
        new_text: &str,
        new_cursor: Option<usize>,
        backspace_key_pressed: bool,
    ) {
        if Self::is_backspace_edit(
            prev_text,
            prev_cursor,
            new_text,
            new_cursor,
            backspace_key_pressed,
        ) {
            self.consecutive_backspaces = self.consecutive_backspaces.saturating_add(1);
            if self.consecutive_backspaces >= 2 {
                self.suppressed_by_backspace = true;
                self.open = false;
                self.items.clear();
                self.user_navigated = false;
                self.exact_local_match = false;
                if let Some(cur) = new_cursor {
                    let (line, ws) = Self::cursor_line_and_word_start(new_text, cur);
                    self.suppressed_line = Some(line);
                    self.suppressed_word_start = Some(ws);
                }
            }
            return;
        }

        self.consecutive_backspaces = 0;
        if self.suppressed_by_backspace {
            let lift = new_cursor.is_some_and(|cur| {
                let byte_pos = char_to_byte_clamped(new_text, cur);
                let typed_ident = new_text[..byte_pos]
                    .chars()
                    .next_back()
                    .is_some_and(is_ident_char);
                let (line, ws) = Self::cursor_line_and_word_start(new_text, cur);
                typed_ident
                    || self.suppressed_line != Some(line)
                    || self.suppressed_word_start != Some(ws)
            });
            if lift {
                self.clear_suppression();
            }
        }
    }

    fn record_cursor_move(&mut self, text: &str, cursor: usize) {
        if cursor != self.cursor {
            self.consecutive_backspaces = 0;
        }
        if self.suppressed_by_backspace {
            let (line, ws) = Self::cursor_line_and_word_start(text, cursor);
            if self.suppressed_line != Some(line) || self.suppressed_word_start != Some(ws) {
                self.clear_suppression();
            }
        }
    }

    fn can_accept_on_enter_or_tab(&self) -> bool {
        self.open && !self.items.is_empty() && (!self.exact_local_match || self.user_navigated)
    }

    fn update_from_completions(
        &mut self,
        text: &str,
        cur: usize,
        ac_ctx: &AcContext,
        items: Vec<AcItem>,
        dynamic_locals: &[String],
    ) {
        let end_b = char_to_byte_clamped(text, cur);
        let start_b = char_to_byte_clamped(text, ac_ctx.replace_start).min(end_b);
        let typed = &text[start_b..end_b];
        let is_exact_local = !typed.is_empty()
            && (dynamic_locals.iter().any(|ident| ident == typed)
                || items
                    .iter()
                    .any(|it| it.kind == AcKind::Local && it.insert == typed));
        self.open = true;
        self.replace_start = ac_ctx.replace_start;
        self.cursor = cur;
        self.items = items;
        self.selected = 0;
        self.user_navigated = false;
        self.exact_local_match = is_exact_local;
    }
}

#[derive(Default, Clone)]
struct FindReplaceState {
    open: bool,
    show_replace: bool,
    query: String,
    replace: String,
    match_case: bool,
    active_match: usize,
    focus_find: bool,
    focus_replace: bool,
}

impl FindReplaceState {
    fn open_find_bar(&mut self) {
        self.open = true;
        self.show_replace = false;
        self.focus_find = true;
    }

    fn open_replace_bar(&mut self) {
        self.open = true;
        self.show_replace = true;
        if self.query.is_empty() {
            self.focus_find = true;
        } else {
            self.focus_replace = true;
        }
    }
}

#[derive(Default, Clone)]
struct GotoLineState {
    open: bool,
    input: String,
    focus_input: bool,
}

impl GotoLineState {
    fn open_bar(&mut self) {
        self.open = true;
        self.input.clear();
        self.focus_input = true;
    }
}

pub struct ScriptBuf {
    pub text: String,
    last_doc_source: String,
    pub error: Option<(usize, String)>,
    pub diagnostics: Vec<crate::luau_intellisense::ScriptDiagnostic>,
    diag_settings_sig: (bool, u32, bool, bool, bool),
    checked: Option<String>,
    edited: Instant,
    /// Plugins' ScriptEditorService analysis results (line, message) and
    /// autocomplete items (label, text) for the text they were made for.
    plugin_diags: Vec<(i64, String)>,
    plugin_checked: Option<String>,
    completions: Vec<(String, String)>,
    /// Built-in + merged Luau autocomplete popup state.
    ac: AutocompleteState,
    /// In-editor Find & Replace bar state.
    find: FindReplaceState,
    /// In-editor Go to Line bar state.
    goto_bar: GotoLineState,
    /// Pending toggle-comment action triggered externally (e.g. from menu bar).
    pending_toggle_comment: bool,
}

/// Action triggered from the top-bar (or fullscreen) Script Editor icon strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptBarAction {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    IndentTab,
    ToggleAutocomplete,
    ToggleFind,
    TogglePortrait,
    ToggleMaximize,
    SaveToEdit,
}

#[derive(Default)]
pub struct ScriptTabs {
    pub bufs: HashMap<Ref, ScriptBuf>,
    /// Pending action triggered from the top-bar Script Editor icon strip to be
    /// executed inside `script_tab_ui` on the same frame with preserved focus.
    pub pending_bar_action: Option<(Ref, ScriptBarAction)>,
    /// True on any frame where the pointer interacts with the top-bar Script
    /// Editor icon strip so `TextEdit` never surrenders focus or drops selection.
    pub top_bar_pointer_active: bool,
    /// Lines (1-based) to put the cursor on and scroll to once the tab
    /// draws (the profiler's "Open script at line N").
    pub goto: HashMap<Ref, usize>,
    /// Script currently maximized to fill the whole CentralPanel/screen.
    pub maximized: Option<Ref>,
    /// User's chosen orientation while actively editing a script
    /// (`true` = Portrait, `false` = Landscape).
    pub script_portrait: bool,
    /// Last orientation pushed to Android via `sync_orientation`.
    last_applied_portrait: Option<bool>,
    /// Portrait-only helper bar: when true, arrows and center-snap slider hold Shift to select text.
    pub portrait_select_mode: bool,
    /// Portrait-only helper bar: normalized offset in [-1.0, 1.0] for the spring-back cursor slider.
    pub portrait_slider_norm: f32,
    /// Portrait-only helper bar: accumulated fractional cursor steps while sliding.
    pub portrait_slide_accum: f32,
    /// Portrait-only helper bar: screen rect of the slider (registered in direct_drag).
    pub portrait_slider_rect: Option<egui::Rect>,
    /// Portrait-only helper bar: egui events queued for the next frame's raw_input_hook.
    pub portrait_queued_events: Vec<egui::Event>,
    /// True while the user is tapping/holding/dragging anything in the Portrait helper bar
    /// so Android never hides the soft keyboard during a bar button tap.
    pub portrait_bar_keep_kb: bool,
    /// Multi-frame hold counter keeping Gboard & editor focus alive across tap-release frames.
    pub portrait_bar_keep_kb_frames: u8,
    /// Brief status toast shown in the Script Editor toolbar: `(message, is_warning, created_at)`.
    pub save_toast: Option<(String, bool, Instant)>,
}

impl ScriptTabs {
    /// Opens the in-editor Find bar for script `r`.
    pub fn open_find(&mut self, r: Ref) {
        if let Some(buf) = self.bufs.get_mut(&r) {
            buf.find.open_find_bar();
            buf.goto_bar.open = false;
        }
    }

    /// Opens the in-editor Find & Replace bar for script `r`.
    pub fn open_replace(&mut self, r: Ref) {
        if let Some(buf) = self.bufs.get_mut(&r) {
            buf.find.open_replace_bar();
            buf.goto_bar.open = false;
        }
    }

    /// Opens the in-editor Go to Line bar for script `r`.
    pub fn open_goto_line(&mut self, r: Ref) {
        if let Some(buf) = self.bufs.get_mut(&r) {
            buf.goto_bar.open_bar();
        }
    }

    /// Queues a Toggle Comment action on the current line / selection for script `r`.
    pub fn toggle_comment(&mut self, r: Ref) {
        if let Some(buf) = self.bufs.get_mut(&r) {
            buf.pending_toggle_comment = true;
        }
    }
}


// ------------------------------------------------------------------ script editor vector icons & top-bar strip

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScriptIcon {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    IndentTab,
    Autocomplete,
    Find,
    OrientationPortrait,
    OrientationLandscape,
    Maximize,
    ExitMaximize,
    SaveToEdit,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    SelectMode,
}

/// Strictly partitions a single-row Script Editor header into non-overlapping
/// `[left_path_rect | right_controls_rect]` separated by `gap`.
pub(crate) fn script_header_partition(
    full: egui::Rect,
    raw_right_w: f32,
    gap: f32,
    min_left_w: f32,
) -> (egui::Rect, egui::Rect) {
    let max_right = (full.width() - min_left_w - gap).max(0.0);
    let right_w = raw_right_w.min(max_right).max(0.0);
    let right_min_x = (full.max.x - right_w).max(full.min.x);
    let right_rect = egui::Rect::from_min_max(egui::pos2(right_min_x, full.min.y), full.max);
    let left_max_x = if right_w > 0.0 {
        (right_rect.min.x - gap).max(full.min.x)
    } else {
        full.max.x
    };
    let left_rect = egui::Rect::from_min_max(full.min, egui::pos2(left_max_x, full.max.y));
    (left_rect, right_rect)
}

/// Computes the full-script `CCursorRange` for Select All (`None` when empty).
pub(crate) fn select_all_cursor_range(text: &str) -> Option<egui::text::CCursorRange> {
    let total_chars = text.chars().count();
    (total_chars > 0).then(|| {
        egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(total_chars),
        )
    })
}

fn paint_script_icon(p: &egui::Painter, rect: egui::Rect, icon: ScriptIcon, color: Color32) {
    let c = rect.center();
    let s = (rect.width().min(rect.height()) * 0.5).max(4.0);
    let st = Stroke::new((s * 0.21).clamp(1.3, 1.8), color);
    let thin = Stroke::new((s * 0.16).clamp(1.0, 1.4), color);
    let pt = |dx: f32, dy: f32| egui::pos2(c.x + dx * s, c.y + dy * s);

    match icon {
        ScriptIcon::Undo => {
            // Curved left-pointing undo arrow.
            p.line_segment([pt(-0.62, -0.18), pt(0.22, -0.18)], st);
            p.line_segment([pt(0.22, -0.18), pt(0.56, 0.02)], st);
            p.line_segment([pt(0.56, 0.02), pt(0.62, 0.34)], st);
            p.line_segment([pt(0.62, 0.34), pt(0.38, 0.58)], st);
            p.line_segment([pt(0.38, 0.58), pt(-0.18, 0.58)], st);
            // Arrowhead pointing left.
            p.line_segment([pt(-0.68, -0.18), pt(-0.26, -0.56)], st);
            p.line_segment([pt(-0.68, -0.18), pt(-0.26, 0.20)], st);
        }
        ScriptIcon::Redo => {
            // Curved right-pointing redo arrow.
            p.line_segment([pt(0.62, -0.18), pt(-0.22, -0.18)], st);
            p.line_segment([pt(-0.22, -0.18), pt(-0.56, 0.02)], st);
            p.line_segment([pt(-0.56, 0.02), pt(-0.62, 0.34)], st);
            p.line_segment([pt(-0.62, 0.34), pt(-0.38, 0.58)], st);
            p.line_segment([pt(-0.38, 0.58), pt(0.18, 0.58)], st);
            // Arrowhead pointing right.
            p.line_segment([pt(0.68, -0.18), pt(0.26, -0.56)], st);
            p.line_segment([pt(0.68, -0.18), pt(0.26, 0.20)], st);
        }
        ScriptIcon::Cut => {
            // Two scissor rings + crossed blades.
            p.circle_stroke(pt(-0.42, 0.46), s * 0.24, thin);
            p.circle_stroke(pt(0.42, 0.46), s * 0.24, thin);
            p.line_segment([pt(-0.26, 0.26), pt(0.48, -0.62)], st);
            p.line_segment([pt(0.26, 0.26), pt(-0.48, -0.62)], st);
        }
        ScriptIcon::Copy => {
            // Back page + front overlapping page.
            let back = egui::Rect::from_min_max(pt(-0.58, -0.64), pt(0.22, 0.28));
            let front = egui::Rect::from_min_max(pt(-0.18, -0.24), pt(0.62, 0.68));
            p.line_segment([back.left_top(), back.right_top()], thin);
            p.line_segment([back.left_top(), back.left_bottom()], thin);
            p.line_segment([back.left_bottom(), pt(-0.18, 0.28)], thin);
            p.line_segment([back.right_top(), pt(0.22, -0.24)], thin);
            p.rect_stroke(front, 1.5, st, egui::StrokeKind::Middle);
        }
        ScriptIcon::Paste => {
            // Clipboard body + top clip + two text lines.
            let board = egui::Rect::from_min_max(pt(-0.56, -0.44), pt(0.56, 0.72));
            p.rect_stroke(board, 2.0, st, egui::StrokeKind::Middle);
            let clip = egui::Rect::from_min_max(pt(-0.26, -0.68), pt(0.26, -0.34));
            p.rect_stroke(clip, 1.5, thin, egui::StrokeKind::Middle);
            p.line_segment([pt(-0.28, 0.04), pt(0.28, 0.04)], thin);
            p.line_segment([pt(-0.28, 0.34), pt(0.18, 0.34)], thin);
        }
        ScriptIcon::IndentTab => {
            // Arrow pointing right to a vertical tab-stop bar (`->|`).
            p.line_segment([pt(-0.66, 0.0), pt(0.28, 0.0)], st);
            p.line_segment([pt(0.28, 0.0), pt(-0.04, -0.34)], st);
            p.line_segment([pt(0.28, 0.0), pt(-0.04, 0.34)], st);
            p.line_segment([pt(0.56, -0.54), pt(0.56, 0.54)], st);
        }
        ScriptIcon::Autocomplete => {
            // Crisp 4-point IntelliSense sparkle + code chevron.
            p.line_segment([pt(0.0, -0.72), pt(0.18, -0.18)], thin);
            p.line_segment([pt(0.18, -0.18), pt(0.72, 0.0)], thin);
            p.line_segment([pt(0.72, 0.0), pt(0.18, 0.18)], thin);
            p.line_segment([pt(0.18, 0.18), pt(0.0, 0.72)], thin);
            p.line_segment([pt(0.0, 0.72), pt(-0.18, 0.18)], thin);
            p.line_segment([pt(-0.18, 0.18), pt(-0.72, 0.0)], thin);
            p.line_segment([pt(-0.72, 0.0), pt(-0.18, -0.18)], thin);
            p.line_segment([pt(-0.18, -0.18), pt(0.0, -0.72)], thin);
            p.circle_filled(pt(0.0, 0.0), (s * 0.14).max(1.2), color);
        }
        ScriptIcon::Find => {
            // Magnifying glass circle + angled handle.
            p.circle_stroke(pt(-0.14, -0.14), s * 0.44, st);
            p.line_segment([pt(0.18, 0.18), pt(0.64, 0.64)], st);
        }
        ScriptIcon::OrientationPortrait => {
            // Upright phone silhouette (click to switch to Landscape).
            let phone = egui::Rect::from_min_max(pt(-0.38, -0.68), pt(0.38, 0.68));
            p.rect_stroke(phone, 2.0, st, egui::StrokeKind::Middle);
            p.line_segment([pt(-0.12, 0.46), pt(0.12, 0.46)], thin);
        }
        ScriptIcon::OrientationLandscape => {
            // Horizontal phone silhouette + tiny rotate cue (click to switch to Portrait).
            let phone = egui::Rect::from_min_max(pt(-0.68, -0.38), pt(0.68, 0.38));
            p.rect_stroke(phone, 2.0, st, egui::StrokeKind::Middle);
            p.line_segment([pt(0.46, -0.12), pt(0.46, 0.12)], thin);
        }
        ScriptIcon::Maximize => {
            // Four outward corner brackets.
            let k = 0.64;
            let a = 0.36;
            p.line_segment([pt(-k, -k), pt(-k + a, -k)], st);
            p.line_segment([pt(-k, -k), pt(-k, -k + a)], st);
            p.line_segment([pt(k, -k), pt(k - a, -k)], st);
            p.line_segment([pt(k, -k), pt(k, -k + a)], st);
            p.line_segment([pt(-k, k), pt(-k + a, k)], st);
            p.line_segment([pt(-k, k), pt(-k, k - a)], st);
            p.line_segment([pt(k, k), pt(k - a, k)], st);
            p.line_segment([pt(k, k), pt(k, k - a)], st);
        }
        ScriptIcon::ExitMaximize => {
            // Four inward corner brackets.
            let i = 0.22;
            let o = 0.66;
            // Top-left inward
            p.line_segment([pt(-i, -i), pt(-o, -i)], st);
            p.line_segment([pt(-i, -i), pt(-i, -o)], st);
            // Top-right inward
            p.line_segment([pt(i, -i), pt(o, -i)], st);
            p.line_segment([pt(i, -i), pt(i, -o)], st);
            // Bottom-left inward
            p.line_segment([pt(-i, i), pt(-o, i)], st);
            p.line_segment([pt(-i, i), pt(-i, o)], st);
            // Bottom-right inward
            p.line_segment([pt(i, i), pt(o, i)], st);
            p.line_segment([pt(i, i), pt(i, o)], st);
        }
        ScriptIcon::SaveToEdit => {
            // Floppy diskette silhouette.
            let body = egui::Rect::from_min_max(pt(-0.62, -0.62), pt(0.62, 0.62));
            p.rect_stroke(body, 1.5, st, egui::StrokeKind::Middle);
            let top = egui::Rect::from_min_max(pt(-0.34, -0.62), pt(0.28, -0.14));
            p.rect_stroke(top, 0.5, thin, egui::StrokeKind::Middle);
            let bot = egui::Rect::from_min_max(pt(-0.36, 0.14), pt(0.36, 0.62));
            p.rect_stroke(bot, 0.5, thin, egui::StrokeKind::Middle);
        }
        ScriptIcon::ArrowLeft => {
            p.line_segment([pt(0.24, -0.48), pt(-0.30, 0.0)], st);
            p.line_segment([pt(-0.30, 0.0), pt(0.24, 0.48)], st);
        }
        ScriptIcon::ArrowRight => {
            p.line_segment([pt(-0.24, -0.48), pt(0.30, 0.0)], st);
            p.line_segment([pt(0.30, 0.0), pt(-0.24, 0.48)], st);
        }
        ScriptIcon::ArrowUp => {
            p.line_segment([pt(-0.48, 0.24), pt(0.0, -0.30)], st);
            p.line_segment([pt(0.0, -0.30), pt(0.48, 0.24)], st);
        }
        ScriptIcon::ArrowDown => {
            p.line_segment([pt(-0.48, -0.24), pt(0.0, 0.30)], st);
            p.line_segment([pt(0.0, 0.30), pt(0.48, -0.24)], st);
        }
        ScriptIcon::SelectMode => {
            // Highlight bar + I-beam caret.
            let hi = egui::Rect::from_min_max(pt(-0.56, -0.38), pt(0.16, 0.38));
            p.rect_filled(hi, 1.5, color.gamma_multiply(0.35));
            p.rect_stroke(hi, 1.5, thin, egui::StrokeKind::Middle);
            p.line_segment([pt(0.44, -0.56), pt(0.44, 0.56)], st);
            p.line_segment([pt(0.26, -0.56), pt(0.62, -0.56)], thin);
            p.line_segment([pt(0.26, 0.56), pt(0.62, 0.56)], thin);
        }
    }
}

fn script_icon_button(
    ui: &mut egui::Ui,
    icon: ScriptIcon,
    tooltip: &str,
    active: bool,
    enabled: bool,
    solid_accent: bool,
    size: egui::Vec2,
) -> egui::Response {
    let pal = crate::studio_ui::theme::current();
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let radius = egui::CornerRadius::same(6);
    if solid_accent && enabled {
        ui.painter().rect_filled(rect, radius, pal.accent);
    } else if active && enabled {
        ui.painter().rect_filled(rect, radius, pal.tab_active);
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, pal.accent),
            egui::StrokeKind::Inside,
        );
    } else if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, radius, pal.hover);
    }
    let icon_col = if !enabled {
        pal.text_dim.gamma_multiply(0.45)
    } else if solid_accent {
        pal.text_on_accent
    } else if active {
        pal.accent
    } else {
        pal.text
    };
    let icon_rect = egui::Rect::from_center_size(
        rect.center(),
        egui::Vec2::splat((size.y - 10.0).clamp(13.0, 16.0)),
    );
    paint_script_icon(ui.painter(), icon_rect, icon, icon_col);
    let resp = if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.on_hover_text(tooltip)
}

fn script_bar_divider(ui: &mut egui::Ui, h: f32) {
    let pal = crate::studio_ui::theme::current();
    let (r, _) = ui.allocate_exact_size(egui::vec2(1.0, h), egui::Sense::hover());
    ui.painter().rect_filled(r, 0.0, pal.divider);
}

fn apply_android_orientation(portrait: bool) {
    #[cfg(target_os = "android")]
    crate::android::orientation::set_portrait(portrait);
    #[cfg(not(target_os = "android"))]
    let _ = portrait;
}

impl Editor {
    /// Returns `true` when a Script Editor tab is currently maximized to
    /// fullscreen (and not suppressed by an active Playtest).
    pub fn is_script_maximized(&self) -> bool {
        self.maximized_script().is_some()
    }

    /// Returns the maximized script `Ref` if fullscreen Script Editor mode is
    /// active and the script still exists in the current DataModel.
    pub fn maximized_script(&self) -> Option<Ref> {
        if self.game.play.is_some() {
            return None;
        }
        self.scripts
            .maximized
            .filter(|&r| self.game.doc.dom.get_by_ref(r).is_some())
    }

    /// Explicitly sets or clears fullscreen Script Editor mode.
    pub fn set_script_maximized(&mut self, script: Option<Ref>) {
        self.scripts.maximized = script;
    }

    /// Renders the maximized Script Editor filling the provided `ui` (typically
    /// a fullscreen `CentralPanel` in `src/app.rs`). Returns `true` if a
    /// maximized script was rendered.
    pub fn maximized_script_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(r) = self.maximized_script() else {
            if self.game.play.is_none() {
                self.scripts.maximized = None;
            }
            return false;
        };
        self.script_tab_ui(ui, r);
        true
    }

    /// Returns whether the user prefers Portrait orientation while scripting.
    pub fn is_script_portrait(&self) -> bool {
        self.scripts.script_portrait
    }

    /// Updates the desired Script Editor orientation preference.
    pub fn set_script_portrait(&mut self, portrait: bool) {
        self.scripts.script_portrait = portrait;
    }

    /// Synchronizes Android screen orientation with Script Editor activity:
    /// automatically locks back to Landscape (`set_portrait(false)`) whenever
    /// the user is NOT actively in the Script Editor (e.g. switches to the 3D
    /// viewport, closes/minimizes the script tab, or starts Playtest), and
    /// restores the user's chosen orientation when actively scripting.
    pub fn sync_orientation(&mut self, script_editor_active: bool) {
        let want_portrait =
            script_editor_active && self.game.play.is_none() && self.scripts.script_portrait;
        if self.scripts.last_applied_portrait != Some(want_portrait) {
            self.scripts.last_applied_portrait = Some(want_portrait);
            apply_android_orientation(want_portrait);
        }
    }

    /// Returns the currently active script tab's `Ref` if one is open and
    /// present in the current DataModel.
    pub fn active_script_tab(&self) -> Option<Ref> {
        self.maximized_script()
            .or_else(crate::plugin_host::script_docs::active)
            .filter(|&r| self.game.doc.dom.get_by_ref(r).is_some())
    }

    fn ensure_script_buf(&mut self, r: Ref) {
        if self.scripts.bufs.contains_key(&r) {
            return;
        }
        let source = match self.game.doc.prop(r, "Source") {
            Some(Variant::String(s)) => s,
            _ => String::new(),
        };
        self.scripts.bufs.insert(
            r,
            ScriptBuf {
                text: source.clone(),
                last_doc_source: source,
                error: None,
                diagnostics: Vec::new(),
                diag_settings_sig: (true, 0, true, true, true),
                checked: None,
                edited: Instant::now(),
                plugin_diags: Vec::new(),
                plugin_checked: None,
                completions: Vec::new(),
                ac: AutocompleteState::default(),
                find: FindReplaceState::default(),
                goto_bar: GotoLineState::default(),
                pending_toggle_comment: false,
            },
        );
    }

    /// Opens the in-editor Find bar for the active script tab.
    pub fn open_find(&mut self) {
        if let Some(r) = self.active_script_tab() {
            self.ensure_script_buf(r);
            self.scripts.open_find(r);
        }
    }

    /// Opens the in-editor Find & Replace bar for the active script tab.
    pub fn open_replace(&mut self) {
        if let Some(r) = self.active_script_tab() {
            self.ensure_script_buf(r);
            self.scripts.open_replace(r);
        }
    }

    /// Opens the in-editor Go to Line bar for the active script tab.
    pub fn open_goto_line(&mut self) {
        if let Some(r) = self.active_script_tab() {
            self.ensure_script_buf(r);
            self.scripts.open_goto_line(r);
        }
    }

    /// Toggles `-- ` comments on the active script tab's current line or selection.
    pub fn toggle_comment(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.active_script_tab() {
            self.ensure_script_buf(r);
            self.scripts.toggle_comment(r);
            ctx.request_repaint();
        }
    }

    pub fn script_title(&self, r: Ref) -> String {
        match self.game.doc.dom.get_by_ref(r) {
            Some(i) => i.name.clone(),
            None => "Script".to_string(),
        }
    }

    /// Persists edits made to script `r` during Playtest back into the saved
    /// Edit DataModel (`play_saved_doc`), matching by `Ref` or hierarchical path
    /// (including StarterPlayerScripts / StarterGui / StarterPack /
    /// StarterCharacterScripts runtime clones).
    pub fn save_playtest_script_to_edit(&mut self, r: Ref) -> bool {
        if self.game.play.is_none() {
            return false;
        }

        let source_text = self
            .scripts
            .bufs
            .get(&r)
            .map(|b| b.text.clone())
            .or_else(|| match self.game.doc.prop(r, "Source") {
                Some(Variant::String(s)) => Some(s),
                _ => None,
            })
            .or_else(|| {
                self.game
                    .play_saved_doc()
                    .and_then(|d| match d.prop(r, "Source") {
                        Some(Variant::String(s)) => Some(s),
                        _ => None,
                    })
            });

        let Some(source_text) = source_text else {
            let msg = "Could not read script source to save to Edit mode".to_owned();
            self.scripts.save_toast = Some((msg.clone(), true, Instant::now()));
            self.warn(msg);
            return false;
        };

        // Sync live Playtest DataModel with the active editor buffer if needed.
        if self.game.doc.dom.get_by_ref(r).is_some() {
            let live_matches = matches!(
                self.game.doc.prop(r, "Source"),
                Some(Variant::String(ref cur)) if cur == &source_text
            );
            if !live_matches {
                self.game.doc.set_props(
                    "Edit script",
                    vec![(
                        r,
                        rbx_dom_weak::ustr("Source"),
                        Variant::String(source_text.clone()),
                    )],
                    Some(format!("source:{r:?}")),
                );
                if let Some(buf) = self.scripts.bufs.get_mut(&r) {
                    buf.last_doc_source = source_text.clone();
                }
            }
        }

        let lookup = ScriptLookupInfo::from_doc(&self.game.doc, r);
        let outcome = match self.game.play_saved_doc_mut() {
            Some(edit_doc) => save_script_source_with_lookup(edit_doc, &lookup, &source_text),
            None => Err("Edit DataModel is unavailable".to_owned()),
        };

        match outcome {
            Ok((_edit_ref, name)) => {
                let msg = format!("Saved {name} to Edit mode");
                self.scripts.save_toast = Some((msg.clone(), false, Instant::now()));
                self.info(msg);
                true
            }
            Err(err) => {
                self.scripts.save_toast = Some((err.clone(), true, Instant::now()));
                self.warn(err);
                false
            }
        }
    }

    /// Estimated pixel width of `script_top_bar_icons` (used by `studio_top_row`
    /// Zone 2 centering and overflow scroll).
    pub fn script_top_bar_width(&self) -> f32 {
        let btn_w: f32 = if cfg!(target_os = "android") { 27.0 } else { 26.0 };
        let gap: f32 = 3.0;
        let is_playing = self.game.play.is_some();
        // 10 core buttons (Undo, Redo | Cut, Copy, Paste, Tab | AC, Find, Orient, Full) + optional Save.
        let count: usize = if is_playing { 11 } else { 10 };
        let dividers: f32 = 2.0 * (1.0 + gap * 2.0);
        count as f32 * btn_w + (count.saturating_sub(1)) as f32 * gap + dividers
    }

    /// Renders all Script Editor controls as crisp, compact icon-only buttons
    /// in the top bar (when docked) or the fullscreen header (when maximized).
    /// Tapping any button preserves `TextEdit` focus and selection cleanly.
    pub fn script_top_bar_icons(&mut self, ui: &mut egui::Ui, r: Ref, in_fullscreen: bool) {
        let editor_id = egui::Id::new(("script_text", r));
        let te_state = egui::TextEdit::load_state(ui.ctx(), editor_id);
        let text_snap = self
            .scripts
            .bufs
            .get(&r)
            .map(|b| b.text.as_str())
            .unwrap_or("");
        let total_chars = text_snap.chars().count();
        let cur_range = te_state
            .as_ref()
            .and_then(|s| s.cursor.char_range())
            .unwrap_or_else(|| egui::text::CCursorRange::one(egui::text::CCursor::new(total_chars)));
        let has_selection = !cur_range.is_empty();
        let (can_undo, can_redo) = if let Some(ref st) = te_state {
            let snap = (cur_range, text_snap.to_string());
            let u = st.undoer();
            (u.has_undo(&snap), u.has_redo(&snap))
        } else {
            (false, false)
        };
        let ac_enabled = crate::studio_settings::flag("Script Editor", "Autocomplete", true);
        let find_open = self.scripts.bufs.get(&r).is_some_and(|b| b.find.open);
        let is_portrait = self.scripts.script_portrait;
        let is_maximized = in_fullscreen || self.scripts.maximized == Some(r);
        let is_playing = self.game.play.is_some();

        let btn_size = if cfg!(target_os = "android") {
            egui::vec2(27.0, 26.0)
        } else {
            egui::vec2(26.0, 24.0)
        };
        let mut triggered: Option<ScriptBarAction> = None;

        let strip_resp = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;

            if script_icon_button(ui, ScriptIcon::Undo, "Undo", false, can_undo, false, btn_size).clicked() {
                triggered = Some(ScriptBarAction::Undo);
            }
            if script_icon_button(ui, ScriptIcon::Redo, "Redo", false, can_redo, false, btn_size).clicked() {
                triggered = Some(ScriptBarAction::Redo);
            }

            script_bar_divider(ui, 16.0);

            if script_icon_button(ui, ScriptIcon::Cut, "Cut", false, has_selection, false, btn_size).clicked() {
                triggered = Some(ScriptBarAction::Cut);
            }
            if script_icon_button(ui, ScriptIcon::Copy, "Copy", false, has_selection, false, btn_size).clicked() {
                triggered = Some(ScriptBarAction::Copy);
            }
            if script_icon_button(ui, ScriptIcon::Paste, "Paste", false, true, false, btn_size).clicked() {
                triggered = Some(ScriptBarAction::Paste);
            }
            if script_icon_button(ui, ScriptIcon::IndentTab, "Insert 4-space Tab", false, true, false, btn_size).clicked() {
                triggered = Some(ScriptBarAction::IndentTab);
            }

            script_bar_divider(ui, 16.0);

            let ac_tip = if ac_enabled {
                "Autocomplete: On (click to disable)"
            } else {
                "Autocomplete: Off (click to enable)"
            };
            if script_icon_button(ui, ScriptIcon::Autocomplete, ac_tip, ac_enabled, true, false, btn_size).clicked() {
                triggered = Some(ScriptBarAction::ToggleAutocomplete);
            }
            if script_icon_button(ui, ScriptIcon::Find, "Find & Replace", find_open, true, false, btn_size).clicked() {
                triggered = Some(ScriptBarAction::ToggleFind);
            }
            let orient_icon = if is_portrait {
                ScriptIcon::OrientationPortrait
            } else {
                ScriptIcon::OrientationLandscape
            };
            let orient_tip = if is_portrait {
                "Portrait Mode (click for Landscape)"
            } else {
                "Landscape Mode (click for Portrait)"
            };
            if script_icon_button(ui, orient_icon, orient_tip, is_portrait, true, false, btn_size).clicked() {
                triggered = Some(ScriptBarAction::TogglePortrait);
            }
            let max_icon = if is_maximized {
                ScriptIcon::ExitMaximize
            } else {
                ScriptIcon::Maximize
            };
            let max_tip = if is_maximized {
                "Exit Fullscreen"
            } else {
                "Maximize Script Editor"
            };
            if script_icon_button(ui, max_icon, max_tip, is_maximized, true, false, btn_size).clicked() {
                triggered = Some(ScriptBarAction::ToggleMaximize);
            }
            if is_playing {
                if script_icon_button(
                    ui,
                    ScriptIcon::SaveToEdit,
                    "Save script edits back to Edit mode",
                    false,
                    true,
                    true,
                    btn_size,
                )
                .clicked()
                {
                    triggered = Some(ScriptBarAction::SaveToEdit);
                }
            }
        });

        let strip_rect = strip_resp.response.rect;
        let pointer_in_strip = ui.ctx().input(|i| {
            (i.pointer.any_down()
                || i.pointer.any_pressed()
                || i.pointer.any_released()
                || i.pointer.any_click())
                && i.pointer
                    .interact_pos()
                    .or_else(|| i.pointer.hover_pos())
                    .is_some_and(|p| strip_rect.expand(12.0).contains(p))
        });

        if let Some(action) = triggered {
            self.scripts.pending_bar_action = Some((r, action));
            let is_edit_action = matches!(
                action,
                ScriptBarAction::Undo
                    | ScriptBarAction::Redo
                    | ScriptBarAction::Cut
                    | ScriptBarAction::Copy
                    | ScriptBarAction::Paste
                    | ScriptBarAction::SelectAll
                    | ScriptBarAction::IndentTab
            );
            if is_edit_action {
                self.scripts.top_bar_pointer_active = true;
                self.scripts.portrait_bar_keep_kb_frames = 12;
            }
            ui.ctx().request_repaint();
        } else if pointer_in_strip {
            self.scripts.top_bar_pointer_active = true;
            self.scripts.portrait_bar_keep_kb_frames = 12;
        }
    }

    pub fn script_tab_ui(&mut self, ui: &mut egui::Ui, r: Ref) {
        // If a script tab was opened in Edit mode before starting Playtest,
        // seamlessly resolve it to its live Playtest counterpart by path.
        let r = if self.game.doc.dom.get_by_ref(r).is_none() {
            self.game
                .play_saved_doc()
                .and_then(|edit_doc| find_matching_script_in_edit_doc(edit_doc, &self.game.doc, r))
                .unwrap_or(r)
        } else {
            r
        };
        self.live_draft_toolbar(ui, r);
        let Some(inst) = self.game.doc.dom.get_by_ref(r) else {
            ui.add_space(12.0);
            let pal = crate::studio_ui::theme::current();
            ui.label(RichText::new("This script is not in the DataModel being shown (it may belong to the edit copy while playing).").color(pal.text_dim));
            return;
        };
        let class = inst.class.to_string();
        let source = match self.game.doc.prop(r, "Source") {
            Some(Variant::String(s)) => s,
            _ => String::new(),
        };
        let full_name = self.full_name(r);
        let follow_live_source = self.live_script_has_draft(r) == Some(false);
        // A tab on screen is an open ScriptEditorService document.
        if !crate::plugin_host::script_docs::is_open(r) {
            crate::plugin_host::script_docs::open(r, None, true);
        }
        let buf = self.scripts.bufs.entry(r).or_insert_with(|| ScriptBuf {
            text: source.clone(),
            last_doc_source: source.clone(),
            error: None,
            diagnostics: Vec::new(),
            diag_settings_sig: (true, 0, true, true, true),
            checked: None,
            edited: Instant::now(),
            plugin_diags: Vec::new(),
            plugin_checked: None,
            completions: Vec::new(),
            ac: AutocompleteState::default(),
            find: FindReplaceState::default(),
            goto_bar: GotoLineState::default(),
            pending_toggle_comment: false,
        });
        let editor_id = egui::Id::new(("script_text", r));
        let goto = self.scripts.goto.get(&r).copied();
        let find_id = egui::Id::new(("script_find_input", r));
        let replace_id = egui::Id::new(("script_replace_input", r));
        let goto_id = egui::Id::new(("script_goto_input", r));
        let focused = ui.ctx().memory(|m| m.has_focus(editor_id));
        let any_script_focus = focused
            || ui.ctx().memory(|m| {
                m.has_focus(find_id) || m.has_focus(replace_id) || m.has_focus(goto_id)
            });
        if any_script_focus {
            crate::plugin_host::script_docs::set_active(Some(r));
        }
        // Undo/redo, plugin edit, or Team Create change elsewhere: follow the document,
        // even while focused when the DataModel's Source diverged from our last seen doc source.
        if source != buf.last_doc_source || ((!focused || follow_live_source) && buf.text != source) {
            buf.text = source.clone();
            buf.last_doc_source = source.clone();
            buf.checked = None;
            buf.ac.open = false;
        }
        let enable_analysis = crate::studio_settings::flag("Studio", "Enable Script Analysis", true);
        let default_mode_idx = match crate::studio_settings::get("Studio", "DefaultTypeCheckMode") {
            Some(crate::studio_settings::Val::Enum(v)) => v,
            _ => 0,
        };
        let enable_type_checking = crate::studio_settings::flag("Studio", "EnableLuauTypeChecking", true);
        let enable_unused_lint = crate::studio_settings::flag("Studio", "EnableUnusedLocalLint", true);
        let enable_deprecated_lint = crate::studio_settings::flag("Studio", "EnableDeprecatedApiLint", true);
        let diag_sig = (
            enable_analysis,
            default_mode_idx,
            enable_type_checking,
            enable_unused_lint,
            enable_deprecated_lint,
        );
        let needs_recheck = buf.checked.as_deref() != Some(buf.text.as_str())
            || buf.diag_settings_sig != diag_sig;
        if needs_recheck && (buf.diag_settings_sig != diag_sig || buf.edited.elapsed() > Duration::from_millis(250)) {
            if enable_analysis {
                let default_mode = match default_mode_idx {
                    1 => crate::luau_intellisense::LuauTypeMode::Strict,
                    2 => crate::luau_intellisense::LuauTypeMode::Nocheck,
                    _ => crate::luau_intellisense::LuauTypeMode::Nonstrict,
                };
                let opts = crate::luau_intellisense::AnalysisOptions {
                    default_mode,
                    enable_type_checking,
                    enable_unused_local_lint: enable_unused_lint,
                    enable_deprecated_api_lint: enable_deprecated_lint,
                    enable_local_shadow_lint: true,
                };
                let diags = crate::luau_intellisense::analyze_script_with_options(&buf.text, &full_name, opts);
                buf.error = diags
                    .iter()
                    .find(|d| d.code == "E001")
                    .map(|d| (d.line, d.message.clone()));
                buf.diagnostics = diags;
            } else {
                buf.error = runtime::check_syntax(&buf.text, &full_name);
                buf.diagnostics.clear();
            }
            buf.checked = Some(buf.text.clone());
            buf.diag_settings_sig = diag_sig;
        }
        // Plugins' script analysis callbacks (ScriptEditorService), once
        // typing pauses too.
        let analyze = buf.plugin_checked.as_deref() != Some(buf.text.as_str())
            && buf.edited.elapsed() > Duration::from_millis(250);
        if analyze {
            buf.plugin_checked = Some(buf.text.clone());
            let diags = self
                .plugins
                .with_edit(&mut self.game.doc, |rt| {
                    let lua = &rt.lua;
                    if crate::plugin_host::api::script_editor::has_callbacks(lua).1 {
                        crate::plugin_host::api::script_editor::analyze(lua, r).unwrap_or_default()
                    } else {
                        Vec::new()
                    }
                })
                .unwrap_or_default();
            if let Some(b) = self.scripts.bufs.get_mut(&r) {
                b.plugin_diags = diags;
            }
        }

        let is_playing = self.game.play.is_some();
        let is_maximized = self.scripts.maximized == Some(r);
        let is_portrait = self.scripts.script_portrait;
        let mut toggle_maximize = false;
        let mut toggle_portrait = false;
        let mut save_to_edit = false;
        let active_toast = self
            .scripts
            .save_toast
            .as_ref()
            .filter(|(_, _, t)| t.elapsed() < Duration::from_secs(4))
            .map(|(m, is_warn, _)| (m.clone(), *is_warn));
        if active_toast.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        } else if self.scripts.save_toast.is_some() {
            self.scripts.save_toast = None;
        }

        let pal = crate::studio_ui::theme::current();
        let Some(buf) = self.scripts.bufs.get_mut(&r) else { return };

        // Ultra-slim Script Editor header:
        // - Docked mode: ZERO action buttons inside the pane (all actions live in
        //   the top studio bar) — strictly clipped left path + compact right status.
        // - Fullscreen mode: single sleek 32px row with clipped left path + right
        //   icon-only strip (since the main studio chrome is hidden when maximized).
        let header_h = if is_maximized { 30.0 } else { 20.0 };
        let err_count = buf
            .diagnostics
            .iter()
            .filter(|d| d.severity == crate::luau_intellisense::ScriptDiagSeverity::Error)
            .count();
        let warn_count = buf
            .diagnostics
            .iter()
            .filter(|d| d.severity == crate::luau_intellisense::ScriptDiagSeverity::Warning)
            .count();
        let line_count = buf.text.lines().count().max(1);
        let syntax_err_msg = buf.error.as_ref().map(|(_, m)| m.clone());
        let diag_preview: Vec<(usize, String, String, bool)> = buf
            .diagnostics
            .iter()
            .take(12)
            .map(|d| {
                (
                    d.line,
                    d.code.to_string(),
                    d.message.clone(),
                    d.severity == crate::luau_intellisense::ScriptDiagSeverity::Error,
                )
            })
            .collect();
        let diag_total = buf.diagnostics.len();

        let _ = buf;
        egui::Frame::new()
            .fill(pal.bar)
            .inner_margin(egui::Margin::symmetric(8, if is_maximized { 3 } else { 2 }))
            .show(ui, |ui| {
                let (row_rect, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width().max(1.0), header_h),
                    egui::Sense::hover(),
                );
                let right_needed_w = if is_maximized {
                    self.script_top_bar_width() + 4.0
                } else {
                    let mut rw = 36.0; // "{lines}L"
                    if err_count > 0 || warn_count > 0 {
                        rw += 62.0;
                    } else if syntax_err_msg.is_some() {
                        rw += 28.0;
                    } else {
                        rw += 20.0;
                    }
                    if active_toast.is_some() {
                        rw += 140.0;
                    }
                    rw
                };
                let min_left_w = if is_maximized { 88.0 } else { 96.0 };
                let (left_rect, right_rect) =
                    script_header_partition(row_rect, right_needed_w, 8.0, min_left_w);

                // Strictly clipped left zone: class icon + ellipsized script path.
                ui.scope_builder(egui::UiBuilder::new().max_rect(left_rect), |ui| {
                    ui.set_clip_rect(left_rect.intersect(ui.clip_rect()));
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        icons::class_icon(ui, &class, 14.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&full_name)
                                    .size(12.0)
                                    .strong()
                                    .color(pal.text),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&full_name);
                    });
                });

                // Strictly clipped right zone: either compact status badges (docked)
                // or the icon-only Script Editor strip (fullscreen).
                if right_rect.width() > 4.0 {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(right_rect), |ui| {
                        ui.set_clip_rect(right_rect.intersect(ui.clip_rect()));
                        if is_maximized {
                            let strip_w = self.script_top_bar_width();
                            if strip_w <= right_rect.width() + 0.5 {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    self.script_top_bar_icons(ui, r, true);
                                });
                            } else {
                                egui::ScrollArea::horizontal()
                                    .id_salt(("script_fullscreen_top_icons", r))
                                    .max_width(right_rect.width())
                                    .max_height(header_h)
                                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                                    .show(ui, |ui| {
                                        ui.horizontal_centered(|ui| {
                                            self.script_top_bar_icons(ui, r, true);
                                        });
                                    });
                            }
                        } else {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if err_count > 0 || warn_count > 0 {
                                    let (pill_bg, pill_fg, pill_text) = if err_count > 0 && warn_count > 0 {
                                        (
                                            Color32::from_rgba_unmultiplied(pal.danger.r(), pal.danger.g(), pal.danger.b(), 36),
                                            pal.danger,
                                            format!("{err_count}E · {warn_count}W"),
                                        )
                                    } else if err_count > 0 {
                                        (
                                            Color32::from_rgba_unmultiplied(pal.danger.r(), pal.danger.g(), pal.danger.b(), 36),
                                            pal.danger,
                                            format!("{err_count}E"),
                                        )
                                    } else {
                                        (
                                            Color32::from_rgba_unmultiplied(pal.warning.r(), pal.warning.g(), pal.warning.b(), 36),
                                            pal.warning,
                                            format!("{warn_count}W"),
                                        )
                                    };
                                    let pill_resp = egui::Frame::new()
                                        .fill(pill_bg)
                                        .stroke(Stroke::new(1.0, pill_fg))
                                        .corner_radius(egui::CornerRadius::same(8))
                                        .inner_margin(egui::Margin::symmetric(5, 1))
                                        .show(ui, |ui| {
                                            ui.label(RichText::new(pill_text).size(10.5).strong().color(pill_fg))
                                        })
                                        .response;
                                    pill_resp.on_hover_ui(|ui| {
                                        for (line, code, message, is_err) in &diag_preview {
                                            let col = if *is_err { pal.danger } else { pal.warning };
                                            ui.label(
                                                RichText::new(format!("L{line} [{code}] {message}"))
                                                    .small()
                                                    .color(col),
                                            );
                                        }
                                        if diag_total > 12 {
                                            ui.label(
                                                RichText::new(format!("... +{} more", diag_total - 12))
                                                    .small()
                                                    .color(pal.text_dim),
                                            );
                                        }
                                    });
                                } else if let Some(ref msg) = syntax_err_msg {
                                    ui.label(RichText::new("⚠").size(12.0).color(pal.danger))
                                        .on_hover_text(msg);
                                } else {
                                    ui.label(rostudio_engine::ti::text("check", 12.0).color(pal.success))
                                        .on_hover_text("No syntax errors");
                                }

                                ui.label(
                                    RichText::new(format!("{line_count}L"))
                                        .size(11.0)
                                        .color(pal.text_dim),
                                );

                                if let Some((ref toast_msg, is_warn)) = active_toast {
                                    let col = if is_warn { pal.warning } else { pal.success };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(toast_msg).size(11.0).strong().color(col),
                                        )
                                        .truncate(),
                                    );
                                }
                            });
                        }
                    });
                }
            });

        let pending_action = if self
            .scripts
            .pending_bar_action
            .is_some_and(|(target, _)| target == r)
        {
            self.scripts.pending_bar_action.take().map(|(_, a)| a)
        } else {
            None
        };
        let top_bar_active = self.scripts.top_bar_pointer_active;

        let Some(buf) = self.scripts.bufs.get_mut(&r) else { return };

        // Apply non-text toolbar toggles immediately.
        let mut pending_edit_action: Option<ScriptBarAction> = None;
        if let Some(action) = pending_action {
            match action {
                ScriptBarAction::ToggleAutocomplete => {
                    let ac_cur = crate::studio_settings::flag("Script Editor", "Autocomplete", true);
                    let next = !ac_cur;
                    crate::studio_settings::set(
                        "Script Editor",
                        "Autocomplete",
                        crate::studio_settings::Val::Bool(next),
                    );
                    if !next {
                        buf.ac.open = false;
                        buf.ac.items.clear();
                    }
                }
                ScriptBarAction::ToggleFind => {
                    if buf.find.open {
                        buf.find.open = false;
                    } else {
                        buf.find.open = true;
                        buf.find.show_replace = true;
                        buf.find.focus_find = true;
                        buf.goto_bar.open = false;
                        buf.ac.open = false;
                    }
                }
                ScriptBarAction::TogglePortrait => toggle_portrait = true,
                ScriptBarAction::ToggleMaximize => toggle_maximize = true,
                ScriptBarAction::SaveToEdit => save_to_edit = true,
                edit => pending_edit_action = Some(edit),
            }
        }

        for (line, msg) in &buf.plugin_diags {
            ui.label(RichText::new(format!("⚠ line {line}: {msg}")).small().color(pal.danger));
        }
        ui.separator();

        let mut changed = false;
        let mut doc_undo_label: Option<&'static str> = None;
        let mut goto = goto;
        let mut scroll_to_line: Option<usize> = goto;
        let mut select_char_range: Option<(usize, usize)> = None;
        let mut do_toggle_comment = std::mem::take(&mut buf.pending_toggle_comment);

        // In-editor keyboard shortcuts (Ctrl+F, Ctrl+H, Ctrl+G, Ctrl+/, Esc).
        if any_script_focus || is_maximized {
            let sc_find = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::F);
            let sc_replace = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::H);
            let sc_goto = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::G);
            let sc_comment = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Slash);
            let sc_save = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S);

            let prefill_selection = |ctx: &egui::Context, buf: &mut ScriptBuf| {
                if let Some(st) = egui::TextEdit::load_state(ctx, editor_id) {
                    if let Some(cr) = st.cursor.char_range() {
                        if !cr.is_empty() {
                            let [lo, hi] = cr.sorted_cursors();
                            let chars: Vec<char> = buf.text.chars().collect();
                            let a = lo.index.0.min(chars.len());
                            let b = hi.index.0.min(chars.len());
                            let sel: String = chars[a..b].iter().collect();
                            if !sel.is_empty() && !sel.contains('\n') {
                                buf.find.query = sel;
                                buf.find.active_match = 0;
                            }
                        }
                    }
                }
            };

            if ui.input_mut(|i| i.consume_shortcut(&sc_find)) {
                prefill_selection(ui.ctx(), buf);
                buf.find.open = true;
                buf.find.show_replace = false;
                buf.find.focus_find = true;
                buf.goto_bar.open = false;
                buf.ac.open = false;
            } else if ui.input_mut(|i| i.consume_shortcut(&sc_replace)) {
                prefill_selection(ui.ctx(), buf);
                buf.find.open = true;
                buf.find.show_replace = true;
                if buf.find.query.is_empty() {
                    buf.find.focus_find = true;
                } else {
                    buf.find.focus_replace = true;
                }
                buf.goto_bar.open = false;
                buf.ac.open = false;
            } else if ui.input_mut(|i| i.consume_shortcut(&sc_goto)) {
                buf.goto_bar.open = true;
                buf.goto_bar.input.clear();
                buf.goto_bar.focus_input = true;
                buf.ac.open = false;
            } else if is_playing && ui.input_mut(|i| i.consume_shortcut(&sc_save)) {
                save_to_edit = true;
            } else if ui.input_mut(|i| i.consume_shortcut(&sc_comment)) {
                do_toggle_comment = true;
            } else if !buf.ac.open
                && (buf.find.open || buf.goto_bar.open)
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                buf.find.open = false;
                buf.goto_bar.open = false;
                ui.ctx().memory_mut(|m| m.request_focus(editor_id));
            }
        }

        // Apply Toggle Comment (`Ctrl+/` or View > Toggle Comment).
        if do_toggle_comment {
            let mut te_state = egui::TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
            let total_chars = buf.text.chars().count();
            let cur_range = te_state
                .cursor
                .char_range()
                .unwrap_or_else(|| egui::text::CCursorRange::one(egui::text::CCursor::new(0)));
            let [lo, hi] = cur_range.sorted_cursors();
            let a = lo.index.0.min(total_chars);
            let b = hi.index.0.min(total_chars);
            let (new_text, new_lo, new_hi) = toggle_comment_lines(&buf.text, a, b);
            if new_text != buf.text {
                let mut u = te_state.undoer();
                u.add_undo(&(cur_range, buf.text.clone()));
                te_state.set_undoer(u);
                buf.text = new_text;
                buf.edited = Instant::now();
                buf.ac.open = false;
                changed = true;
                doc_undo_label = Some("Toggle Comment");
                let new_range = if new_lo == new_hi {
                    egui::text::CCursorRange::one(egui::text::CCursor::new(new_lo))
                } else {
                    egui::text::CCursorRange::two(
                        egui::text::CCursor::new(new_lo),
                        egui::text::CCursor::new(new_hi),
                    )
                };
                te_state.cursor.set_char_range(Some(new_range));
                te_state.store(ui.ctx(), editor_id);
                ui.ctx().memory_mut(|m| m.request_focus(editor_id));
            }
        }

        // Inline Find & Replace bar.
        if buf.find.open {
            let mut matches = find_matches_in_text(&buf.text, &buf.find.query, buf.find.match_case);
            if matches.is_empty() {
                buf.find.active_match = 0;
            } else if buf.find.active_match >= matches.len() {
                buf.find.active_match = 0;
            }

            let mut jump_delta: Option<isize> = None;
            let mut do_replace_one = false;
            let mut do_replace_all = false;
            let mut close_find = false;
            let mut query_changed = false;

            egui::Frame::new()
                .fill(pal.bar)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let arrow = if buf.find.show_replace { "▾" } else { "▸" };
                        if ui
                            .small_button(arrow)
                            .on_hover_text("Toggle Replace (Ctrl+H)")
                            .clicked()
                        {
                            buf.find.show_replace = !buf.find.show_replace;
                            if buf.find.show_replace {
                                buf.find.focus_replace = true;
                            }
                        }

                        let find_resp = ui.add(
                            egui::TextEdit::singleline(&mut buf.find.query)
                                .id(find_id)
                                .hint_text("Find…")
                                .desired_width(180.0),
                        );
                        if buf.find.focus_find {
                            ui.ctx().memory_mut(|m| m.request_focus(find_id));
                            buf.find.focus_find = false;
                        }
                        if find_resp.changed() {
                            query_changed = true;
                        }
                        if find_resp.lost_focus() {
                            let (enter, shift, esc) = ui.input(|i| {
                                (
                                    i.key_pressed(egui::Key::Enter),
                                    i.modifiers.shift,
                                    i.key_pressed(egui::Key::Escape),
                                )
                            });
                            if esc {
                                close_find = true;
                            } else if enter {
                                jump_delta = Some(if shift { -1 } else { 1 });
                                ui.ctx().memory_mut(|m| m.request_focus(find_id));
                            }
                        }

                        let mc_btn = if buf.find.match_case {
                            egui::Button::new(RichText::new("Aa").small().strong().color(pal.text_on_accent))
                                .fill(pal.accent)
                        } else {
                            egui::Button::new(RichText::new("Aa").small().color(pal.text))
                                .fill(pal.pill_bg)
                        };
                        if ui.add(mc_btn).on_hover_text("Match Case").clicked() {
                            buf.find.match_case = !buf.find.match_case;
                            query_changed = true;
                        }

                        let count_text = if buf.find.query.is_empty() {
                            String::new()
                        } else if matches.is_empty() {
                            "0 of 0".to_string()
                        } else {
                            format!("{} of {}", buf.find.active_match + 1, matches.len())
                        };
                        if !count_text.is_empty() {
                            let color = if matches.is_empty() {
                                pal.danger
                            } else {
                                pal.text_dim
                            };
                            ui.label(RichText::new(count_text).small().color(color));
                        }

                        if ui
                            .add_enabled(!matches.is_empty(), egui::Button::new("◀").small())
                            .on_hover_text("Previous Match (Shift+Enter)")
                            .clicked()
                        {
                            jump_delta = Some(-1);
                        }
                        if ui
                            .add_enabled(!matches.is_empty(), egui::Button::new("▶").small())
                            .on_hover_text("Next Match (Enter)")
                            .clicked()
                        {
                            jump_delta = Some(1);
                        }
                        if ui.small_button("✕").on_hover_text("Close (Esc)").clicked() {
                            close_find = true;
                        }
                    });

                    if buf.find.show_replace {
                        ui.horizontal(|ui| {
                            ui.add_space(22.0);
                            let repl_resp = ui.add(
                                egui::TextEdit::singleline(&mut buf.find.replace)
                                    .id(replace_id)
                                    .hint_text("Replace with…")
                                    .desired_width(180.0),
                            );
                            if buf.find.focus_replace {
                                ui.ctx().memory_mut(|m| m.request_focus(replace_id));
                                buf.find.focus_replace = false;
                            }
                            if repl_resp.lost_focus() {
                                let (enter, esc) = ui.input(|i| {
                                    (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape))
                                });
                                if esc {
                                    close_find = true;
                                } else if enter && !matches.is_empty() {
                                    do_replace_one = true;
                                    ui.ctx().memory_mut(|m| m.request_focus(replace_id));
                                }
                            }
                            if ui
                                .add_enabled(!matches.is_empty(), egui::Button::new("Replace").small())
                                .on_hover_text("Replace current match")
                                .clicked()
                            {
                                do_replace_one = true;
                            }
                            if ui
                                .add_enabled(!matches.is_empty(), egui::Button::new("Replace All").small())
                                .on_hover_text("Replace all matches in this script")
                                .clicked()
                            {
                                do_replace_all = true;
                            }
                        });
                    }
                });

            if query_changed {
                matches = find_matches_in_text(&buf.text, &buf.find.query, buf.find.match_case);
                buf.find.active_match = 0;
                if let Some((b_range, c_range)) = matches.first() {
                    scroll_to_line = Some(line_of_byte(&buf.text, b_range.start));
                    select_char_range = Some((c_range.start, c_range.end));
                }
            } else if let Some(delta) = jump_delta {
                if !matches.is_empty() {
                    let len = matches.len() as isize;
                    buf.find.active_match =
                        ((buf.find.active_match as isize + delta).rem_euclid(len)) as usize;
                    if let Some((b_range, c_range)) = matches.get(buf.find.active_match) {
                        scroll_to_line = Some(line_of_byte(&buf.text, b_range.start));
                        select_char_range = Some((c_range.start, c_range.end));
                    }
                }
            }

            if do_replace_one {
                if let Some((b_range, _)) = matches.get(buf.find.active_match).cloned() {
                    let mut te_state = egui::TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
                    let cur_range = te_state
                        .cursor
                        .char_range()
                        .unwrap_or_else(|| egui::text::CCursorRange::one(egui::text::CCursor::new(0)));
                    let mut u = te_state.undoer();
                    u.add_undo(&(cur_range, buf.text.clone()));
                    te_state.set_undoer(u);
                    te_state.store(ui.ctx(), editor_id);

                    let mut updated = String::with_capacity(buf.text.len() + buf.find.replace.len());
                    updated.push_str(&buf.text[..b_range.start]);
                    updated.push_str(&buf.find.replace);
                    updated.push_str(&buf.text[b_range.end..]);
                    buf.text = updated;
                    buf.edited = Instant::now();
                    buf.ac.open = false;
                    changed = true;
                    doc_undo_label = Some("Replace in script");

                    let next_matches = find_matches_in_text(&buf.text, &buf.find.query, buf.find.match_case);
                    if next_matches.is_empty() {
                        buf.find.active_match = 0;
                    } else {
                        buf.find.active_match %= next_matches.len();
                        let (nb, nc) = &next_matches[buf.find.active_match];
                        scroll_to_line = Some(line_of_byte(&buf.text, nb.start));
                        select_char_range = Some((nc.start, nc.end));
                    }
                }
            } else if do_replace_all {
                let (updated, count) = replace_all_in_text(
                    &buf.text,
                    &buf.find.query,
                    &buf.find.replace,
                    buf.find.match_case,
                );
                if count > 0 && updated != buf.text {
                    let mut te_state = egui::TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
                    let cur_range = te_state
                        .cursor
                        .char_range()
                        .unwrap_or_else(|| egui::text::CCursorRange::one(egui::text::CCursor::new(0)));
                    let mut u = te_state.undoer();
                    u.add_undo(&(cur_range, buf.text.clone()));
                    te_state.set_undoer(u);
                    te_state.store(ui.ctx(), editor_id);

                    buf.text = updated;
                    buf.edited = Instant::now();
                    buf.ac.open = false;
                    buf.find.active_match = 0;
                    changed = true;
                    doc_undo_label = Some("Replace All in script");
                }
            }

            if close_find {
                buf.find.open = false;
                ui.ctx().memory_mut(|m| m.request_focus(editor_id));
            }
        }

        // Inline Go to Line bar (`Ctrl+G` or Script > Go to Line).
        if buf.goto_bar.open {
            let total_lines = buf.text.split('\n').count().max(1);
            let mut commit_goto = false;
            let mut close_goto = false;

            egui::Frame::new()
                .fill(pal.bar)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Go to Line:").small().color(pal.text_dim));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut buf.goto_bar.input)
                                .id(goto_id)
                                .hint_text(format!("1–{total_lines}"))
                                .desired_width(110.0),
                        );
                        if buf.goto_bar.focus_input {
                            ui.ctx().memory_mut(|m| m.request_focus(goto_id));
                            buf.goto_bar.focus_input = false;
                        }
                        if resp.lost_focus() {
                            let (enter, esc) = ui.input(|i| {
                                (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape))
                            });
                            if esc {
                                close_goto = true;
                            } else if enter {
                                commit_goto = true;
                            }
                        }
                        if ui.small_button("Go").clicked() {
                            commit_goto = true;
                        }
                        if ui.small_button("✕").on_hover_text("Close (Esc)").clicked() {
                            close_goto = true;
                        }
                    });
                });

            if commit_goto {
                if let Ok(line_num) = buf.goto_bar.input.trim().parse::<usize>() {
                    let target = line_num.clamp(1, total_lines);
                    goto = Some(target);
                    scroll_to_line = Some(target);
                    buf.goto_bar.open = false;
                }
            } else if close_goto {
                buf.goto_bar.open = false;
                ui.ctx().memory_mut(|m| m.request_focus(editor_id));
            }
        }

        // Compute find match byte ranges for syntax highlight background markers.
        let (highlight_matches, highlight_active_match): (Vec<std::ops::Range<usize>>, Option<usize>) =
            if buf.find.open && !buf.find.query.is_empty() {
                let m = find_matches_in_text(&buf.text, &buf.find.query, buf.find.match_case);
                let active = (!m.is_empty()).then_some(buf.find.active_match.min(m.len().saturating_sub(1)));
                (m.into_iter().map(|(br, _)| br).collect(), active)
            } else {
                (Vec::new(), None)
            };

        let ac_enabled = crate::studio_settings::flag("Script Editor", "Autocomplete", true);
        if !ac_enabled {
            buf.ac.open = false;
            buf.ac.items.clear();
        }
        let backspace_key_pressed = focused && ui.ctx().input(|i| i.key_pressed(egui::Key::Backspace));

        // Intercept keyboard navigation for the autocomplete popup BEFORE
        // TextEdit consumes Enter/Tab/Arrows/Escape.
        let mut accept_ac_idx: Option<usize> = None;
        if focused && ac_enabled && buf.ac.open && !buf.ac.items.is_empty() {
            let count = buf.ac.items.len();
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
                buf.ac.selected = (buf.ac.selected + 1) % count;
                buf.ac.user_navigated = true;
            } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                buf.ac.selected = (buf.ac.selected + count - 1) % count;
                buf.ac.user_navigated = true;
            } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                buf.ac.open = false;
            } else if buf.ac.can_accept_on_enter_or_tab()
                && ui.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
                        || i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                })
            {
                accept_ac_idx = Some(buf.ac.selected.min(count - 1));
            }
        }

        // Snapshot text and collapsed cursor before TextEdit runs so we can
        // apply auto-closing, smart skip-over, smart backspace, and block close.
        let prev_text = buf.text.clone();
        let prev_cursor = egui::TextEdit::load_state(ui.ctx(), editor_id)
            .and_then(|st| st.cursor.char_range())
            .and_then(|cr| {
                let (a, b) = (cr.primary.index.0, cr.secondary.index.0);
                (a == b).then_some(a)
            });

        // Studio Settings > Script Editor > Font (size), Background Color,
        // Text Wrapping.
        let font = FontId::monospace(crate::studio_settings::font_px("Studio", "Font"));
        let row_h = ui.fonts_mut(|f| f.row_height(&font));
        let wrap = crate::studio_settings::flag("Studio", "Text Wrapping", false);
        let settings_bg = crate::studio_settings::script_colors().background;
        // Fall back to the active ThemePalette's `script_bg` unless the user explicitly customized Studio Script Editor Background Color.
        let bg = if settings_bg == Color32::from_rgb(32, 34, 39) {
            pal.script_bg
        } else {
            settings_bg
        };
        ui.painter().rect_filled(ui.available_rect_before_wrap(), 0.0, bg);
        let error_line = buf.error.as_ref().map(|e| e.0);
        let mut caret_pos: Option<(egui::Pos2, egui::Pos2)> = None;
        let mut post_edit_cursor: Option<usize> = None;

        // Portrait-only horizontally scrollable helper bar docked directly at the
        // bottom of the Script Editor (sits right above the soft keyboard when open,
        // never clipped by content_rect, and strictly hidden in Landscape).
        let screen_rect = ui.ctx().viewport_rect();
        let show_portrait_bar = cfg!(target_os = "android") && screen_rect.height() > screen_rect.width();
        let mut bar_select_mode = self.scripts.portrait_select_mode;
        let mut bar_slider_norm = self.scripts.portrait_slider_norm;
        let mut bar_slide_accum = self.scripts.portrait_slide_accum;
        let mut bar_slider_rect: Option<egui::Rect> = None;
        let bar_events: Vec<egui::Event> = Vec::new();
        let mut bar_acted = false;
        let mut bar_keep_kb = top_bar_active;
        let mut applied_select_all = false;

        // Execute top-bar editing actions (Undo, Redo, Cut, Copy, Paste, Select All, Tab)
        // directly on `buf.text` + `TextEditState` BEFORE `TextEdit::show` renders,
        // preserving editor focus without triggering spurious IME interruptions.
        if let Some(edit_action) = pending_edit_action {
            let mut te_state = egui::TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
            let total_chars = buf.text.chars().count();
            let mut cur_range = te_state
                .cursor
                .char_range()
                .unwrap_or_else(|| egui::text::CCursorRange::one(egui::text::CCursor::new(total_chars)));
            let mut state_dirty = false;

            match edit_action {
                ScriptBarAction::Undo => {
                    let cur_state = (cur_range, buf.text.clone());
                    let mut u = te_state.undoer();
                    if let Some((prev_r, prev_t)) = u.undo(&cur_state).cloned() {
                        buf.text = prev_t;
                        buf.edited = Instant::now();
                        changed = true;
                        cur_range = prev_r;
                        te_state.set_undoer(u);
                        state_dirty = true;
                    }
                    bar_select_mode = false;
                    bar_acted = true;
                }
                ScriptBarAction::Redo => {
                    let cur_state = (cur_range, buf.text.clone());
                    let mut u = te_state.undoer();
                    if let Some((next_r, next_t)) = u.redo(&cur_state).cloned() {
                        buf.text = next_t;
                        buf.edited = Instant::now();
                        changed = true;
                        cur_range = next_r;
                        te_state.set_undoer(u);
                        state_dirty = true;
                    }
                    bar_select_mode = false;
                    bar_acted = true;
                }
                ScriptBarAction::Cut => {
                    if !cur_range.is_empty() {
                        let [lo, hi] = cur_range.sorted_cursors();
                        let chars: Vec<char> = buf.text.chars().collect();
                        let a = lo.index.0.min(chars.len());
                        let b = hi.index.0.min(chars.len());
                        let selected: String = chars[a..b].iter().collect();
                        ui.ctx().copy_text(selected);
                        let mut u = te_state.undoer();
                        u.add_undo(&(cur_range, buf.text.clone()));
                        te_state.set_undoer(u);
                        buf.text = chars[..a].iter().chain(chars[b..].iter()).collect();
                        buf.edited = Instant::now();
                        changed = true;
                        cur_range = egui::text::CCursorRange::one(egui::text::CCursor::new(a));
                        state_dirty = true;
                    }
                    bar_select_mode = false;
                    bar_acted = true;
                }
                ScriptBarAction::Copy => {
                    if !cur_range.is_empty() {
                        let [lo, hi] = cur_range.sorted_cursors();
                        let chars: Vec<char> = buf.text.chars().collect();
                        let a = lo.index.0.min(chars.len());
                        let b = hi.index.0.min(chars.len());
                        let selected: String = chars[a..b].iter().collect();
                        ui.ctx().copy_text(selected);
                    }
                    bar_select_mode = false;
                    bar_acted = true;
                }
                ScriptBarAction::Paste => {
                    #[cfg(target_os = "android")]
                    let text = crate::android::clipboard::text_now()
                        .or_else(crate::android::clipboard::text)
                        .unwrap_or_default();
                    #[cfg(not(target_os = "android"))]
                    let text = String::new();
                    if !text.is_empty() {
                        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                        let [lo, hi] = cur_range.sorted_cursors();
                        let chars: Vec<char> = buf.text.chars().collect();
                        let a = lo.index.0.min(chars.len());
                        let b = hi.index.0.min(chars.len());
                        let ins: Vec<char> = normalized.chars().collect();
                        let new_cur = a + ins.len();
                        let mut u = te_state.undoer();
                        u.add_undo(&(cur_range, buf.text.clone()));
                        te_state.set_undoer(u);
                        buf.text = chars[..a]
                            .iter()
                            .chain(ins.iter())
                            .chain(chars[b..].iter())
                            .collect();
                        buf.edited = Instant::now();
                        changed = true;
                        cur_range = egui::text::CCursorRange::one(egui::text::CCursor::new(new_cur));
                        state_dirty = true;
                    }
                    bar_select_mode = false;
                    bar_acted = true;
                }
                ScriptBarAction::SelectAll => {
                    if let Some(full_range) = select_all_cursor_range(&buf.text) {
                        cur_range = full_range;
                        state_dirty = true;
                        applied_select_all = true;
                    }
                    bar_select_mode = false;
                    bar_acted = true;
                }
                ScriptBarAction::IndentTab => {
                    let [lo, hi] = cur_range.sorted_cursors();
                    let chars: Vec<char> = buf.text.chars().collect();
                    let a = lo.index.0.min(chars.len());
                    let b = hi.index.0.min(chars.len());
                    let ins: Vec<char> = "    ".chars().collect();
                    let new_cur = a + ins.len();
                    let mut u = te_state.undoer();
                    u.add_undo(&(cur_range, buf.text.clone()));
                    te_state.set_undoer(u);
                    buf.text = chars[..a]
                        .iter()
                        .chain(ins.iter())
                        .chain(chars[b..].iter())
                        .collect();
                    buf.edited = Instant::now();
                    changed = true;
                    cur_range = egui::text::CCursorRange::one(egui::text::CCursor::new(new_cur));
                    state_dirty = true;
                    bar_select_mode = false;
                    bar_acted = true;
                }
                _ => {}
            }

            if state_dirty {
                te_state.cursor.set_char_range(Some(cur_range));
                te_state.store(ui.ctx(), editor_id);
            }
            if state_dirty || bar_acted {
                ui.ctx().memory_mut(|m| {
                    if !m.has_focus(editor_id) {
                        m.request_focus(editor_id);
                    }
                });
                bar_keep_kb = true;
            }
        }

        // Portrait-only compact bottom cursor-navigation bar (arrows + spring-back
        // slider + Select mode toggle). All edit actions live in the top icon strip.
        if show_portrait_bar {
            let mut te_state = egui::TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
            let total_chars = buf.text.chars().count();
            let mut cur_range = te_state
                .cursor
                .char_range()
                .unwrap_or_else(|| egui::text::CCursorRange::one(egui::text::CCursor::new(total_chars)));
            let dt = ui.ctx().input(|i| i.stable_dt).clamp(0.001, 0.1);
            let mut cursor_dirty = false;

            let move_vertical = |text: &str, idx: usize, delta_lines: isize| -> usize {
                let chars: Vec<char> = text.chars().collect();
                let idx = idx.min(chars.len());
                let mut line_starts = vec![0usize];
                for (i, &c) in chars.iter().enumerate() {
                    if c == '\n' {
                        line_starts.push(i + 1);
                    }
                }
                let line = match line_starts.binary_search(&idx) {
                    Ok(i) => i,
                    Err(i) => i.saturating_sub(1),
                };
                let col = idx - line_starts[line];
                let target_line = (line as isize + delta_lines).clamp(0, (line_starts.len() - 1) as isize) as usize;
                let start = line_starts[target_line];
                let mut end = if target_line + 1 < line_starts.len() {
                    line_starts[target_line + 1].saturating_sub(1)
                } else {
                    chars.len()
                };
                if end > start && chars[end - 1] == '\r' {
                    end -= 1;
                }
                (start + col).min(end)
            };

            let move_cursor = |cr: &mut egui::text::CCursorRange, next_idx: usize, select: bool| {
                let c = egui::text::CCursor::new(next_idx.min(total_chars));
                if select {
                    cr.primary = c;
                } else {
                    *cr = egui::text::CCursorRange::one(c);
                }
            };

            let bar_panel = egui::Panel::bottom(egui::Id::new(("script_portrait_helper_bar", r)))
                .exact_size(40.0)
                .frame(
                    egui::Frame::new()
                        .fill(pal.bar)
                        .stroke(egui::Stroke::new(1.0, pal.border))
                        .inner_margin(egui::Margin::symmetric(6, 4)),
                )
                .show(ui, |ui| {
                    egui::ScrollArea::horizontal()
                        .id_salt(("portrait_script_bar_scroll", r))
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let btn_h = 30.0;
                                let nav_sz = egui::vec2(32.0, btn_h);

                                if script_icon_button(ui, ScriptIcon::ArrowLeft, "Move Left", false, true, false, nav_sz).clicked() {
                                    let next = cur_range.primary.index.0.saturating_sub(1);
                                    move_cursor(&mut cur_range, next, bar_select_mode);
                                    cursor_dirty = true;
                                    bar_acted = true;
                                }
                                if script_icon_button(ui, ScriptIcon::ArrowRight, "Move Right", false, true, false, nav_sz).clicked() {
                                    let next = (cur_range.primary.index.0 + 1).min(total_chars);
                                    move_cursor(&mut cur_range, next, bar_select_mode);
                                    cursor_dirty = true;
                                    bar_acted = true;
                                }
                                if script_icon_button(ui, ScriptIcon::ArrowUp, "Move Up", false, true, false, nav_sz).clicked() {
                                    let next = move_vertical(&buf.text, cur_range.primary.index.0, -1);
                                    move_cursor(&mut cur_range, next, bar_select_mode);
                                    cursor_dirty = true;
                                    bar_acted = true;
                                }
                                if script_icon_button(ui, ScriptIcon::ArrowDown, "Move Down", false, true, false, nav_sz).clicked() {
                                    let next = move_vertical(&buf.text, cur_range.primary.index.0, 1);
                                    move_cursor(&mut cur_range, next, bar_select_mode);
                                    cursor_dirty = true;
                                    bar_acted = true;
                                }

                                // Spring-back center-snap cursor slider
                                let (track_rect, track_resp) = ui.allocate_exact_size(
                                    egui::vec2(132.0, btn_h),
                                    egui::Sense::click_and_drag(),
                                );
                                bar_slider_rect = Some(track_rect.expand(6.0));

                                if track_resp.dragged() {
                                    if let Some(pos) = track_resp.interact_pointer_pos() {
                                        let half = (track_rect.width() * 0.5 - 12.0).max(1.0);
                                        let norm = ((pos.x - track_rect.center().x) / half).clamp(-1.0, 1.0);
                                        bar_slider_norm = norm;
                                        let abs_n = norm.abs();
                                        if abs_n > 0.14 {
                                            let speed = 5.0 + 26.0 * ((abs_n - 0.14) / 0.86).powf(1.5);
                                            bar_slide_accum += norm.signum() * speed * dt;
                                            while bar_slide_accum >= 1.0 {
                                                bar_slide_accum -= 1.0;
                                                let next = (cur_range.primary.index.0 + 1).min(total_chars);
                                                move_cursor(&mut cur_range, next, bar_select_mode);
                                                cursor_dirty = true;
                                                bar_acted = true;
                                            }
                                            while bar_slide_accum <= -1.0 {
                                                bar_slide_accum += 1.0;
                                                let next = cur_range.primary.index.0.saturating_sub(1);
                                                move_cursor(&mut cur_range, next, bar_select_mode);
                                                cursor_dirty = true;
                                                bar_acted = true;
                                            }
                                        }
                                        ui.ctx().request_repaint();
                                    }
                                } else {
                                    if bar_slider_norm.abs() > 0.01 {
                                        bar_slider_norm = 0.0;
                                        ui.ctx().request_repaint();
                                    }
                                    bar_slide_accum = 0.0;
                                }

                                let p = ui.painter();
                                let track_bg = if bar_select_mode {
                                    pal.accent_soft
                                } else {
                                    pal.input_bg
                                };
                                p.rect_filled(track_rect, 14.0, track_bg);
                                p.rect_stroke(
                                    track_rect,
                                    14.0,
                                    egui::Stroke::new(
                                        1.0,
                                        if track_resp.dragged() { pal.accent } else { pal.border },
                                    ),
                                    egui::StrokeKind::Inside,
                                );
                                let cx = track_rect.center().x;
                                let cy = track_rect.center().y;
                                p.line_segment(
                                    [egui::Pos2::new(cx, track_rect.min.y + 6.0), egui::Pos2::new(cx, track_rect.max.y - 6.0)],
                                    egui::Stroke::new(1.0, pal.border_strong),
                                );
                                let max_travel = (track_rect.width() * 0.5 - 14.0).max(1.0);
                                let thumb_x = cx + bar_slider_norm * max_travel;
                                let thumb_color = if bar_select_mode || track_resp.dragged() {
                                    pal.accent
                                } else {
                                    pal.text_muted
                                };
                                p.circle_filled(egui::Pos2::new(thumb_x, cy), 9.5, thumb_color);

                                if script_icon_button(
                                    ui,
                                    ScriptIcon::SelectMode,
                                    if bar_select_mode { "Selection Mode: On" } else { "Selection Mode: Off" },
                                    bar_select_mode,
                                    true,
                                    bar_select_mode,
                                    nav_sz,
                                )
                                .clicked()
                                {
                                    bar_select_mode = !bar_select_mode;
                                    bar_acted = true;
                                }
                            });
                        });
                });
            if cursor_dirty {
                te_state.cursor.set_char_range(Some(cur_range));
                te_state.store(ui.ctx(), editor_id);
            }
            if cursor_dirty || bar_acted {
                ui.ctx().memory_mut(|m| {
                    if !m.has_focus(editor_id) {
                        m.request_focus(editor_id);
                    }
                });
            }
            let bar_rect = bar_panel.response.rect;
            let pointer_in_bar = ui.ctx().input(|i| {
                (i.pointer.any_down() || i.pointer.any_pressed() || i.pointer.any_released() || i.pointer.any_click())
                    && i.pointer
                        .interact_pos()
                        .or_else(|| i.pointer.hover_pos())
                        .is_some_and(|p| bar_rect.expand(16.0).contains(p))
            });
            if bar_acted || pointer_in_bar {
                bar_keep_kb = true;
            }
        }

        let script_path = crate::mcp::tree::path(&self.game.doc, r);
        let script_bps = rostudio_engine::debugger::breakpoints_with_state_for(&script_path);
        let pause_snap = rostudio_engine::debugger::pause_snapshot();
        let paused_line_here = pause_snap
            .as_ref()
            .filter(|snap| rostudio_engine::debugger::source_matches(&snap.source, &script_path))
            .map(|snap| snap.line);
        let is_playing_now = self.game.is_playing();
        if pause_snap.is_some() || (is_playing_now && rostudio_engine::debugger::has_any_breakpoints()) {
            ui.horizontal_wrapped(|ui| {
                if let Some(ref snap) = pause_snap {
                    ui.label(
                        RichText::new(format!("⏸ Paused at {}:{}", snap.source, snap.line))
                            .strong()
                            .small()
                            .color(pal.warning),
                    );
                    if ui.small_button("▶ Continue").clicked() {
                        rostudio_engine::debugger::resume(rostudio_engine::debugger::StepAction::Continue);
                    }
                    if ui.small_button("⤵ Step Over").clicked() {
                        rostudio_engine::debugger::resume(rostudio_engine::debugger::StepAction::StepOver);
                    }
                    if ui.small_button("↓ Step Into").clicked() {
                        rostudio_engine::debugger::resume(rostudio_engine::debugger::StepAction::StepInto);
                    }
                    if ui.small_button("↑ Step Out").clicked() {
                        rostudio_engine::debugger::resume(rostudio_engine::debugger::StepAction::StepOut);
                    }
                    if !snap.locals.is_empty() {
                        let summary: String = snap
                            .locals
                            .iter()
                            .take(6)
                            .map(|v| format!("{}={}", v.name, v.value))
                            .collect::<Vec<_>>()
                            .join("  ");
                        ui.label(RichText::new(summary).monospace().small().color(pal.text_dim));
                    }
                } else {
                    let armed_here = script_bps.values().filter(|&&en| en).count();
                    ui.label(
                        RichText::new(format!("● Debugger armed ({} bp)", armed_here))
                            .small()
                            .color(pal.danger),
                    );
                    if ui.small_button("⏸ Pause").clicked() {
                        rostudio_engine::debugger::request_pause_next();
                    }
                }
            });
            ui.separator();
            if pause_snap.is_some() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
            }
        }

        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .id_salt(("script_scroll", r))
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    // Line numbers + active line indicator.
                    let active_line_1based: Option<usize> = egui::TextEdit::load_state(ui.ctx(), editor_id)
                        .and_then(|st| st.cursor.char_range())
                        .map(|cr| {
                            let idx = cr.primary.index.0.min(buf.text.chars().count());
                            buf.text.chars().take(idx).filter(|&c| c == '\n').count() + 1
                        });
                    let lines = buf.text.split('\n').count().max(1);
                    let (atlas_gen, atlas_size) = ui.ctx().fonts(|f| {
                        (f.font_atlas_epoch(), f.font_image_size())
                    });
                    let atlas_sig = AtlasStamp {
                        generation: atlas_gen,
                        size: atlas_size,
                        ppp_bits: ui.ctx().pixels_per_point().to_bits(),
                    };
                    let gutter_key = GutterCacheKey {
                        lines,
                        error_line,
                        active_line: active_line_1based,
                        font_size_bits: font.size.to_bits(),
                        danger_rgba: pal.danger.to_array(),
                        text_rgba: pal.text.to_array(),
                        dim_rgba: pal.text_dim.to_array(),
                        atlas: atlas_sig,
                    };
                    let gutter_cache_id = egui::Id::new(("script_gutter_galley", r));
                    let galley = fetch_or_build_galley(ui.ctx(), gutter_cache_id, gutter_key, || {
                        let width = lines.to_string().len().max(2);
                        let mut job = LayoutJob::default();
                        for line_no in 1..=lines {
                            let color = if Some(line_no) == error_line {
                                pal.danger
                            } else if Some(line_no) == active_line_1based {
                                pal.text
                            } else {
                                pal.text_dim
                            };
                            let suffix = if line_no == lines { "" } else { "\n" };
                            job.append(
                                &format!("{line_no:>width$}{suffix}"),
                                0.0,
                                TextFormat {
                                    font_id: font.clone(),
                                    color,
                                    ..Default::default()
                                },
                            );
                        }
                        ui.fonts_mut(|fonts| fonts.layout_job(job))
                    });
                    let bp_pad = 14.0;
                    let (rect, gutter_resp) = ui.allocate_exact_size(
                        egui::vec2(galley.size().x + 10.0 + bp_pad, galley.size().y.max(row_h)),
                        egui::Sense::click(),
                    );
                    ui.painter().rect_filled(rect, 0.0, pal.script_gutter);
                    ui.painter().line_segment(
                        [rect.right_top(), rect.right_bottom()],
                        Stroke::new(1.0, pal.border_subtle),
                    );
                    let line_h = (galley.size().y / lines as f32).max(row_h);
                    if let Some(al) = active_line_1based {
                        if al >= 1 && al <= lines {
                            let ly = rect.min.y + 2.0 + (al as f32 - 1.0) * line_h;
                            let hl_rect = egui::Rect::from_min_size(
                                egui::pos2(rect.min.x, ly),
                                egui::vec2(ui.available_width().max(rect.width()), line_h),
                            );
                            ui.painter().rect_filled(hl_rect, 0.0, pal.script_line_highlight);
                        }
                    }
                    if gutter_resp.clicked() {
                        if let Some(pos) = gutter_resp.interact_pointer_pos() {
                            let clicked_line = (((pos.y - rect.min.y - 2.0) / line_h).floor() as isize + 1)
                                .clamp(1, lines as isize) as usize;
                            rostudio_engine::debugger::toggle_breakpoint(&script_path, clicked_line);
                        }
                    }
                    for (&bp_line, &bp_enabled) in &script_bps {
                        if bp_line >= 1 && bp_line <= lines {
                            let cy = rect.min.y + 2.0 + (bp_line as f32 - 0.5) * line_h;
                            let center = egui::pos2(rect.min.x + 8.0, cy);
                            if bp_enabled {
                                ui.painter().circle_filled(center, 4.5, pal.danger);
                            } else {
                                ui.painter().circle_stroke(center, 4.5, Stroke::new(1.5, pal.danger));
                            }
                        }
                    }
                    if let Some(pl) = paused_line_here {
                        if pl >= 1 && pl <= lines {
                            let cy = rect.min.y + 2.0 + (pl as f32 - 0.5) * line_h;
                            let tri = vec![
                                egui::pos2(rect.min.x + 4.0, cy - 4.5),
                                egui::pos2(rect.min.x + 13.0, cy),
                                egui::pos2(rect.min.x + 4.0, cy + 4.5),
                            ];
                            ui.painter().add(egui::Shape::convex_polygon(
                                tri,
                                pal.warning,
                                egui::Stroke::NONE,
                            ));
                        }
                    }
                    let mut gutter_diag_lines: std::collections::HashSet<usize> = std::collections::HashSet::new();
                    for d in &buf.diagnostics {
                        if d.line >= 1 && d.line <= lines && gutter_diag_lines.insert(d.line) {
                            let cy = galley
                                .rows
                                .get(d.line - 1)
                                .map(|row| rect.min.y + 2.0 + 0.5 * (row.min_y() + row.max_y()))
                                .unwrap_or_else(|| rect.min.y + 2.0 + (d.line as f32 - 0.5) * line_h);
                            let col = if d.severity == crate::luau_intellisense::ScriptDiagSeverity::Error {
                                pal.danger
                            } else {
                                pal.warning
                            };
                            if !script_bps.contains_key(&d.line) {
                                ui.painter().circle_filled(
                                    egui::pos2(rect.min.x + 8.0, cy),
                                    3.2,
                                    col,
                                );
                            }
                        }
                    }
                    if let Some(hover_pos) = gutter_resp.hover_pos() {
                        let hovered_line = hovered_line_index(hover_pos.y, rect.min.y + 2.0, line_h, lines);
                        let line_diags = filter_line_diagnostics(&buf.diagnostics, hovered_line);
                        if !line_diags.is_empty() {
                            gutter_resp.on_hover_ui(|ui| {
                                render_diagnostic_tooltip_rows(ui, &line_diags, &pal);
                            });
                        }
                    }
                    ui.painter()
                        .galley(rect.min + egui::vec2(4.0 + bp_pad, 2.0), galley, pal.text_dim);

                    let hl_cache_id = egui::Id::new(("script_hl_galley", r));
                    let matches_hash = hash_pair(&highlight_matches, &highlight_active_match);
                    let theme_sig = [
                        pal.script_bg.to_array(),
                        pal.text.to_array(),
                        pal.accent.to_array(),
                    ];
                    let mut layouter = |ui: &egui::Ui,
                                        text: &dyn egui::TextBuffer,
                                        wrap_w: f32|
                     -> Arc<egui::Galley> {
                        let source = text.as_str();
                        let key = HighlightCacheKey {
                            text_hash: hash_str(source),
                            text_len: source.len(),
                            error_line,
                            wrap,
                            wrap_width_bits: if wrap { wrap_w.to_bits() } else { 0 },
                            font_size_bits: font.size.to_bits(),
                            matches_hash,
                            theme_rgba: theme_sig,
                            atlas: atlas_sig,
                        };
                        fetch_or_build_galley(ui.ctx(), hl_cache_id, key, || {
                            let mut job = highlight_with_matches(
                                source,
                                error_line,
                                font.clone(),
                                &highlight_matches,
                                highlight_active_match,
                            );
                            if wrap {
                                job.wrap.max_width = wrap_w;
                            }
                            ui.fonts_mut(|fonts| fonts.layout_job(job))
                        })
                    };
                    let prev_surrender = if bar_acted || bar_keep_kb {
                        Some(ui.ctx().options_mut(|o| {
                            std::mem::replace(
                                &mut o.input_options.surrender_focus_on,
                                egui::SurrenderFocusOn::Never,
                            )
                        }))
                    } else {
                        None
                    };
                    let out = egui::TextEdit::multiline(&mut buf.text)
                        .id(editor_id)
                        .code_editor()
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY)
                        .desired_rows(lines.max(24))
                        .lock_focus(true)
                        .layouter(&mut layouter)
                        .show(ui);
                    if let Some(prev) = prev_surrender {
                        ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = prev);
                    }
                    // Double-lock Select All so focus-gain / click-outside handling can never
                    // collapse the full-script selection on the tap frame.
                    if applied_select_all {
                        if let Some(full_range) = select_all_cursor_range(&buf.text) {
                            let needs_enforce = egui::TextEdit::load_state(ui.ctx(), editor_id)
                                .and_then(|st| st.cursor.char_range())
                                .is_none_or(|cr| {
                                    let [lo, hi] = cr.sorted_cursors();
                                    lo.index.0 != 0 || hi.index.0 != buf.text.chars().count()
                                });
                            if needs_enforce {
                                let mut st = egui::TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
                                st.cursor.set_char_range(Some(full_range));
                                st.store(ui.ctx(), editor_id);
                                ui.ctx().request_repaint();
                            }
                            ui.ctx().memory_mut(|m| {
                                if !m.has_focus(editor_id) {
                                    m.request_focus(editor_id);
                                }
                            });
                        }
                    }
                    if !buf.diagnostics.is_empty() {
                        let te_rect = out.response.rect;
                        let clip_rect = te_rect.intersect(ui.clip_rect());
                        let painter = ui.painter_at(clip_rect);
                        let char_w = monospace_glyph_advance(ui, &font);
                        let mut drawn_spans: std::collections::HashSet<(usize, usize)> =
                            std::collections::HashSet::new();
                        for d in &buf.diagnostics {
                            let Some((start_char, end_char)) =
                                diagnostic_char_span(&buf.text, d.line, d.col_start, d.col_end)
                            else {
                                continue;
                            };
                            if !drawn_spans.insert((start_char, end_char)) {
                                continue;
                            }
                            let col = if d.severity == crate::luau_intellisense::ScriptDiagSeverity::Error {
                                pal.danger
                            } else {
                                pal.warning
                            };
                            let segments = compute_squiggle_segments(
                                &out.galley,
                                out.galley_pos,
                                clip_rect,
                                start_char,
                                end_char,
                                char_w,
                            );
                            for seg in segments {
                                let pts = squiggle_wave_points(seg);
                                if pts.len() >= 2 {
                                    painter.add(egui::Shape::line(pts, Stroke::new(1.2, col)));
                                }
                            }
                        }
                        if let Some(hover_pos) = out.response.hover_pos() {
                            let galley_origin =
                                out.galley_pos.to_vec2() - egui::vec2(out.galley.rect.left(), 0.0);
                            let hovered_cursor =
                                out.galley.cursor_from_pos(hover_pos.to_vec2() - galley_origin);
                            let hovered_line =
                                line_1based_for_char_index(&buf.text, hovered_cursor.index.0);
                            let line_diags = filter_line_diagnostics(&buf.diagnostics, hovered_line);
                            if !line_diags.is_empty() {
                                egui::Tooltip::always_open(
                                    ui.ctx().clone(),
                                    ui.layer_id(),
                                    egui::Id::new(("script_diag_hover", r, hovered_line)),
                                    egui::PopupAnchor::Pointer,
                                )
                                .show(|ui| {
                                    render_diagnostic_tooltip_rows(ui, &line_diags, &pal);
                                });
                            }
                        }
                    }
                    // The soft keyboard came up under the editor: the caret
                    // scrolls into the room left above it.
                    #[cfg(target_os = "android")]
                    crate::android::keyboard::reveal_cursor(ui, &out);

                    if let Some(cr) = out.cursor_range {
                        let mut cr_rect = out.galley.pos_from_cursor(cr.primary);
                        cr_rect.max.y = cr_rect.max.y.max(cr_rect.min.y + row_h);
                        let translated = cr_rect.translate(
                            out.galley_pos.to_vec2() - egui::vec2(out.galley.rect.left(), 0.0),
                        );
                        caret_pos = Some((translated.left_bottom(), translated.left_top()));
                        if bar_acted {
                            ui.scroll_to_rect(translated.expand2(egui::vec2(8.0, 8.0)), None);
                        }
                        let (a, b) = (cr.primary.index.0, cr.secondary.index.0);
                        if a == b {
                            post_edit_cursor = Some(a);
                        }
                    }

                    let resp = out.response.response;
                    if resp.changed() {
                        changed = true;
                        buf.edited = Instant::now();
                    }
                    if let Some(line) = scroll_to_line {
                        let y = resp.rect.top() + line.saturating_sub(1) as f32 * row_h;
                        ui.scroll_to_rect(
                            egui::Rect::from_min_size(
                                egui::pos2(resp.rect.left(), y),
                                egui::vec2(1.0, row_h),
                            ),
                            Some(egui::Align::Center),
                        );
                    }
                });
            });

        if let Some((bottom, top)) = caret_pos {
            buf.ac.caret_bottom = Some(bottom);
            buf.ac.caret_top = Some(top);
        }

        // Apply auto-closing brackets/quotes, smart skip-over, smart backspace,
        // and smart Luau block auto-close / auto-indent on Enter (including Android IME commits).
        let mut cursor_override: Option<usize> = None;
        if changed && !bar_acted && doc_undo_label.is_none() {
            if let Some(nc) = post_edit_cursor {
                let edited = if let Some(pc) = prev_cursor {
                    apply_auto_edit(&prev_text, pc, &buf.text, nc)
                } else {
                    apply_newline_auto_indent(&prev_text, &buf.text, nc)
                };
                if let Some((updated, new_cur)) = edited {
                    buf.text = updated;
                    post_edit_cursor = Some(new_cur);
                    cursor_override = Some(new_cur);
                }
            }
        }

        // Render touch-friendly Luau autocomplete popup when open.
        if buf.ac.open && !buf.ac.items.is_empty() {
            let popup_w = 270.0_f32;
            let row_height = 30.0_f32; // >= 28pt for Android touch ergonomics
            let visible_rows = buf.ac.items.len().min(7);
            let est_h = (visible_rows as f32 * row_height + 12.0).min(230.0);
            let screen = ui.ctx().content_rect();
            let base_bottom = buf.ac.caret_bottom.unwrap_or(screen.center());
            let base_top = buf.ac.caret_top.unwrap_or(base_bottom);
            let x = base_bottom.x.clamp(screen.left() + 6.0, (screen.right() - popup_w - 6.0).max(screen.left() + 6.0));
            let y = if base_bottom.y + 4.0 + est_h <= screen.bottom() - 8.0 {
                base_bottom.y + 4.0
            } else {
                (base_top.y - est_h - 4.0).max(screen.top() + 6.0)
            };

            let area_resp = egui::Area::new(egui::Id::new(("script_ac_popup", r)))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(x, y))
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style())
                        .fill(pal.popup_bg)
                        .stroke(Stroke::new(1.0, pal.border))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::same(4))
                        .show(ui, |ui| {
                            ui.set_min_width(popup_w);
                            ui.set_max_width(popup_w);
                            egui::ScrollArea::vertical()
                                .id_salt(("script_ac_scroll", r))
                                .max_height(220.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    for (idx, item) in buf.ac.items.iter().enumerate() {
                                        let is_sel = idx == buf.ac.selected
                                            && (!buf.ac.exact_local_match || buf.ac.user_navigated);
                                        let (rect, resp) = ui.allocate_exact_size(
                                            egui::vec2(popup_w - 8.0, row_height),
                                            egui::Sense::click(),
                                        );
                                        if is_sel || resp.hovered() {
                                            let fill = if is_sel {
                                                pal.selection
                                            } else {
                                                pal.hover
                                            };
                                            ui.painter().rect_filled(rect, 4.0, fill);
                                        }
                                        let (badge, badge_color) = item.kind.badge();
                                        let badge_rect = egui::Rect::from_min_size(
                                            egui::pos2(rect.left() + 4.0, rect.center().y - 9.0),
                                            egui::vec2(28.0, 18.0),
                                        );
                                        ui.painter().rect_filled(
                                            badge_rect,
                                            3.0,
                                            Color32::from_rgba_unmultiplied(
                                                badge_color.r(),
                                                badge_color.g(),
                                                badge_color.b(),
                                                if pal.is_light { 36 } else { 56 },
                                            ),
                                        );
                                        ui.painter().text(
                                            badge_rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            badge,
                                            FontId::monospace(10.0),
                                            badge_color,
                                        );
                                        let label_x = badge_rect.right() + 6.0;
                                        ui.painter().text(
                                            egui::pos2(label_x, rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            &item.label,
                                            FontId::monospace(13.0),
                                            if is_sel { pal.selection_text } else { pal.text },
                                        );
                                        if !item.detail.is_empty() {
                                            ui.painter().text(
                                                egui::pos2(rect.right() - 6.0, rect.center().y),
                                                egui::Align2::RIGHT_CENTER,
                                                &item.detail,
                                                FontId::proportional(10.5),
                                                if is_sel { pal.selection_text } else { pal.text_dim },
                                            );
                                        }
                                        if resp.clicked() {
                                            accept_ac_idx = Some(idx);
                                        }
                                    }
                                });
                        });
                });

            // Dismiss popup if the user taps outside both the editor and the popup.
            if !focused
                && accept_ac_idx.is_none()
                && !area_resp.response.contains_pointer()
                && ui.input(|i| i.pointer.any_pressed())
            {
                buf.ac.open = false;
            }
        }

        // The cursor / selection as the plugins' ScriptDocument sees it
        // (Studio's 1-based line, character), and selections they set.
        let mut state = egui::TextEdit::load_state(ui.ctx(), editor_id);
        let mut word_end: Option<usize> = post_edit_cursor;
        if let Some(st) = state.as_mut() {
            if let Some(new_cur) = cursor_override {
                st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(new_cur),
                )));
                st.clone().store(ui.ctx(), editor_id);
                word_end = Some(new_cur);
            }
            if let Some(cr) = st.cursor.char_range() {
                let (a, b) = (cr.primary.index.0, cr.secondary.index.0);
                let pa = crate::plugin_host::script_docs::pos_of(&buf.text, a);
                let pb = crate::plugin_host::script_docs::pos_of(&buf.text, b);
                crate::plugin_host::script_docs::set_selection(r, (pa.0, pa.1, pb.0, pb.1), true);
                if a == b {
                    word_end = Some(a);
                }
            }
        }

        // Apply accepted autocomplete suggestion (from tap or Tab/Enter).
        if let Some(idx) = accept_ac_idx {
            if let Some(item) = buf.ac.items.get(idx).cloned() {
                let chars: Vec<char> = buf.text.chars().collect();
                let end = word_end.unwrap_or(buf.ac.cursor).min(chars.len());
                let start = buf.ac.replace_start.min(end);
                let insert_chars: Vec<char> = item.insert.chars().collect();
                let new_cur = start + insert_chars.len();
                buf.text = chars[..start]
                    .iter()
                    .chain(insert_chars.iter())
                    .chain(chars[end..].iter())
                    .collect();
                buf.ac.open = false;
                buf.ac.items.clear();
                buf.completions.clear();
                buf.edited = Instant::now();
                changed = true;
                word_end = Some(new_cur);
                if let Some(st) = state.as_mut() {
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                        egui::text::CCursor::new(new_cur),
                    )));
                    st.clone().store(ui.ctx(), editor_id);
                }
                ui.ctx().memory_mut(|m| m.request_focus(editor_id));
            }
        }

        // Apply Find match selection range to TextEdit without stealing focus from Find bar.
        if let (Some((sel_a, sel_b)), Some(st)) = (select_char_range, state.as_mut()) {
            st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(sel_a),
                egui::text::CCursor::new(sel_b),
            )));
            st.clone().store(ui.ctx(), editor_id);
        }

        // Track consecutive Backspaces (to suppress autocomplete after 2 backspaces)
        // and cursor movement to a new word/line (which re-enables autocomplete).
        if (changed || backspace_key_pressed) && accept_ac_idx.is_none() && doc_undo_label.is_none() {
            buf.ac.record_edit(&prev_text, prev_cursor, &buf.text, word_end, backspace_key_pressed);
        } else if let Some(cur) = word_end {
            buf.ac.record_cursor_move(&buf.text, cur);
        }

        // Manual Ctrl+Space autocomplete trigger (matches Roblox Studio).
        let manual_ac = ac_enabled
            && ui.ctx().memory(|m| m.has_focus(editor_id))
            && ui.ctx().input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Space));
        if manual_ac {
            buf.ac.suppressed_by_backspace = false;
            buf.ac.consecutive_backspaces = 0;
            buf.ac.suppressed_line = None;
            buf.ac.suppressed_word_start = None;
        }
        // Update built-in autocomplete candidates whenever text changes or Ctrl+Space is pressed.
        if !ac_enabled {
            buf.ac.open = false;
            buf.ac.items.clear();
        } else if (changed || manual_ac) && accept_ac_idx.is_none() && doc_undo_label.is_none() {
            if buf.ac.suppressed_by_backspace && !manual_ac {
                buf.ac.open = false;
                buf.ac.items.clear();
            } else if let Some(cur) = word_end {
                let dynamic_locals = scrape_dynamic_identifiers(&buf.text);
                if let Some((ac_ctx, items)) = build_completions_with_doc(&buf.text, cur, Some(&self.game.doc), Some(r), &buf.completions) {
                    buf.ac.update_from_completions(&buf.text, cur, &ac_ctx, items, &dynamic_locals);
                } else {
                    buf.ac.open = false;
                    buf.ac.items.clear();
                }
            } else {
                buf.ac.open = false;
                buf.ac.items.clear();
            }
        }

        if focused && ui.ctx().input(|i| i.key_pressed(egui::Key::F12)) {
            if let Some(cur) = state
                .as_ref()
                .and_then(|st| st.cursor.char_range())
                .map(|cr| cr.primary.index.0)
            {
                match crate::luau_intellisense::go_to_definition(&buf.text, cur, Some(&self.game.doc), Some(r)) {
                    Some(crate::luau_intellisense::GoToTarget::Line(target_line)) => {
                        self.scripts.goto.insert(r, target_line);
                    }
                    Some(crate::luau_intellisense::GoToTarget::Script(target_ref)) => {
                        self.open_script.push(target_ref);
                    }
                    None => {}
                }
            }
        }
        if let (Some(line), Some(mut st)) = (goto, state.clone()) {
            // (the profiler's jump: the cursor at the line's start, focused)
            let at = crate::plugin_host::script_docs::index_of(&buf.text, line as i64, 1);
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(at),
            )));
            st.store(ui.ctx(), editor_id);
            ui.ctx().memory_mut(|m| m.request_focus(editor_id));
            self.scripts.goto.remove(&r);
        }
        if let Some((sel, mut st)) =
            crate::plugin_host::script_docs::take_selection_request(r).zip(state)
        {
            let a = crate::plugin_host::script_docs::index_of(&buf.text, sel.0, sel.1);
            let b = crate::plugin_host::script_docs::index_of(&buf.text, sel.2, sel.3);
            st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(b),
                egui::text::CCursor::new(a),
            )));
            st.store(ui.ctx(), editor_id);
        }

        #[cfg(target_os = "android")]
        if ui.ctx().memory(|m| m.has_focus(editor_id)) {
            if let Some(cr) = egui::TextEdit::load_state(ui.ctx(), editor_id)
                .and_then(|st| st.cursor.char_range())
            {
                let [lo, hi] = cr.sorted_cursors();
                let total = buf.text.chars().count();
                let a = lo.index.0.min(total);
                let b = hi.index.0.min(total);
                let half = 64usize;
                let (win_start, win_end) = if b.saturating_sub(a) <= 128 {
                    (a.saturating_sub(half), b.saturating_add(half).min(total))
                } else {
                    let primary = cr.primary.index.0.min(total);
                    let s = primary.saturating_sub(half);
                    (s, s.saturating_add(128).min(total))
                };
                let clamped_a = a.clamp(win_start, win_end);
                let clamped_b = b.clamp(win_start, win_end);
                let mut win_start_byte = buf.text.len();
                let mut win_end_byte = buf.text.len();
                let mut a_byte = buf.text.len();
                let mut b_byte = buf.text.len();
                for (ci, (bi, _)) in buf.text.char_indices().enumerate() {
                    if ci == win_start {
                        win_start_byte = bi;
                    }
                    if ci == clamped_a {
                        a_byte = bi;
                    }
                    if ci == clamped_b {
                        b_byte = bi;
                    }
                    if ci == win_end {
                        win_end_byte = bi;
                        break;
                    }
                }
                let window = &buf.text[win_start_byte..win_end_byte];
                let sel_start_utf16 = buf.text[win_start_byte..a_byte].encode_utf16().count();
                let sel_end_utf16 = sel_start_utf16 + buf.text[a_byte..b_byte].encode_utf16().count();
                crate::android::ime_bridge::sync_surrounding_text(window, sel_start_utf16, sel_end_utf16);
            }
        }

        if changed {
            let text = self
                .scripts
                .bufs
                .get(&r)
                .map(|b| b.text.clone())
                .unwrap_or_default();
            // ScriptEditorService's TextDocumentDidChange for the person's typing.
            if let Some(c) = crate::plugin_host::script_docs::diff(&source, &text) {
                crate::plugin_host::script_docs::changed(r, vec![c]);
            }
            // Plugins' autocomplete for the word being typed.
            let pos = word_end.map(|i| crate::plugin_host::script_docs::pos_of(&text, i));
            let (undo_label, merge_key) = match doc_undo_label {
                Some(label) => (label, None),
                None => ("Edit script", Some(format!("source:{r:?}"))),
            };
            self.game.doc.set_props(
                undo_label,
                vec![(r, rbx_dom_weak::ustr("Source"), Variant::String(text.clone()))],
                merge_key,
            );
            if let Some(b) = self.scripts.bufs.get_mut(&r) {
                b.last_doc_source = text.clone();
            }
            let typing_word = word_end.is_some_and(|word_end| {
                let c: Vec<char> = text.chars().collect();
                let i = word_end.min(c.len());
                i > 0
                    && (c[i - 1].is_alphanumeric()
                        || c[i - 1] == '_'
                        || c[i - 1] == '.'
                        || c[i - 1] == ':')
            });
            let items = match (pos, typing_word) {
                (Some((line, ch)), true) => self
                    .plugins
                    .with_edit(&mut self.game.doc, |rt| {
                        let lua = &rt.lua;
                        if crate::plugin_host::api::script_editor::has_callbacks(lua).0 {
                            crate::plugin_host::api::script_editor::autocomplete(lua, r, line, ch)
                                .unwrap_or_default()
                        } else {
                            Vec::new()
                        }
                    })
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            if let Some(b) = self.scripts.bufs.get_mut(&r) {
                b.completions = items;
                // Re-merge plugin items into the open popup if any arrived.
                if ac_enabled && !b.ac.suppressed_by_backspace && !b.completions.is_empty() && accept_ac_idx.is_none() {
                    if let Some(cur) = word_end {
                        let dynamic_locals = scrape_dynamic_identifiers(&b.text);
                        if let Some((ac_ctx, merged)) =
                            build_completions_with_doc(&b.text, cur, Some(&self.game.doc), Some(r), &b.completions)
                        {
                            b.ac.update_from_completions(&b.text, cur, &ac_ctx, merged, &dynamic_locals);
                        }
                    }
                }
            }
        }

        // Commit Portrait helper bar state and keep focus on the code editor after bar actions.
        self.scripts.portrait_select_mode = bar_select_mode;
        self.scripts.portrait_slider_norm = bar_slider_norm;
        self.scripts.portrait_slide_accum = bar_slide_accum;
        self.scripts.portrait_slider_rect = bar_slider_rect;
        if bar_acted || bar_keep_kb {
            self.scripts.portrait_bar_keep_kb_frames = 12;
        } else {
            self.scripts.portrait_bar_keep_kb_frames = self.scripts.portrait_bar_keep_kb_frames.saturating_sub(1);
        }
        let keep_kb_active = self.scripts.portrait_bar_keep_kb_frames > 0;
        self.scripts.portrait_bar_keep_kb = keep_kb_active;
        if !bar_events.is_empty() {
            self.scripts.portrait_queued_events.extend(bar_events);
        }
        let other_script_input_focused = ui.ctx().memory(|m| {
            m.has_focus(find_id) || m.has_focus(replace_id) || m.has_focus(goto_id)
        });
        if keep_kb_active && !other_script_input_focused && (bar_acted || bar_keep_kb) {
            ui.ctx().memory_mut(|m| {
                if !m.has_focus(editor_id) {
                    m.request_focus(editor_id);
                }
                m.set_focus_lock_filter(
                    editor_id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        tab: true,
                        escape: false,
                    },
                );
            });
            ui.ctx().request_repaint();
        }

        // Apply toolbar button actions after mutable borrows of `buf` are done.
        if save_to_edit {
            self.save_playtest_script_to_edit(r);
        }
        if toggle_maximize {
            if is_maximized {
                self.scripts.maximized = None;
                self.scripts.portrait_bar_keep_kb = false;
                self.scripts.portrait_bar_keep_kb_frames = 0;
                if self.scripts.script_portrait {
                    self.scripts.script_portrait = false;
                    self.sync_orientation(true);
                }
            } else {
                self.scripts.maximized = Some(r);
            }
        }
        if toggle_portrait {
            let next_portrait = !is_portrait;
            self.scripts.script_portrait = next_portrait;
            // Portrait mode always opens the Script Editor fullscreen so dock panels
            // never squeeze or hide buttons behind them.
            if next_portrait {
                self.scripts.maximized = Some(r);
            }
            self.sync_orientation(true);
        }

        if buf_needs_repaint(self.scripts.bufs.get(&r)) {
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        }
    }

    /// Opens the script at instance path `path` (as the profiler names it),
    /// at `line` if given. False when no script has that path.
    pub fn open_script_named(&mut self, path: &str, line: Option<u32>) -> bool {
        let found = self
            .game
            .doc
            .dom
            .descendants()
            .filter(|i| matches!(i.class.as_str(), "Script" | "LocalScript" | "ModuleScript"))
            .map(|i| i.referent())
            .find(|&r| self.full_name(r) == path);
        match found {
            Some(r) => {
                self.open_script.push(r);
                if let Some(l) = line {
                    self.scripts.goto.insert(r, l as usize);
                }
                true
            }
            None => {
                self.warn(format!("MicroProfiler: no script named {path} in the DataModel being shown"));
                false
            }
        }
    }

    /// Opens the script matching a debugger source path (handling StarterPlayer /
    /// StarterGui / StarterPack runtime clone aliases) and scrolls to `line` (1-based).
    pub fn open_debugger_source(&mut self, source: &str, line: Option<usize>) -> bool {
        let target_norm = rostudio_engine::debugger::normalize_source(source);
        if target_norm.is_empty() {
            return false;
        }

        let mut exact_hit: Option<Ref> = None;
        let mut alias_hit: Option<Ref> = None;

        for inst in self.game.doc.dom.descendants() {
            if !is_script_class(inst.class.as_str()) {
                continue;
            }
            let r = inst.referent();
            let tree_path = crate::mcp::tree::path(&self.game.doc, r);
            let dot_path = self.full_name(r);
            if rostudio_engine::debugger::normalize_source(&tree_path) == target_norm
                || rostudio_engine::debugger::normalize_source(&dot_path) == target_norm
            {
                exact_hit = Some(r);
                break;
            }
            if alias_hit.is_none()
                && (rostudio_engine::debugger::source_matches(source, &tree_path)
                    || rostudio_engine::debugger::source_matches(source, &dot_path))
            {
                alias_hit = Some(r);
            }
        }

        let Some(matched_ref) = exact_hit.or(alias_hit) else {
            return false;
        };
        self.open_script.push(matched_ref);
        if let Some(target_line) = line.filter(|&l| l > 0) {
            self.scripts.goto.insert(matched_ref, target_line);
        }
        true
    }

    fn full_name(&self, r: Ref) -> String {
        let root = self.game.doc.dom.root_ref();
        let mut parts = Vec::new();
        let mut cur = r;
        while let Some(i) = self.game.doc.dom.get_by_ref(cur) {
            if cur == root {
                break;
            }
            parts.push(i.name.clone());
            cur = i.parent();
        }
        parts.reverse();
        parts.join(".")
    }
}

pub(crate) fn is_script_class(class: &str) -> bool {
    matches!(class, "Script" | "LocalScript" | "ModuleScript")
}

/// Returns the dot-separated DataModel path of `r` (e.g. `ServerScriptService.MyScript`).
pub(crate) fn instance_path_in_doc(doc: &rostudio_core::doc::Document, r: Ref) -> Option<String> {
    doc.dom.get_by_ref(r)?;
    let root = doc.dom.root_ref();
    let mut segments: Vec<&str> = Vec::new();
    let mut cur = r;
    while let Some(inst) = doc.dom.get_by_ref(cur) {
        if cur == root {
            break;
        }
        segments.push(inst.name.as_str());
        cur = inst.parent();
    }
    segments.reverse();
    Some(segments.join("."))
}

/// Maps a Playtest script path to candidate Edit DataModel paths, handling
/// exact paths as well as runtime clones under `Players.<Name>` and `Workspace.<Name>`.
pub(crate) fn candidate_edit_paths(play_path: &str) -> Vec<String> {
    let mut candidates = vec![play_path.to_owned()];

    if let Some(after_players) = play_path.strip_prefix("Players.") {
        let mut parts = after_players.splitn(3, '.');
        let _player_name = parts.next();
        if let (Some(container), Some(rest)) = (parts.next(), parts.next()) {
            let mapped = match container {
                "PlayerScripts" => Some(format!("StarterPlayer.StarterPlayerScripts.{rest}")),
                "PlayerGui" => Some(format!("StarterGui.{rest}")),
                "Backpack" => Some(format!("StarterPack.{rest}")),
                _ => None,
            };
            if let Some(path) = mapped {
                candidates.push(path);
            }
        }
    } else if let Some(after_ws) = play_path.strip_prefix("Workspace.") {
        if let Some((_, rest)) = after_ws.split_once('.') {
            candidates.push(format!("StarterPlayer.StarterCharacterScripts.{rest}"));
        }
    }

    candidates
}

#[derive(Clone, Debug)]
struct ScriptLookupInfo {
    r: Ref,
    path: Option<String>,
    class: Option<String>,
    name: Option<String>,
}

impl ScriptLookupInfo {
    fn from_doc(doc: &rostudio_core::doc::Document, r: Ref) -> Self {
        let inst = doc.dom.get_by_ref(r);
        Self {
            r,
            path: instance_path_in_doc(doc, r),
            class: inst.map(|i| i.class.to_string()),
            name: inst.map(|i| i.name.clone()),
        }
    }
}

fn find_matching_script_by_lookup(
    edit_doc: &rostudio_core::doc::Document,
    lookup: &ScriptLookupInfo,
) -> Option<Ref> {
    // 1. Direct Ref match when preserved across Playtest/Edit copies.
    if let Some(inst) = edit_doc.dom.get_by_ref(lookup.r) {
        if is_script_class(inst.class.as_str())
            && lookup.class.as_deref().is_none_or(|c| c == inst.class.as_str())
            && lookup.name.as_deref().is_none_or(|n| n == inst.name.as_str())
        {
            return Some(lookup.r);
        }
    }

    // 2. Hierarchical path match (including Starter* runtime clone remappings).
    let play_path = lookup.path.as_deref()?;
    for candidate in candidate_edit_paths(play_path) {
        let mut class_mismatch_fallback: Option<Ref> = None;
        for inst in edit_doc.dom.descendants() {
            if !is_script_class(inst.class.as_str()) {
                continue;
            }
            let r = inst.referent();
            if instance_path_in_doc(edit_doc, r).as_deref() != Some(candidate.as_str()) {
                continue;
            }
            if lookup.class.as_deref() == Some(inst.class.as_str()) {
                return Some(r);
            }
            if class_mismatch_fallback.is_none() {
                class_mismatch_fallback = Some(r);
            }
        }
        if class_mismatch_fallback.is_some() {
            return class_mismatch_fallback;
        }
    }

    None
}

/// Finds the script in `edit_doc` corresponding to `play_ref` in `play_doc`.
pub(crate) fn find_matching_script_in_edit_doc(
    play_doc: &rostudio_core::doc::Document,
    edit_doc: &rostudio_core::doc::Document,
    play_ref: Ref,
) -> Option<Ref> {
    let lookup = ScriptLookupInfo::from_doc(play_doc, play_ref);
    find_matching_script_by_lookup(edit_doc, &lookup)
}

fn save_script_source_with_lookup(
    edit_doc: &mut rostudio_core::doc::Document,
    lookup: &ScriptLookupInfo,
    source: &str,
) -> Result<(Ref, String), String> {
    let Some(edit_ref) = find_matching_script_by_lookup(edit_doc, lookup) else {
        let label = lookup
            .name
            .as_deref()
            .or(lookup.path.as_deref())
            .unwrap_or("Script");
        return Err(format!("Could not find {label} in Edit mode"));
    };
    let name = edit_doc
        .dom
        .get_by_ref(edit_ref)
        .map(|i| i.name.clone())
        .unwrap_or_else(|| "Script".to_owned());
    edit_doc.set_props(
        "Save script from Playtest",
        vec![(
            edit_ref,
            rbx_dom_weak::ustr("Source"),
            Variant::String(source.to_owned()),
        )],
        None,
    );
    Ok((edit_ref, name))
}

/// Saves `source` from a Playtest script `play_ref` back into `edit_doc`,
/// returning `(edit_ref, script_name)` on success.
#[cfg(test)]
pub(crate) fn save_script_source_to_edit_doc(
    play_doc: &rostudio_core::doc::Document,
    edit_doc: &mut rostudio_core::doc::Document,
    play_ref: Ref,
    source: &str,
) -> Result<(Ref, String), String> {
    let lookup = ScriptLookupInfo::from_doc(play_doc, play_ref);
    save_script_source_with_lookup(edit_doc, &lookup, source)
}

fn buf_needs_repaint(b: Option<&ScriptBuf>) -> bool {
    b.is_some_and(|b| b.checked.as_deref() != Some(b.text.as_str()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct AtlasStamp {
    generation: u64,
    size: [usize; 2],
    ppp_bits: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct GutterCacheKey {
    lines: usize,
    error_line: Option<usize>,
    active_line: Option<usize>,
    font_size_bits: u32,
    danger_rgba: [u8; 4],
    text_rgba: [u8; 4],
    dim_rgba: [u8; 4],
    atlas: AtlasStamp,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct HighlightCacheKey {
    text_hash: u64,
    text_len: usize,
    error_line: Option<usize>,
    wrap: bool,
    wrap_width_bits: u32,
    font_size_bits: u32,
    matches_hash: u64,
    theme_rgba: [[u8; 4]; 3],
    atlas: AtlasStamp,
}

#[derive(Clone)]
struct CachedGalley<K> {
    key: K,
    galley: Arc<egui::Galley>,
}

fn fetch_or_build_galley<K>(
    ctx: &egui::Context,
    cache_id: egui::Id,
    key: K,
    build: impl FnOnce() -> Arc<egui::Galley>,
) -> Arc<egui::Galley>
where
    K: Clone + PartialEq + Send + Sync + 'static,
{
    let cached = ctx.data(|store| {
        store
            .get_temp::<CachedGalley<K>>(cache_id)
            .filter(|entry| entry.key == key)
            .map(|entry| entry.galley)
    });
    if let Some(galley) = cached {
        return galley;
    }
    let built = build();
    ctx.data_mut(|store| {
        store.insert_temp(
            cache_id,
            CachedGalley {
                key,
                galley: Arc::clone(&built),
            },
        );
    });
    built
}

fn hash_str(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn hash_pair<A: std::hash::Hash, B: std::hash::Hash>(a: &A, b: &B) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    a.hash(&mut h);
    b.hash(&mut h);
    h.finish()
}

fn hovered_line_index(pointer_y: f32, top_y: f32, line_h: f32, total_lines: usize) -> usize {
    let step = line_h.max(1.0);
    let idx = ((pointer_y - top_y) / step).floor() as isize + 1;
    idx.clamp(1, total_lines.max(1) as isize) as usize
}

fn filter_line_diagnostics<'a>(
    diagnostics: &'a [crate::luau_intellisense::ScriptDiagnostic],
    line: usize,
) -> Vec<&'a crate::luau_intellisense::ScriptDiagnostic> {
    diagnostics.iter().filter(|d| d.line == line).collect()
}

fn render_diagnostic_tooltip_rows(
    ui: &mut egui::Ui,
    diagnostics: &[&crate::luau_intellisense::ScriptDiagnostic],
    pal: &crate::studio_ui::theme::ThemePalette,
) {
    for d in diagnostics {
        let fg = match d.severity {
            crate::luau_intellisense::ScriptDiagSeverity::Error => pal.danger,
            _ => pal.warning,
        };
        ui.label(
            RichText::new(format!("[{}] {}", d.code, d.message))
                .small()
                .color(fg),
        );
    }
}

fn monospace_glyph_advance(ui: &egui::Ui, font: &FontId) -> f32 {
    ui.fonts_mut(|f| f.glyph_width(font, ' ')).max(6.0)
}

/// Maps a 1-based line number and 0-based character column range `[col_start, col_end)`
/// to global 0-based character indices `(start_char, end_char)` in `text`.
/// Falls back to the line's trimmed non-whitespace span when `col_end <= col_start`.
fn diagnostic_char_span(
    text: &str,
    line_1based: usize,
    col_start: usize,
    col_end: usize,
) -> Option<(usize, usize)> {
    if line_1based == 0 {
        return None;
    }
    let mut line_char_start = 0usize;
    for (idx, raw_line) in text.split('\n').enumerate() {
        let raw_chars = raw_line.chars().count();
        if idx + 1 == line_1based {
            let clean_line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            let line_char_len = clean_line.chars().count();
            if col_end > col_start && col_start < line_char_len {
                let s = col_start;
                let e = col_end.min(line_char_len);
                return Some((line_char_start + s, line_char_start + e));
            }
            let lead = clean_line
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .count();
            let trimmed_end = clean_line
                .trim_end_matches([' ', '\t'])
                .chars()
                .count();
            return if trimmed_end > lead {
                Some((line_char_start + lead, line_char_start + trimmed_end))
            } else {
                Some((line_char_start + lead, line_char_start + lead))
            };
        }
        line_char_start += raw_chars + 1;
    }
    None
}

/// Returns the 1-based line number containing global 0-based character index `char_idx`.
fn line_1based_for_char_index(text: &str, char_idx: usize) -> usize {
    text.chars()
        .take(char_idx)
        .filter(|&c| c == '\n')
        .count()
        + 1
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SquiggleSegment {
    x0: f32,
    x1: f32,
    y_base: f32,
}

/// Computes screen-space squiggle segments for `[start_char, end_char)` using exact
/// `egui::Galley` row/glyph geometry, strictly clamped to each row's bounds and `clip_rect`.
fn compute_squiggle_segments(
    galley: &egui::Galley,
    galley_pos: egui::Pos2,
    clip_rect: egui::Rect,
    start_char: usize,
    end_char: usize,
    fallback_char_w: f32,
) -> Vec<SquiggleSegment> {
    if galley.rows.is_empty() || !clip_rect.is_positive() {
        return Vec::new();
    }
    let galley_origin = galley_pos.to_vec2() - egui::vec2(galley.rect.left(), 0.0);
    let is_empty_span = end_char <= start_char;
    let c0 = egui::text::CCursor {
        index: start_char.into(),
        prefer_next_row: !is_empty_span,
    };
    let c1 = egui::text::CCursor {
        index: end_char.max(start_char).into(),
        prefer_next_row: false,
    };
    let lc0 = galley.layout_from_cursor(c0);
    let lc1 = galley.layout_from_cursor(c1);
    let first_row = lc0.row.min(lc1.row);
    let last_row = lc0.row.max(lc1.row);

    let mut segments = Vec::new();
    for row_idx in first_row..=last_row {
        let Some(row) = galley.rows.get(row_idx) else {
            continue;
        };
        let row_min_y = row.min_y() + galley_origin.y;
        let row_max_y = row.max_y() + galley_origin.y;
        if row_max_y < clip_rect.min.y || row_min_y > clip_rect.max.y {
            continue;
        }
        let y_base = (row_max_y - 1.5).clamp(row_min_y + 1.2, (row_max_y - 1.2).max(row_min_y + 1.2));

        let row_left = row.pos.x + galley_origin.x;
        let row_right = row.pos.x + row.size.x + galley_origin.x;
        let raw_x0 = if row_idx == lc0.row {
            row.x_offset(lc0.column) + row_left
        } else {
            row_left
        };
        let raw_x1 = if is_empty_span {
            raw_x0 + fallback_char_w.max(6.0)
        } else if row_idx == lc1.row {
            (row.x_offset(lc1.column) + row_left).min(row_right)
        } else {
            row_right
        };

        let x0 = raw_x0.max(clip_rect.min.x);
        let x1 = raw_x1.min(clip_rect.max.x);
        if x1 - x0 >= 1.5 {
            segments.push(SquiggleSegment { x0, x1, y_base });
        }
    }
    segments
}

/// Generates zig-zag wave vertices strictly bounded within `[seg.x0, seg.x1]`
/// and `[seg.y_base - 1.2, seg.y_base + 1.2]`.
fn squiggle_wave_points(seg: SquiggleSegment) -> Vec<egui::Pos2> {
    let mut pts = Vec::new();
    let step = 3.0_f32;
    let amp = 1.2_f32;
    let mut x = seg.x0;
    let mut up = true;
    while x < seg.x1 {
        pts.push(egui::pos2(x, seg.y_base + if up { -amp } else { amp }));
        x += step;
        up = !up;
    }
    if pts.last().is_none_or(|p| (seg.x1 - p.x) > 0.25) {
        pts.push(egui::pos2(seg.x1, seg.y_base + if up { -amp } else { amp }));
    }
    pts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        let t = tokenize("local x = 5 -- hi\nprint(\"a\")");
        let kinds: Vec<Tok> = t
            .iter()
            .filter(|(_, k)| *k != Tok::Plain || false)
            .map(|(_, k)| *k)
            .collect();
        assert_eq!(kinds[0], Tok::Keyword);
        assert!(
            kinds.contains(&Tok::Num)
                && kinds.contains(&Tok::Comment)
                && kinds.contains(&Tok::Str)
                && kinds.contains(&Tok::Global)
        );
    }

    #[test]
    fn syntax_error_line() {
        let e = runtime::check_syntax("local a = 1\nlocal = 2\n", "Workspace.S").unwrap();
        assert_eq!(e.0, 2, "{e:?}");
    }

    #[test]
    fn autocomplete_keywords_and_stdlib() {
        let (ctx, items) = build_completions("loc", 3, &[]).unwrap();
        assert_eq!(ctx.replace_start, 0);
        assert!(items.iter().any(|i| i.label == "local" && i.kind == AcKind::Keyword));

        let (_, items) = build_completions("task.", 5, &[]).unwrap();
        assert!(items.iter().any(|i| i.label == "wait"));
        assert!(items.iter().any(|i| i.label == "spawn"));

        let (_, items) = build_completions("game:", 5, &[]).unwrap();
        assert!(items.iter().any(|i| i.label == "GetService"));
        assert!(items.iter().any(|i| i.label == "FindFirstChild"));
    }

    #[test]
    fn autocomplete_dynamic_identifiers() {
        let src = "local mySpeed = 16\nfunction jumpBoost(power)\nend\nmyS";
        let (_, items) = build_completions(src, src.len(), &[]).unwrap();
        assert!(items.iter().any(|i| i.label == "mySpeed" && i.kind == AcKind::Local));
    }

    #[test]
    fn auto_close_skip_and_backspace() {
        // Auto-close `(`
        let (t, c) = apply_auto_edit("print", 5, "print(", 6).unwrap();
        assert_eq!(t, "print()");
        assert_eq!(c, 6);

        // Smart skip-over `)`
        let (t, c) = apply_auto_edit("print()", 6, "print())", 7).unwrap();
        assert_eq!(t, "print()");
        assert_eq!(c, 7);

        // Smart backspace on empty `()`
        let (t, c) = apply_auto_edit("print()", 6, "print)", 5).unwrap();
        assert_eq!(t, "print");
        assert_eq!(c, 5);

        // Auto-close quotes & skip-over
        let (t, c) = apply_auto_edit("local s = ", 10, "local s = \"", 11).unwrap();
        assert_eq!(t, "local s = \"\"");
        assert_eq!(c, 11);
        let (t, c) = apply_auto_edit("local s = \"\"", 11, "local s = \"\"\"", 12).unwrap();
        assert_eq!(t, "local s = \"\"");
        assert_eq!(c, 12);
    }

    #[test]
    fn auto_close_luau_blocks() {
        // `if ... then`
        let (t, c) = apply_auto_edit("  if x then", 11, "  if x then\n", 12).unwrap();
        assert_eq!(t, "  if x then\n      \n  end");
        assert_eq!(c, 18);

        // `function foo()`
        let (t, c) = apply_auto_edit("local function foo()", 20, "local function foo()\n", 21).unwrap();
        assert_eq!(t, "local function foo()\n    \nend");
        assert_eq!(c, 25);

        // `repeat`
        let (t, c) = apply_auto_edit("repeat", 6, "repeat\n", 7).unwrap();
        assert_eq!(t, "repeat\n    \nuntil ");
        assert_eq!(c, 11);

        // Already balanced `if ... then ... end` should indent without inserting another `end`
        let (t, c) = apply_auto_edit("if x then\nend", 9, "if x then\n\nend", 10).unwrap();
        assert_eq!(t, "if x then\n    \nend");
        assert_eq!(c, 14);
        assert_eq!(t.matches("end").count(), 1);
    }

    #[test]
    fn find_and_replace_matches() {
        let src = "local foo = Foo + foo\nprint(FOO)";
        let m_ci = find_matches_in_text(src, "foo", false);
        assert_eq!(m_ci.len(), 4);
        let m_cs = find_matches_in_text(src, "foo", true);
        assert_eq!(m_cs.len(), 2);

        let (replaced, count) = replace_all_in_text(src, "foo", "bar", false);
        assert_eq!(count, 4);
        assert_eq!(replaced, "local bar = bar + bar\nprint(bar)");

        let (replaced_cs, count_cs) = replace_all_in_text(src, "foo", "bar", true);
        assert_eq!(count_cs, 2);
        assert_eq!(replaced_cs, "local bar = Foo + bar\nprint(FOO)");
    }

    #[test]
    fn toggle_comment_single_and_multi_line() {
        let (t, lo, hi) = toggle_comment_lines("    local x = 1", 8, 8);
        assert_eq!(t, "    -- local x = 1");
        assert_eq!((lo, hi), (11, 11));

        let (t2, lo2, hi2) = toggle_comment_lines(&t, lo, hi);
        assert_eq!(t2, "    local x = 1");
        assert_eq!((lo2, hi2), (8, 8));

        let multi = "  local a = 1\n  local b = 2\n  local c = 3";
        let (tm, mlo, mhi) = toggle_comment_lines(multi, 2, 26);
        assert_eq!(tm, "  -- local a = 1\n  -- local b = 2\n  local c = 3");
        let (tm2, _, _) = toggle_comment_lines(&tm, mlo, mhi);
        assert_eq!(tm2, multi);
    }

    #[test]
    fn highlights_const_and_contextual_export() {
        let src = "export const MAX = 10
export local x = 1
export function foo()
end
export type Foo = number
local export = 5
print(m.export)";
        let toks: Vec<(&str, Tok)> = tokenize(src)
            .into_iter()
            .map(|(r, k)| (&src[r], k))
            .filter(|(s, _)| !s.trim().is_empty())
            .collect();

        // First 4 `export` occurrences (before const/local/function/type) must be Tok::Keyword.
        let export_toks: Vec<Tok> = toks
            .iter()
            .filter(|(s, _)| *s == "export")
            .map(|(_, k)| *k)
            .collect();
        assert_eq!(
            export_toks,
            vec![
                Tok::Keyword,
                Tok::Keyword,
                Tok::Keyword,
                Tok::Keyword,
                Tok::Plain,
                Tok::Plain,
            ]
        );
        assert!(toks.iter().any(|(s, k)| *s == "const" && *k == Tok::Keyword));
    }

    #[test]
    fn auto_close_if_local_while_local_and_export_function() {
        // `if local x = foo() then`
        let (t, _) = apply_auto_edit(
            "if local x = foo() then",
            23,
            "if local x = foo() then
",
            24,
        )
        .unwrap();
        assert_eq!(t, "if local x = foo() then
    
end");

        // `elseif local y = bar() then` should NOT insert another `end`
        assert!(line_block_closer("elseif local y = bar() then").is_none());

        // `while local item = next() do`
        let (t, _) = apply_auto_edit(
            "while local item = next() do",
            28,
            "while local item = next() do
",
            29,
        )
        .unwrap();
        assert_eq!(t, "while local item = next() do
    
end");

        // `export function greet(name)`
        let (t, _) = apply_auto_edit(
            "export function greet(name)",
            27,
            "export function greet(name)
",
            28,
        )
        .unwrap();
        assert_eq!(t, "export function greet(name)
    
end");

        // `if local` expression should not unbalance block_balance
        let expr_src = "local v = if local x = opt then x else 0
if ok then
end";
        assert_eq!(block_balance(expr_src), (0, 0));
    }

    #[test]
    fn manual_newline_auto_indent_desktop_and_android_ime() {
        // Android IME commits "then\n" in a single frame (multi-char insert)
        let (t, c) = apply_auto_edit("if x ", 5, "if x then\n", 10).unwrap();
        assert_eq!(t, "if x then\n    \nend");
        assert_eq!(c, 14);

        // Android IME with composing selection (`prev_cursor == None`)
        let (t, c) = apply_newline_auto_indent("for i = 1, 10 ", "for i = 1, 10 do\n", 17).unwrap();
        assert_eq!(t, "for i = 1, 10 do\n    \nend");
        assert_eq!(c, 21);

        // `else` and `elseif ... then` indent one level deeper without adding `end`
        let (t, c) = apply_auto_edit("  else", 6, "  else\n", 7).unwrap();
        assert_eq!(t, "  else\n      ");
        assert_eq!(c, 13);

        let (t, c) = apply_auto_edit("  elseif y then", 15, "  elseif y then\n", 16).unwrap();
        assert_eq!(t, "  elseif y then\n      ");
        assert_eq!(c, 22);

        // Bracket pair `{|}` split on Enter
        let (t, c) = apply_auto_edit("local t = {}", 11, "local t = {\n}", 12).unwrap();
        assert_eq!(t, "local t = {\n    \n}");
        assert_eq!(c, 16);

        // Unclosed `{` or `(` indents one level deeper
        let (t, c) = apply_auto_edit("local t = {", 11, "local t = {\n", 12).unwrap();
        assert_eq!(t, "local t = {\n    ");
        assert_eq!(c, 16);

        let (t, c) = apply_auto_edit("call(", 5, "call(\n", 6).unwrap();
        assert_eq!(t, "call(\n    ");
        assert_eq!(c, 10);

        // Multi-line paste must NOT trigger auto-indent
        assert!(apply_newline_auto_indent("", "if x then\nprint(1)\n", 20).is_none());

        // Backspace landing right after an existing newline must NOT trigger auto-indent
        assert!(apply_newline_auto_indent("if x then\nx", "if x then\n", 10).is_none());
    }

    #[test]
    fn playtest_script_save_matches_by_path_and_marks_edit_doc_dirty() {
        use rbx_dom_weak::InstanceBuilder;
        use rostudio_core::doc::Document;

        let service_or_insert = |doc: &mut Document, name: &str| -> Ref {
            let root = doc.dom.root_ref();
            doc.dom
                .get_by_ref(root)
                .unwrap()
                .children()
                .iter()
                .copied()
                .find(|&c| doc.dom.get_by_ref(c).is_some_and(|i| i.name == name))
                .unwrap_or_else(|| doc.insert(root, InstanceBuilder::new(name).with_name(name)))
        };

        let mut edit_doc = Document::new_place();
        let edit_sss = service_or_insert(&mut edit_doc, "ServerScriptService");
        let edit_script = edit_doc.insert(
            edit_sss,
            InstanceBuilder::new("Script")
                .with_name("MainLoop")
                .with_property("Source", Variant::String("print('old')".into())),
        );
        let edit_sp = service_or_insert(&mut edit_doc, "StarterPlayer");
        let edit_sps = edit_doc.insert(edit_sp, InstanceBuilder::new("StarterPlayerScripts").with_name("StarterPlayerScripts"));
        let edit_local = edit_doc.insert(
            edit_sps,
            InstanceBuilder::new("LocalScript")
                .with_name("ClientHud")
                .with_property("Source", Variant::String("print('hud old')".into())),
        );
        edit_doc.mark_saved_at(edit_doc.revision);
        assert!(!edit_doc.dirty());

        // Separate Playtest DataModel with distinct Refs (simulating cloned server/client DOM).
        let mut play_doc = Document::new_place();
        let play_sss = service_or_insert(&mut play_doc, "ServerScriptService");
        let play_script = play_doc.insert(
            play_sss,
            InstanceBuilder::new("Script")
                .with_name("MainLoop")
                .with_property("Source", Variant::String("print('new from playtest')".into())),
        );
        assert_ne!(play_script, edit_script);

        // Save by exact hierarchical path: ServerScriptService.MainLoop
        let (saved_ref, saved_name) = save_script_source_to_edit_doc(
            &play_doc,
            &mut edit_doc,
            play_script,
            "print('new from playtest')",
        )
        .expect("should match ServerScriptService.MainLoop");
        assert_eq!(saved_ref, edit_script);
        assert_eq!(saved_name, "MainLoop");
        assert_eq!(
            edit_doc.prop(edit_script, "Source"),
            Some(Variant::String("print('new from playtest')".into()))
        );
        assert!(edit_doc.dirty(), "Edit document must be marked dirty after saving script from Playtest");

        // Save by runtime-cloned path: Players.Player1.PlayerScripts.ClientHud -> StarterPlayer.StarterPlayerScripts.ClientHud
        let play_players = service_or_insert(&mut play_doc, "Players");
        let player1 = play_doc.insert(play_players, InstanceBuilder::new("Player").with_name("Player1"));
        let ps = play_doc.insert(player1, InstanceBuilder::new("PlayerScripts").with_name("PlayerScripts"));
        let play_local = play_doc.insert(
            ps,
            InstanceBuilder::new("LocalScript")
                .with_name("ClientHud")
                .with_property("Source", Variant::String("print('hud updated')".into())),
        );
        let (saved_local_ref, saved_local_name) = save_script_source_to_edit_doc(
            &play_doc,
            &mut edit_doc,
            play_local,
            "print('hud updated')",
        )
        .expect("should remap Players.Player1.PlayerScripts.ClientHud to StarterPlayerScripts");
        assert_eq!(saved_local_ref, edit_local);
        assert_eq!(saved_local_name, "ClientHud");
        assert_eq!(
            edit_doc.prop(edit_local, "Source"),
            Some(Variant::String("print('hud updated')".into()))
        );

        // Dynamically created script absent from Edit mode returns an error cleanly.
        let runtime_only = play_doc.insert(
            play_sss,
            InstanceBuilder::new("Script").with_name("RuntimeOnly"),
        );
        assert!(save_script_source_to_edit_doc(&play_doc, &mut edit_doc, runtime_only, "-- test").is_err());
    }

    #[test]
    fn autocomplete_two_consecutive_backspaces_suppress_until_new_ident_or_word() {
        let mut ac = AutocompleteState::default();
        ac.open = true;

        // 1st backspace: not suppressed yet.
        ac.record_edit("local iden", Some(10), "local ide", Some(9), true);
        assert_eq!(ac.consecutive_backspaces, 1);
        assert!(!ac.suppressed_by_backspace);

        // 2nd consecutive backspace: suppresses and closes popup.
        ac.record_edit("local ide", Some(9), "local id", Some(8), true);
        assert_eq!(ac.consecutive_backspaces, 2);
        assert!(ac.suppressed_by_backspace);
        assert!(!ac.open);

        // 3rd consecutive backspace (IME-style without Key::Backspace): stays suppressed.
        ac.record_edit("local id", Some(8), "local i", Some(7), false);
        assert_eq!(ac.consecutive_backspaces, 3);
        assert!(ac.suppressed_by_backspace);

        // Typing a non-whitespace identifier char lifts suppression.
        ac.record_edit("local i", Some(7), "local ix", Some(8), false);
        assert_eq!(ac.consecutive_backspaces, 0);
        assert!(!ac.suppressed_by_backspace);

        // Re-trigger 2 backspaces, then move to a new line -> lifts suppression.
        ac.record_edit("local ix", Some(8), "local i", Some(7), true);
        ac.record_edit("local i", Some(7), "local ", Some(6), true);
        assert!(ac.suppressed_by_backspace);
        ac.record_cursor_move("local \nfoo", 10);
        assert!(!ac.suppressed_by_backspace);
    }

    #[test]
    fn autocomplete_exact_local_identifier_does_not_auto_accept_on_enter_or_tab() {
        let src = "local function run(id)
    local idList = {}
    id";
        let cur = src.chars().count();
        let (ac_ctx, items) = build_completions(src, cur, &[]).expect("completions for id");
        let dynamic = scrape_dynamic_identifiers(src);
        assert!(dynamic.iter().any(|d| d == "id"), "id must be scraped from parameters");

        let mut ac = AutocompleteState::default();
        ac.update_from_completions(src, cur, &ac_ctx, items, &dynamic);
        assert!(ac.open);
        assert!(ac.exact_local_match, "typed token `id` is an exact local match");
        assert!(
            !ac.can_accept_on_enter_or_tab(),
            "Enter/Tab must not overwrite exact local identifier `id` without explicit navigation"
        );

        // Explicitly navigating with arrow keys enables Enter/Tab acceptance.
        ac.user_navigated = true;
        assert!(ac.can_accept_on_enter_or_tab());
    }

    #[test]
    fn autocomplete_studio_setting_alias_and_effect() {
        let idx = crate::studio_settings::index("Script Editor", "Autocomplete")
            .expect("Script Editor/Autocomplete alias must resolve");
        assert!(crate::studio_settings::has_effect(&crate::studio_settings::DEFS[idx]));
        let orig = crate::studio_settings::flag("Script Editor", "Autocomplete", true);
        crate::studio_settings::set(
            "Script Editor",
            "Autocomplete",
            crate::studio_settings::Val::Bool(false),
        );
        assert!(!crate::studio_settings::flag("Script Editor", "Autocomplete", true));
        assert!(!crate::studio_settings::flag("Studio", "Enable Autocomplete", true));
        crate::studio_settings::set(
            "Script Editor",
            "Autocomplete",
            crate::studio_settings::Val::Bool(orig),
        );
    }

    #[test]
    fn select_all_cursor_range_covers_full_utf8_script() {
        assert!(select_all_cursor_range("").is_none());
        let src = "local msg = \"hello 🚀\"\nprint(msg)";
        let cr = select_all_cursor_range(src).expect("non-empty script must select all");
        let [lo, hi] = cr.sorted_cursors();
        assert_eq!(lo.index.0, 0);
        assert_eq!(hi.index.0, src.chars().count());
        assert!(!cr.is_empty());
    }

    #[test]
    fn script_header_partition_never_overlaps_across_mobile_and_tablet_widths() {
        let widths = [180.0_f32, 240.0, 320.0, 420.0, 640.0, 915.0, 1280.0];
        let right_needs = [60.0_f32, 120.0, 220.0, 340.0];
        let gap = 8.0_f32;
        for w in widths {
            let full = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(w, 24.0));
            for rw in right_needs {
                let (left, right) = script_header_partition(full, rw, gap, 88.0);
                assert!(left.min.x >= full.min.x);
                assert!(right.max.x <= full.max.x + 1e-3);
                assert!(
                    left.max.x <= right.min.x + 1e-3,
                    "w={w}, rw={rw}: left {left:?} overlapped right {right:?}"
                );
                if right.width() > 0.0 {
                    assert!(
                        right.min.x - left.max.x >= gap - 1e-3,
                        "w={w}, rw={rw}: gap < {gap}"
                    );
                }
            }
        }
    }

    #[test]
    fn ribbon_auto_collapses_in_scripting_mode_and_restores_for_viewport() {
        let mut ui_state = crate::studio_ui::UiState::default();
        assert!(!ui_state.ribbon_collapsed);
        assert!(!ui_state.effective_ribbon_collapsed());

        // Enter scripting mode -> auto-collapses without mutating persisted ribbon_collapsed.
        let r = Ref::new();
        ui_state.sync_script_ribbon_mode(Some(r));
        assert!(!ui_state.ribbon_collapsed);
        assert!(ui_state.ribbon_script_auto_collapsed);
        assert!(ui_state.effective_ribbon_collapsed());

        // User explicitly expands toolbar while scripting -> respected.
        ui_state.ribbon_script_user_expanded = true;
        ui_state.sync_script_ribbon_mode(Some(r));
        assert!(!ui_state.effective_ribbon_collapsed());

        // Returning to 3D viewport clears transient scripting flags & restores expanded ribbon.
        ui_state.sync_script_ribbon_mode(None);
        assert!(!ui_state.ribbon_collapsed);
        assert!(!ui_state.ribbon_script_auto_collapsed);
        assert!(!ui_state.ribbon_script_user_expanded);
        assert!(!ui_state.effective_ribbon_collapsed());

        // If user had manually collapsed the ribbon in 3D viewport, leaving scripting keeps it collapsed.
        ui_state.ribbon_collapsed = true;
        ui_state.sync_script_ribbon_mode(Some(r));
        assert!(ui_state.effective_ribbon_collapsed());
        ui_state.sync_script_ribbon_mode(None);
        assert!(ui_state.ribbon_collapsed);
        assert!(ui_state.effective_ribbon_collapsed());
    }

    #[test]
    fn diagnostic_char_span_handles_tabs_indentation_crlf_and_fallback() {
        let text = "local a = 1\r\n\t\tlocal Requester = foo()\n\t\t   \nlocal b = 2";
        // Explicit token span on line 2: "\t\tlocal Requester = foo()" -> "Requester" is cols 8..17
        let (s, e) = diagnostic_char_span(text, 2, 8, 17).expect("line 2 span");
        let chars: Vec<char> = text.chars().collect();
        let slice: String = chars[s..e].iter().collect();
        assert_eq!(slice, "Requester");

        // Fallback when col_end <= col_start underlines trimmed content only (skipping tabs)
        let (fs, fe) = diagnostic_char_span(text, 2, 0, 0).expect("line 2 fallback");
        let fslice: String = chars[fs..fe].iter().collect();
        assert_eq!(fslice, "local Requester = foo()");

        // Blank/whitespace-only line returns zero-width span at end of indent
        let (bs, be) = diagnostic_char_span(text, 3, 0, 0).expect("line 3 blank");
        assert_eq!(bs, be);

        // Out-of-bounds line 0 or past EOF returns None
        assert!(diagnostic_char_span(text, 0, 0, 1).is_none());
        assert!(diagnostic_char_span(text, 99, 0, 1).is_none());

        // line_1based_for_char_index matches exact lines
        assert_eq!(line_1based_for_char_index(text, 0), 1);
        assert_eq!(line_1based_for_char_index(text, s), 2);
    }

    #[test]
    fn squiggle_segments_align_to_galley_rows_with_tabs_and_strict_clamping() {
        let ctx = egui::Context::default();
        let font = FontId::monospace(13.0);

        // Build a 65-line script with tabs to catch cumulative vertical drift & tab x-offset bugs.
        let mut lines = Vec::new();
        for i in 1..=60 {
            lines.push(format!("local v{i} = {i}"));
        }
        lines.push("\t\tlocal Requester = Services.Players:GetPlayerByUserId(ReceiptInfo.PlayerId)".to_string());
        lines.push("\t\tif not Requester then".to_string());
        lines.push("\t\t\tlocal Ok = pcall(function()".to_string());
        lines.push("\t\t\t\tfor _, Callback in ipairs(Callbacks) do".to_string());
        let text = lines.join("\n");

        ctx.begin_pass(egui::RawInput::default());
        let galley = ctx.fonts_mut(|fonts| {
            fonts.layout_no_wrap(text.clone(), font.clone(), Color32::WHITE)
        });
        let mut pass_out = ctx.end_pass();
        pass_out.textures_delta.clear();
        let galley_pos = egui::pos2(48.0, 20.0);
        let full_clip = egui::Rect::from_min_max(
            egui::pos2(48.0, 20.0),
            egui::pos2(900.0, 4000.0),
        );

        // Line 61: "\t\tlocal Requester = ..." -> "Requester" is cols 8..17
        let (s61, e61) = diagnostic_char_span(&text, 61, 8, 17).unwrap();
        let segs = compute_squiggle_segments(&galley, galley_pos, full_clip, s61, e61, 7.5);
        assert_eq!(segs.len(), 1);
        let seg = segs[0];

        // Verify vertical placement sits strictly inside row 60 (0-based) and NEVER inside row 61 (next line)
        let row60 = &galley.rows[60];
        let row61 = &galley.rows[61];
        let origin_y = galley_pos.y;
        let row60_min_y = row60.min_y() + origin_y;
        let row60_max_y = row60.max_y() + origin_y;
        let row61_min_y = row61.min_y() + origin_y;
        let pts = squiggle_wave_points(seg);
        assert!(pts.len() >= 2);
        for p in &pts {
            assert!(
                p.y >= row60_min_y && p.y <= row60_max_y,
                "Squiggle point y={} escaped row 60 [{}, {}] (next row starts at {})",
                p.y, row60_min_y, row60_max_y, row61_min_y
            );
            assert!(
                p.x >= seg.x0 && p.x <= seg.x1,
                "Wave vertex x={} exceeded segment [{}, {}]",
                p.x, seg.x0, seg.x1
            );
        }

        // Verify horizontal alignment respects tabs (starts well past column 0 and ends before row end)
        let row60_left = row60.pos.x + galley_pos.x - galley.rect.left();
        let row60_right = row60_left + row60.size.x;
        let expected_x0 = row60.x_offset(8.into()) + row60_left;
        let expected_x1 = row60.x_offset(17.into()) + row60_left;
        assert!((seg.x0 - expected_x0).abs() < 0.01);
        assert!((seg.x1 - expected_x1).abs() < 0.01);
        assert!(seg.x0 > row60_left + 20.0, "Tab indentation must shift x0 well past left edge");
        assert!(seg.x1 < row60_right, "Token span must not extend past end of line");

        // Verify strict viewport clamping (narrow clip rect truncates squiggle within bounds)
        let narrow_clip = egui::Rect::from_min_max(
            egui::pos2(expected_x0 + 5.0, row60_min_y - 2.0),
            egui::pos2(expected_x1 - 5.0, row60_max_y + 2.0),
        );
        let clamped = compute_squiggle_segments(&galley, galley_pos, narrow_clip, s61, e61, 7.5);
        assert_eq!(clamped.len(), 1);
        assert!(clamped[0].x0 >= narrow_clip.min.x);
        assert!(clamped[0].x1 <= narrow_clip.max.x);
        for p in squiggle_wave_points(clamped[0]) {
            assert!(p.x >= narrow_clip.min.x && p.x <= narrow_clip.max.x);
        }

        // Verify off-screen lines are culled cleanly
        let offscreen_clip = egui::Rect::from_min_max(egui::pos2(48.0, 20.0), egui::pos2(400.0, 100.0));
        let culled = compute_squiggle_segments(&galley, galley_pos, offscreen_clip, s61, e61, 7.5);
        assert!(culled.is_empty(), "Off-screen diagnostic row should be culled");
    }

}
