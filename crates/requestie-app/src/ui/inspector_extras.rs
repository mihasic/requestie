use std::collections::BTreeMap;

use gpui::{
    AnyElement, Context, IntoElement, ParentElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Editor, Input},
    scroll::ScrollableElement as _,
    tab::TabBar,
    v_flex,
};
use requestie_core::{AuthConfig, CodegenLang, DiffKind, ExecutionResponse};

use super::RequestieApp;

const CODE_LANGS: [CodegenLang; 4] = [
    CodegenLang::Curl,
    CodegenLang::Python,
    CodegenLang::CSharp,
    CodegenLang::HttpFile,
];

pub fn format_response_body(resp: &ExecutionResponse) -> String {
    if resp.is_json {
        serde_json::from_str::<serde_json::Value>(&resp.body)
            .and_then(|v| serde_json::to_string_pretty(&v))
            .unwrap_or_else(|_| resp.body.clone())
    } else {
        resp.body.clone()
    }
}

pub fn apply_pointer_to_response(resp: &ExecutionResponse, pointer: &str) -> String {
    let ptr = pointer.trim();
    if ptr.is_empty() {
        return format_response_body(resp);
    }
    if !resp.is_json {
        return "<response is not JSON>".to_string();
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&resp.body) else {
        return "<invalid JSON response>".to_string();
    };
    match val.pointer(ptr) {
        Some(matched) => serde_json::to_string_pretty(matched).unwrap_or_else(|_| matched.to_string()),
        None => "<no match at pointer>".to_string(),
    }
}

impl RequestieApp {
    pub fn active_env_vars_and_auth(&self) -> (BTreeMap<String, String>, AuthConfig) {
        let Some(snap) = &self.snapshot else {
            return (BTreeMap::new(), AuthConfig::None);
        };
        let vars = snap
            .environments
            .iter()
            .find(|e| e.name == snap.active_environment)
            .map(|e| e.variables.clone())
            .unwrap_or_default();
        (vars, snap.default_auth.clone())
    }

    pub fn current_code_snippet(&self, cx: &gpui::App) -> String {
        let req = self.collect_request(cx);
        let (vars, default_auth) = self.active_env_vars_and_auth();
        requestie_core::generate_code(&req, &vars, &default_auth, self.code_lang)
    }

