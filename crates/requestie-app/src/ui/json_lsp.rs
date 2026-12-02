use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use anyhow::Result;
use gpui::{App, Entity, Task, Window};
use gpui_base::input::{
    CompletionProvider, Diagnostic, DiagnosticSeverity, EditorState, HoverProvider, Position,
    RopeExt as _,
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    Documentation, Hover, HoverContents, MarkupContent, MarkupKind, Range, TextEdit,
};
use ropey::Rope;

/// Shared OpenAPI schema and active environment context for JSON editor LSP features.
#[derive(Default)]
pub struct JsonLspContext {
    pub schema: Option<serde_json::Value>,
    pub env_vars: BTreeMap<String, String>,
    pub secret_keys: Vec<String>,
}

const BUILTIN_TOKENS: [(&str, &str); 7] = [
    ("$uuid", "Random UUID v4"),
    ("$timestamp", "Current Unix timestamp (seconds)"),
    ("$isoTimestamp", "Current UTC ISO-8601 timestamp"),
    ("$randomInt", "Random integer (0..1000)"),
    ("$randomEmail", "Random example email address"),
    ("$randomString", "Random alphanumeric string"),
    ("$env.USER", "OS environment variable (USER)"),
];

/// GPUI `CompletionProvider` and `HoverProvider` backed by OpenAPI JSON Schema and active env vars.
pub struct JsonSchemaLspProvider {
    pub ctx: Rc<RefCell<JsonLspContext>>,
}

impl JsonSchemaLspProvider {
    pub fn new(ctx: Rc<RefCell<JsonLspContext>>) -> Self {
        Self { ctx }
    }
}

/// Validates the body editor's JSON against an optional OpenAPI schema and publishes diagnostics.
pub fn refresh_body_diagnostics(
    editor: &Entity<EditorState>,
    schema: Option<&serde_json::Value>,
    is_json_body: bool,
    cx: &mut App,
) {
    let text = editor.read(cx).value().to_string();
    let issues = if !is_json_body || text.trim().is_empty() {
        Vec::new()
    } else {
        requestie_core::validate_json_body(&text, schema)
    };

    editor.update(cx, |state, cx| {
        if let Some(diags) = state.diagnostics_mut() {
            diags.clear();
            for issue in issues {
                let start = Position::new(issue.line, issue.col_start);
                let end = Position::new(issue.line, issue.col_end.max(issue.col_start + 1));
                let severity = if issue.is_error {
                    DiagnosticSeverity::Error
                } else {
                    DiagnosticSeverity::Warning
                };
                diags.push(Diagnostic::new(start..end, issue.message).with_severity(severity));
            }
        }
        cx.notify();
    });
}

fn safe_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn find_unclosed_template_open(prefix: &str) -> Option<usize> {
    let open_idx = prefix.rfind("{{")?;
    let after = &prefix[open_idx + 2..];
    if after.contains("}}") || after.contains('\n') {
        None
    } else {
        Some(open_idx)
    }
}

fn build_template_completions(
    text: &Rope,
    open_idx: usize,
    safe_offset: usize,
    typed: &str,
    ctx: &JsonLspContext,
) -> Vec<CompletionItem> {
    let mut after_chars = text.chars_at(safe_offset);
    let has_closing_braces = after_chars.next() == Some('}') && after_chars.next() == Some('}');
    let replace_end = if has_closing_braces {
        (safe_offset + 2).min(text.len())
    } else {
        safe_offset
    };
    let range = Range::new(
        text.offset_to_position(open_idx),
        text.offset_to_position(replace_end),
    );
    let typed_lower = typed.trim().to_ascii_lowercase();

    let mut items = Vec::new();
    for (key, val) in &ctx.env_vars {
        if !typed_lower.is_empty() && !key.to_ascii_lowercase().contains(&typed_lower) {
            continue;
        }
        let is_secret = ctx.secret_keys.iter().any(|s| s == key);
        let detail = if is_secret {
            "[secret]".to_string()
        } else if val.chars().count() > 48 {
            let truncated: String = val.chars().take(45).collect();
            format!("{truncated}...")
        } else {
            val.clone()
        };
        let snippet = format!("{{{{{key}}}}}");
        items.push(CompletionItem {
            label: snippet.clone(),
            kind: Some(CompletionItemKind::VARIABLE),
            detail: Some(detail),
            filter_text: Some(key.clone()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range,
                new_text: snippet,
            })),
            ..Default::default()
        });
    }

    for (token, desc) in BUILTIN_TOKENS {
        if !typed_lower.is_empty() && !token.to_ascii_lowercase().contains(&typed_lower) {
            continue;
        }
        let snippet = format!("{{{{{token}}}}}");
        items.push(CompletionItem {
            label: snippet.clone(),
            kind: Some(CompletionItemKind::CONSTANT),
            detail: Some(desc.to_string()),
            filter_text: Some(token.to_string()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range,
                new_text: snippet,
            })),
            ..Default::default()
        });
    }

    items
}

