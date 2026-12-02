use gpui::{
    Context, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    scroll::ScrollableElement as _,
    tag::Tag,
    v_flex,
};
use requestie_core::HttpRequestSpec;

use super::{RequestieApp, method_tag};

#[derive(Clone)]
pub enum PaletteAction {
    OpenOperation {
        req: HttpRequestSpec,
        schema: Option<serde_json::Value>,
    },
    OpenSaved {
        req: HttpRequestSpec,
    },
    SwitchEnv {
        name: String,
    },
    RunAllSaved,
    ExportHttp,
    ToggleTheme,
    ClearHistory,
}

pub struct PaletteEntry {
    pub id: SharedString,
    pub badge: &'static str,
    pub method: Option<String>,
    pub label: String,
    pub sublabel: String,
    pub action: PaletteAction,
}

fn matches_tokens(haystack: &str, tokens: &[&str]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let lower = haystack.to_ascii_lowercase();
    tokens.iter().all(|tok| lower.contains(tok))
}

impl RequestieApp {
    pub fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_palette = !self.show_palette;
        if self.show_palette {
            self.filter_palette_input
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.filter_palette_input
                .update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    pub fn build_palette_entries(&self, query: &str) -> Vec<PaletteEntry> {
        let q_lower = query.trim().to_ascii_lowercase();
        let tokens: Vec<&str> = q_lower.split_whitespace().collect();
        let mut entries = Vec::new();

        // Quick actions
        let actions = [
            (
                "act-run-all",
                "Run All Saved Requests",
                "Execute all saved requests sequentially",
                PaletteAction::RunAllSaved,
            ),
            (
                "act-export-http",
                "Export Workspace to .http",
                "Save exported.http and copy to clipboard",
                PaletteAction::ExportHttp,
            ),
            (
                "act-toggle-theme",
                "Toggle Dark/Light Theme",
                "Switch application color theme",
                PaletteAction::ToggleTheme,
            ),
            (
                "act-clear-history",
                "Clear Execution History",
                "Remove stored .history.json entries",
                PaletteAction::ClearHistory,
            ),
        ];
        for (id, label, sublabel, action) in actions {
            let hay = format!("action {label} {sublabel}");
            if matches_tokens(&hay, &tokens) {
                entries.push(PaletteEntry {
                    id: id.into(),
                    badge: "Action",
                    method: None,
                    label: label.to_string(),
                    sublabel: sublabel.to_string(),
                    action,
                });
            }
        }

        if let Some(snap) = &self.snapshot {
            for env in &snap.environments {
                let label = format!("Switch to {}", env.name);
                let hay = format!("env environment {label}");
                if matches_tokens(&hay, &tokens) {
                    entries.push(PaletteEntry {
                        id: SharedString::from(format!("pal-env-{}", env.name)),
                        badge: "Env",
                        method: None,
                        label,
                        sublabel: format!("{} variables", env.variables.len()),
                        action: PaletteAction::SwitchEnv {
                            name: env.name.clone(),
                        },
                    });
                }
            }

            for (spec_ix, spec) in snap.loaded_specs.iter().enumerate() {
                for (op_ix, op) in spec.operations.iter().enumerate() {
                    let summary = op
                        .summary
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&op.path);
                    let label = format!("{} {} — {}", op.method, op.path, summary);
                    let hay = format!(
                        "openapi {} {} {} {} {}",
                        spec.title,
                        op.method,
                        op.path,
                        summary,
                        op.tags.join(" ")
                    );
                    if matches_tokens(&hay, &tokens) {
                        entries.push(PaletteEntry {
                            id: SharedString::from(format!("pal-op-{spec_ix}-{op_ix}")),
                            badge: "OpenAPI",
                            method: Some(op.method.clone()),
                            label,
                            sublabel: spec.title.clone(),
                            action: PaletteAction::OpenOperation {
                                req: op.default_request.clone(),
                                schema: op.request_json_schema.clone(),
                            },
                        });
                    }
                    if entries.len() >= 60 {
                        return entries;
                    }
                }
            }

            for (req_ix, req) in snap.saved_requests.iter().enumerate() {
                let folder = if req.folder.trim().is_empty() {
                    "Root"
                } else {
                    req.folder.as_str()
                };
                let label = format!("{folder} / {}", req.name);
                let hay = format!("saved {folder} {} {} {}", req.name, req.method, req.url);
                if matches_tokens(&hay, &tokens) {
                    entries.push(PaletteEntry {
                        id: SharedString::from(format!("pal-saved-{req_ix}-{}", req.id)),
                        badge: "Saved",
                        method: Some(req.method.clone()),
                        label,
                        sublabel: req.url.clone(),
                        action: PaletteAction::OpenSaved { req: req.clone() },
                    });
                }
                if entries.len() >= 60 {
                    return entries;
                }
            }
        }

        entries
    }

    pub fn execute_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_palette = false;
        match action {
            PaletteAction::OpenOperation { req, schema } => {
                self.open_request_in_tab(req, schema, None, false, window, cx);
            }
            PaletteAction::OpenSaved { req } => {
                self.open_request_in_tab(req, None, None, false, window, cx);
            }
            PaletteAction::SwitchEnv { name } => {
                self.switch_environment(name, window, cx);
            }
            PaletteAction::RunAllSaved => {
                self.run_collection_flow(None, window, cx);
            }
            PaletteAction::ExportHttp => {
                self.export_http_workspace(cx);
            }
            PaletteAction::ToggleTheme => {
                self.toggle_theme(cx);
            }
            PaletteAction::ClearHistory => {
                self.clear_workspace_history(cx);
            }
        }
    }

    pub fn execute_first_palette_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.filter_palette_input.read(cx).value().to_string();
        if let Some(first) = self.build_palette_entries(&query).into_iter().next() {
            self.execute_palette_action(first.action, window, cx);
        }
    }

    pub fn render_palette(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme().clone();
        let query = self.filter_palette_input.read(cx).value().to_string();
        let entries = self.build_palette_entries(&query);

        v_flex()
            .px_4()
            .py_3()
            .gap_2()
            .bg(theme.secondary)
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("⌘K Quick Switcher"),
                    )
                    .child(div().flex_1().child(Input::new(&self.filter_palette_input).small()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{} matches", entries.len())),
                    )
                    .child(
                        Button::new("close-palette")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Close)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_palette = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div().max_h(px(240.)).child(
                    v_flex()
                        .gap_1()
                        .when(entries.is_empty(), |el| {
                            el.child(
                                div()
                                    .p_2()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("No matching endpoints, saved requests, environments, or actions."),
                            )
                        })
                        .children(entries.into_iter().map(|entry| {
                            let action = entry.action;
                            let badge = match entry.badge {
                                "OpenAPI" => Tag::info().outline().xsmall().child("OpenAPI"),
                                "Saved" => Tag::success().outline().xsmall().child("Saved"),
                                "Env" => Tag::warning().outline().xsmall().child("Env"),
                                _ => Tag::secondary().outline().xsmall().child("Action"),
                            };
                            h_flex()
                                .id(entry.id)
                                .gap_2()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .cursor_pointer()
                                .items_center()
                                .hover(|el| el.bg(theme.list_hover))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.execute_palette_action(action.clone(), window, cx);
                                }))
                                .child(badge)
                                .when_some(entry.method, |el, m| el.child(method_tag(&m)))
                                .child(div().text_xs().font_semibold().truncate().child(entry.label))
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(entry.sublabel),
                                )
                        }))
                        .overflow_y_scrollbar(),
                ),
            )
    }
}