    pub fn refresh_code_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snippet = self.current_code_snippet(cx);
        let lang = match self.code_lang {
            CodegenLang::Curl => "bash",
            CodegenLang::Python => "python",
            CodegenLang::CSharp => "csharp",
            CodegenLang::HttpFile => "",
        };
        self.code_preview_editor.update(cx, |s, cx| {
            if s.language_name().as_ref() != lang {
                s.set_highlighter(lang, cx);
            }
            s.set_value(snippet, window, cx);
        });
    }

    pub fn refresh_response_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ptr = self.resp_pointer_input.read(cx).value().to_string();
        let is_json = self.last_response.as_ref().is_some_and(|r| r.is_json);
        let lang = if is_json { "json" } else { "" };
        let text = self
            .last_response
            .as_ref()
            .map(|r| apply_pointer_to_response(r, &ptr))
            .unwrap_or_default();
        self.response_editor.update(cx, |s, cx| {
            if s.language_name().as_ref() != lang {
                s.set_highlighter(lang, cx);
            }
            s.set_value(text, window, cx);
        });
    }

    pub fn render_code_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected_ix = CODE_LANGS
            .iter()
            .position(|l| *l == self.code_lang)
            .unwrap_or(0);

        v_flex()
            .size_full()
            .p_4()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        TabBar::new("code-lang-tabs")
                            .segmented()
                            .small()
                            .selected_index(selected_ix)
                            .on_click(cx.listener(|this, ix, window, cx| {
                                if let Some(lang) = CODE_LANGS.get(*ix).copied() {
                                    this.code_lang = lang;
                                    this.refresh_code_preview(window, cx);
                                    cx.notify();
                                }
                            }))
                            .child("cURL")
                            .child("Python")
                            .child("C#")
                            .child(".http"),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("copy-code-snippet")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Copy)
                            .label("Copy")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let snippet = this.current_code_snippet(cx);
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(snippet));
                            })),
                    ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.code_preview_editor)
                        .readonly(true)
                        .size_full(),
                ),
            )
            .into_any_element()
    }

    pub fn render_settings_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let follow = self.selected_request.follow_redirects.unwrap_or(true);

        v_flex()
            .size_full()
            .p_4()
            .gap_3p5()
            .child(
                h_flex()
                    .gap_3()
                    .max_w(px(560.))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(div().text_xs().font_semibold().child("Request Name"))
                            .child(Input::new(&self.req_name_input).small()),
                    )
                    .child(
                        v_flex()
                            .w(px(200.))
                            .gap_1()
                            .child(div().text_xs().font_semibold().child("Folder"))
                            .child(Input::new(&self.req_folder_input).small()),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .max_w(px(220.))
                    .child(div().text_xs().font_semibold().child("Timeout (ms)"))
                    .child(Input::new(&self.timeout_input).small()),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        Checkbox::new("req-follow-redirects")
                            .xsmall()
                            .checked(follow)
                            .label("Follow Redirects")
                            .on_click(cx.listener(|this, next, _, cx| {
                                this.selected_request.follow_redirects = Some(*next);
                                cx.notify();
                            })),
                    )
                    .when(self.selected_request.follow_redirects.is_some(), |el| {
                        el.child(
                            Button::new("reset-follow-redirects")
                                .xsmall()
                                .ghost()
                                .label("Reset Default")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.selected_request.follow_redirects = None;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("options-save-req")
                            .small()
                            .outline()
                            .label("Save Request (⌘S)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_current_request(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Saves to workspace requests/ directory."),
                    ),
            )
            .overflow_y_scrollbar()
            .into_any_element()
    }

    pub fn render_response_diff_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let baseline = self
            .pinned_diff_body
            .as_ref()
            .or(self.previous_response_body.as_ref());
        let current = self.last_response.as_ref().map(|r| {
            (
                format!("Current ({} {})", r.status, r.status_text),
                format_response_body(r),
            )
        });

        let header = h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(match (baseline, &current) {
                        (Some((base_lbl, _)), Some((curr_lbl, _))) => {
                            format!("Comparing: {base_lbl}  →  {curr_lbl}")
                        }
                        (None, Some(_)) => {
                            "Send again or right-click a History entry to pin a diff baseline."
                                .to_string()
                        }
                        _ => "Send a request to compare responses.".to_string(),
                    }),
            )
            .when_some(self.last_response.as_ref(), |el, _| {
                el.child(
                    Button::new("pin-curr-diff")
                        .xsmall()
                        .ghost()
                        .label("Pin Baseline")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(r) = &this.last_response {
                                let label = format!(
                                    "{} {} ({})",
                                    this.selected_request.method,
                                    this.selected_request.name,
                                    r.status
                                );
                                this.pinned_diff_body = Some((label, format_response_body(r)));
                                cx.notify();
                            }
                        })),
                )
            })
            .when(self.pinned_diff_body.is_some(), |el| {
                el.child(
                    Button::new("unpin-diff")
                        .xsmall()
                        .ghost()
                        .label("Unpin")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pinned_diff_body = None;
                            cx.notify();
                        })),
                )
            });

        let diff_body = match (baseline, current) {
            (Some((_, base_text)), Some((_, curr_text))) => {
                let lines = requestie_core::diff_texts(base_text, &curr_text);
                let total = lines.len();
                let max_lines = 1500usize;
                let truncated = total > max_lines;
                v_flex()
                    .gap_0()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .children(lines.into_iter().take(max_lines).map(|line| {
                        let (prefix, text_color, bg_color) = match line.kind {
                            DiffKind::Added => (
                                "+",
                                theme.success,
                                Some(theme.success.opacity(0.12)),
                            ),
                            DiffKind::Removed => (
                                "-",
                                theme.danger,
                                Some(theme.danger.opacity(0.12)),
                            ),
                            DiffKind::Same => (" ", theme.muted_foreground, None),
                        };
                        let row = h_flex()
                            .px_1p5()
                            .py_0p5()
                            .gap_2()
                            .text_color(text_color)
                            .child(div().w(px(12.)).child(prefix))
                            .child(div().flex_1().child(line.text));
                        if let Some(bg) = bg_color {
                            row.bg(bg)
                        } else {
                            row
                        }
                    }))
                    .when(truncated, |el| {
                        el.child(
                            div()
                                .p_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "Diff truncated ({total} lines total, showing first {max_lines})."
                                )),
                        )
                    })
                    .overflow_y_scrollbar()
                    .into_any_element()
            }
            _ => div()
                .p_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("No baseline to compare yet.")
                .into_any_element(),
        };

        v_flex()
            .size_full()
            .p_4()
            .gap_2()
            .child(header)
            .child(div().flex_1().min_h_0().child(diff_body))
            .into_any_element()
    }
}