/// Detects if cursor is in value position for a JSON property on the current line: `"key": ...`
fn detect_enum_value_context(line_prefix: &str) -> Option<(String, bool, usize)> {
    // Find the last ':' outside quotes before cursor.
    let mut in_quotes = false;
    let mut escaped = false;
    let mut last_colon = None;
    for (idx, ch) in line_prefix.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == ':' && !in_quotes {
            last_colon = Some(idx);
        }
    }
    let colon_idx = last_colon?;
    let after_colon = &line_prefix[colon_idx + 1..];

    // Ensure there isn't already a comma or closing/opening brace outside quotes after ':'
    let mut q = false;
    let mut esc = false;
    let mut opening_quote_rel = None;
    for (rel, ch) in after_colon.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        if ch == '\\' && q {
            esc = true;
            continue;
        }
        if ch == '"' {
            if !q {
                opening_quote_rel = Some(rel);
            }
            q = !q;
        } else if !q && matches!(ch, ',' | '}' | '{' | '[' | ']') {
            return None;
        }
    }

    // Extract the quoted key immediately preceding ':'
    let before_colon = line_prefix[..colon_idx].trim_end();
    let before_close_quote = before_colon.strip_suffix('"')?;
    let open_quote = before_close_quote.rfind('"')?;
    let key_name = before_close_quote[open_quote + 1..].to_string();

    let replace_start_in_line = if q {
        // Inside opening quote: replace starting from the opening quote itself
        colon_idx + 1 + opening_quote_rel.unwrap_or(0)
    } else {
        // Outside quotes: replace any partial bare value after whitespace
        let trimmed_ws = after_colon.len() - after_colon.trim_start().len();
        colon_idx + 1 + trimmed_ws
    };

    Some((key_name, q, replace_start_in_line))
}

fn detect_key_prefix_in_line(line_prefix: &str) -> (bool, usize, String) {
    let bytes = line_prefix.as_bytes();
    let mut start = bytes.len();
    while start > 0 {
        let ch = line_prefix[..start].chars().next_back().unwrap_or('\0');
        if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            start -= ch.len_utf8();
        } else {
            break;
        }
    }
    let partial = line_prefix[start..].to_string();
    let inside_quotes = start > 0 && line_prefix[..start].ends_with('"');
    (inside_quotes, start, partial)
}

impl CompletionProvider for JsonSchemaLspProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let safe_offset = offset.min(text.len());
        let prefix = text.slice(0..safe_offset).to_string();
        let ctx = self.ctx.borrow();

        if let Some(open_idx) = find_unclosed_template_open(&prefix) {
            let typed = &prefix[open_idx + 2..];
            let items = build_template_completions(text, open_idx, safe_offset, typed, &ctx);
            return Task::ready(Ok(CompletionResponse::Array(items)));
        }

        let Some(schema) = ctx.schema.as_ref() else {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        };

        let hints = requestie_core::extract_schema_completions(schema);
        let line_start = prefix.rfind('\n').map(|i| i + 1).unwrap_or(0);
        let line_prefix = &prefix[line_start..];

        // Suggest enum values if cursor is in value position of a known enum property.
        if let Some((prop_name, inside_quotes, rel_start)) = detect_enum_value_context(line_prefix)
            && let Some(hint) = hints.iter().find(|h| h.name == prop_name && !h.enum_values.is_empty())
        {
            let abs_start = line_start + rel_start;
            let has_trailing_quote = inside_quotes && text.char_at(safe_offset) == Some('"');
            let abs_end = if has_trailing_quote {
                safe_offset + 1
            } else {
                safe_offset
            };
            let range = Range::new(
                text.offset_to_position(abs_start),
                text.offset_to_position(abs_end),
            );
            let typed = &prefix[abs_start..safe_offset].trim_start_matches('"').to_ascii_lowercase();
            let is_string_type = hint.prop_type.contains("string");

            let items = hint
                .enum_values
                .iter()
                .filter(|val| typed.is_empty() || val.to_ascii_lowercase().contains(typed))
                .map(|val| {
                    let insert = if is_string_type {
                        format!("\"{val}\"")
                    } else {
                        val.clone()
                    };
                    CompletionItem {
                        label: val.clone(),
                        kind: Some(CompletionItemKind::ENUM_MEMBER),
                        detail: Some(format!("enum ({})", hint.name)),
                        insert_text: Some(insert.clone()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range,
                            new_text: insert,
                        })),
                        ..Default::default()
                    }
                })
                .collect();

            return Task::ready(Ok(CompletionResponse::Array(items)));
        }

        // Otherwise suggest OpenAPI object property names.
        let (inside_quotes, rel_word_start, partial) = detect_key_prefix_in_line(line_prefix);
        let abs_word_start = line_start + rel_word_start;
        let range = Range::new(
            text.offset_to_position(abs_word_start),
            text.offset_to_position(safe_offset),
        );
        let partial_lower = partial.to_ascii_lowercase();

        let items = hints
            .into_iter()
            .filter(|h| partial_lower.is_empty() || h.name.to_ascii_lowercase().contains(&partial_lower))
            .map(|hint| {
                let detail = if hint.required {
                    format!("{} (required)", hint.prop_type)
                } else {
                    hint.prop_type.clone()
                };
                let insert = if inside_quotes {
                    hint.name.clone()
                } else {
                    format!("\"{}\": {}", hint.name, hint.sample_value)
                };
                let mut doc_parts = Vec::new();
                if let Some(desc) = &hint.description {
                    doc_parts.push(desc.clone());
                }
                if !hint.enum_values.is_empty() {
                    doc_parts.push(format!("Allowed values: {}", hint.enum_values.join(", ")));
                }
                let documentation = if doc_parts.is_empty() {
                    None
                } else {
                    Some(Documentation::MarkupContent(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: doc_parts.join("\n\n"),
                    }))
                };
                CompletionItem {
                    label: hint.name,
                    kind: Some(CompletionItemKind::PROPERTY),
                    detail: Some(detail),
                    documentation,
                    insert_text: Some(insert.clone()),
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                        range,
                        new_text: insert,
                    })),
                    ..Default::default()
                }
            })
            .collect();

        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        new_text
            .chars()
            .any(|c| matches!(c, '{' | '"' | ':' | '$' | '_') || c.is_alphanumeric())
    }
}

fn find_template_at_offset(line: &str, line_offset: usize, rel: usize) -> Option<(usize, usize, String)> {
    let before = safe_char_boundary(line, rel);
    let open_rel = line[..before].rfind("{{")?;
    if line[open_rel + 2..before].contains("}}") {
        return None;
    }
    let close_rel = line[open_rel + 2..].find("}}")? + open_rel + 2 + 2;
    if rel > close_rel {
        return None;
    }
    let inner = line[open_rel + 2..close_rel - 2].trim().to_string();
    Some((line_offset + open_rel, line_offset + close_rel, inner))
}

fn find_json_key_at_offset(line: &str, line_offset: usize, rel: usize) -> Option<(usize, usize, String)> {
    let before = safe_char_boundary(line, rel);
    let open_quote = line[..before].rfind('"')?;
    let rest = &line[open_quote + 1..];
    let close_rel = rest.find('"')?;
    let close_quote = open_quote + 1 + close_rel + 1;
    if rel > close_quote {
        return None;
    }
    // Verify this quoted string is followed by ':' (making it a JSON property key).
    if !line[close_quote..].trim_start().starts_with(':') {
        return None;
    }
    let key = line[open_quote + 1..close_quote - 1].to_string();
    Some((line_offset + open_quote, line_offset + close_quote, key))
}

fn builtin_token_doc(token: &str) -> Option<&'static str> {
    if token.starts_with("$env.") {
        return Some("Reads an OS environment variable at request execution time.");
    }
    BUILTIN_TOKENS
        .iter()
        .find(|(name, _)| *name == token)
        .map(|(_, desc)| *desc)
}

impl HoverProvider for JsonSchemaLspProvider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        let safe_offset = offset.min(text.len());
        let pos = text.offset_to_position(safe_offset);
        let row = pos.line as usize;
        let line_start = text.line_start_offset(row);
        let line_str = text.slice_line(row).to_string();
        let rel = safe_offset.saturating_sub(line_start);

        let ctx = self.ctx.borrow();

        if let Some((start, end, var_name)) = find_template_at_offset(&line_str, line_start, rel) {
            let value_md = if let Some(desc) = builtin_token_doc(&var_name) {
                format!("**`{{{{{var_name}}}}}`**\n\nBuilt-in dynamic placeholder: {desc}")
            } else if ctx.secret_keys.iter().any(|k| k == &var_name) {
                format!(
                    "**`{{{{{var_name}}}}}`**\n\n`••••••••` *(secret in `.secrets.json`)*"
                )
            } else if let Some(val) = ctx.env_vars.get(&var_name) {
                format!("**`{{{{{var_name}}}}}`**\n\nResolved value: `{val}`")
            } else {
                format!("**`{{{{{var_name}}}}}`**\n\n*Not defined in the active environment*")
            };
            let range = Range::new(text.offset_to_position(start), text.offset_to_position(end));
            return Task::ready(Ok(Some(Hover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value: value_md,
                }),
                range: Some(range),
            })));
        }

        if let Some(schema) = ctx.schema.as_ref()
            && let Some((start, end, key_name)) = find_json_key_at_offset(&line_str, line_start, rel)
        {
            let hints = requestie_core::extract_schema_completions(schema);
            if let Some(hint) = hints.into_iter().find(|h| h.name == key_name) {
                let req_badge = if hint.required { " *(required)*" } else { "" };
                let mut md = format!("**`{}`**: `{}`{req_badge}", hint.name, hint.prop_type);
                if let Some(desc) = hint.description {
                    md.push_str("\n\n");
                    md.push_str(&desc);
                }
                if !hint.enum_values.is_empty() {
                    let vals = hint
                        .enum_values
                        .iter()
                        .map(|v| format!("`{v}`"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    md.push_str("\n\nAllowed values: ");
                    md.push_str(&vals);
                }
                let range =
                    Range::new(text.offset_to_position(start), text.offset_to_position(end));
                return Task::ready(Ok(Some(Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: md,
                    }),
                    range: Some(range),
                })));
            }
        }

        Task::ready(Ok(None))
    }
}
