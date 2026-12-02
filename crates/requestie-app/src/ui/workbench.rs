use gpui::{
    Anchor, AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Editor, Input},
    menu::{DropdownMenu as _, PopupMenuItem},
    resizable::{resizable_panel, v_resizable},
    scroll::ScrollableElement as _,
    tab::TabBar,
    tag::Tag,
    v_flex,
};
use requestie_core::{AssertionKind, BodyType};

use super::inspector_extras::format_response_body;
use super::{
    AssertInputRow, AuthMode, ExtractInputRow, KvInputRow, RequestTab, RequestieApp, ResponseTab,
    make_input, method_tag,
};

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

const BODY_TYPES: [(BodyType, &str); 6] = [
    (BodyType::Json, "JSON"),
    (BodyType::None, "None"),
    (BodyType::FormUrlencoded, "Form"),
    (BodyType::Multipart, "Multipart"),
    (BodyType::Graphql, "GraphQL"),
    (BodyType::Raw, "Raw"),
];

const ASSERTION_KINDS: [AssertionKind; 8] = [
    AssertionKind::StatusEq,
    AssertionKind::StatusInRange,
    AssertionKind::JsonPointerEq,
    AssertionKind::JsonPointerExists,
    AssertionKind::BodyContains,
    AssertionKind::HeaderEquals,
    AssertionKind::HeaderExists,
    AssertionKind::ResponseTimeLtMs,
];

pub fn body_type_language(body_type: &BodyType) -> &'static str {
    match body_type {
        BodyType::Json => "json",
        BodyType::Graphql => "graphql",
        BodyType::None | BodyType::FormUrlencoded | BodyType::Multipart | BodyType::Raw => "",
    }
}

fn body_type_label(body_type: &BodyType) -> &'static str {
    BODY_TYPES
        .iter()
        .find(|(bt, _)| bt == body_type)
        .map(|(_, label)| *label)
        .unwrap_or("JSON")
}

fn auth_mode_label(mode: AuthMode) -> &'static str {
    match mode {
        AuthMode::Inherit => "Inherit Workspace",
        AuthMode::None => "No Auth",
        AuthMode::Bearer => "Bearer Token",
        AuthMode::ApiKey => "API Key",
        AuthMode::Basic => "Basic Auth",
        AuthMode::OAuth2ClientCredentials => "OAuth2 Client Credentials",
        AuthMode::OAuth2Pkce => "OAuth2 PKCE",
        AuthMode::AzCli => "Azure CLI",
    }
}

fn assertion_kind_label(kind: &AssertionKind) -> &'static str {
    match kind {
        AssertionKind::StatusEq => "Status Equals",
        AssertionKind::StatusInRange => "Status In Range",
        AssertionKind::JsonPointerEq => "JSON Pointer Equals",
        AssertionKind::JsonPointerExists => "JSON Pointer Exists",
        AssertionKind::BodyContains => "Body Contains",
        AssertionKind::HeaderEquals => "Header Equals",
        AssertionKind::HeaderExists => "Header Exists",
        AssertionKind::ResponseTimeLtMs => "Latency < (ms)",
    }
}

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn tab_label_with_count(base: &str, count: usize) -> SharedString {
    if count > 0 {
        format!("{base} · {count}").into()
    } else {
        base.to_string().into()
    }
}

impl RequestieApp {
    pub fn render_workbench(&self, cx: &mut Context<Self>) -> AnyElement {
        let req_pane = self.render_request_pane(cx);
        let resp_pane = self.render_response_pane(cx);

        let split = v_resizable("workbench-split")
            .child(resizable_panel().child(req_pane))
            .child(resizable_panel().child(resp_pane));

        let runner_panel = if self.show_runner_panel
            && (self.running_collection || self.collection_report.is_some())
        {
            Some(self.render_runner_panel(cx))
        } else {
            None
        };

        v_flex()
            .size_full()
            .child(div().flex_1().min_h_0().child(split))
            .children(runner_panel)
            .into_any_element()
    }

    pub(super) fn send_current_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root_dir();
        if root.is_empty() || self.sending {
            return;
        }
        let req = self.collect_request(cx);
        let target_tab_id = req.id.clone();
        let active_env = self.snapshot.as_ref().map(|s| s.active_environment.clone());
        self.sending = true;
        self.error_banner = None;
        cx.notify();

        self.spawn_core(
            window,
            cx,
            async move {
                let resp = requestie_core::execute_request(root.clone(), req, active_env).await?;
                let refreshed = if resp.extracted_vars.is_empty() {
                    None
                } else {
                    Some(requestie_core::load_workspace(Some(root)).await?)
                };
                Ok((resp, refreshed))
            },
            move |this, res, window, cx| {
                this.sending = false;
                match res {
                    Ok((resp, refreshed)) => {
                        if let Some(prev) = &this.last_response {
                            this.previous_response_body = Some((
                                format!("Previous ({} {})", prev.status, prev.status_text),
                                format_response_body(prev),
                            ));
                        }
                        if let Some(slot) = this.open_tabs.iter_mut().find(|t| t.id == target_tab_id) {
                            slot.last_response = Some(resp.clone());
                        }
                        let on_target_tab = this
                            .open_tabs
                            .get(this.active_tab_ix)
                            .is_some_and(|t| t.id == target_tab_id);
                        if on_target_tab {
                            this.last_response = Some(resp);
                            this.refresh_response_editor(window, cx);
                        }
                        if let Some(snap) = refreshed {
                            this.apply_snapshot(snap, window, cx);
                        } else {
                            this.refresh_history();
                        }
                    }
                    Err(err) => {
                        this.error_banner = Some(err.into());
                    }
                }
                cx.notify();
            },
        );
    }

    pub(super) fn save_current_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root_dir();
        if root.is_empty() {
            return;
        }
        let req = self.collect_request(cx);
        self.selected_request = req.clone();
        self.snapshot_active_tab(cx);
        self.spawn_core(
            window,
            cx,
            requestie_core::save_request(root, req),
            |this, res, window, cx| match res {
                Ok(snap) => {
                    this.error_banner = None;
                    this.apply_snapshot(snap, window, cx);
                }
                Err(err) => {
                    this.error_banner = Some(err.into());
                    cx.notify();
                }
            },
        );
    }

    fn reset_from_openapi_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ref_info) = &self.selected_request.open_api_ref else {
            return;
        };
        let found = self.snapshot.as_ref().and_then(|snap| {
            snap.loaded_specs
                .iter()
                .find(|s| s.source.id == ref_info.spec_id)
                .and_then(|s| {
                    s.operations
                        .iter()
                        .find(|o| o.operation_key == ref_info.operation_key)
                })
                .map(|o| (o.default_request.clone(), o.request_json_schema.clone()))
        });
        if let Some((req, schema)) = found {
            self.load_request(req, schema, window, cx);
        }
    }

    fn set_body_type(&mut self, next: BodyType, cx: &mut Context<Self>) {
        self.selected_request.body_type = next.clone();
        let lang = body_type_language(&next);
        self.body_editor.update(cx, |s, cx| {
            if s.language_name().as_ref() != lang {
                s.set_highlighter(lang, cx);
            }
        });
        let is_json = next == BodyType::Json;
        super::json_lsp::refresh_body_diagnostics(
            &self.body_editor,
            self.selected_schema.as_ref(),
            is_json,
            cx,
        );
        cx.notify();
    }

    fn render_request_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let view = cx.entity().downgrade();
        let current_method = self.selected_request.method.to_ascii_uppercase();

        // Auto-hide tab strip when only 1 tab is open (like Safari / Finder).
        let tab_strip = (self.open_tabs.len() > 1).then(|| {
            h_flex()
                .px_3()
                .py_1()
                .gap_1()
                .items_center()
                .bg(theme.tab_bar)
                .border_b_1()
                .border_color(theme.border)
                .children(self.open_tabs.iter().enumerate().map(|(ix, slot)| {
                    let active = ix == self.active_tab_ix;
                    let (method, title) = if active {
                        let live_name = self.req_name_input.read(cx).value().to_string();
                        let t = if live_name.trim().is_empty() {
                            self.url_input.read(cx).value().to_string()
                        } else {
                            live_name
                        };
                        (self.selected_request.method.clone(), t)
                    } else {
                        (slot.request.method.clone(), slot.title.clone())
                    };
                    h_flex()
                        .id(SharedString::from(format!("req-tab-slot-{ix}")))
                        .gap_1p5()
                        .px_2p5()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .items_center()
                        .when(active, |el| el.bg(theme.background))
                        .hover(|el| el.bg(theme.list_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.switch_to_tab(ix, window, cx);
                        }))
                        .child(method_tag(&method))
                        .child(div().max_w(px(160.)).text_xs().truncate().child(title))
                        .child(
                            Button::new(SharedString::from(format!("close-tab-{ix}")))
                                .xsmall()
                                .ghost()
                                .icon(IconName::Close)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_tab(ix, window, cx);
                                })),
                        )
                }))
                .child(
                    Button::new("add-new-tab")
                        .xsmall()
                        .ghost()
                        .icon(IconName::Plus)
                        .tooltip("New Tab (⌘N)")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_new_blank_tab(window, cx);
                        })),
                )
        });

        // Hero URL Bar — ONLY 3 controls.
        let view_method = view.clone();
        let method_dropdown = Button::new("method-select")
            .outline()
            .dropdown_caret(true)
            .label(current_method.clone())
            .dropdown_menu(move |mut menu, _, _| {
                for m in METHODS {
                    let is_active = current_method.eq_ignore_ascii_case(m);
                    let m_str = m.to_string();
                    let v = view_method.clone();
                    menu = menu.item(
                        PopupMenuItem::new(m)
                            .checked(is_active)
                            .on_click(move |_, window, cx| {
                                let _ = v.update(cx, |this, cx| {
                                    this.selected_request.method = m_str.clone();
                                    if this.req_tab == RequestTab::Code {
                                        this.refresh_code_preview(window, cx);
                                    }
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });

        let hero_url_bar = h_flex()
            .px_4()
            .py_3()
            .gap_2()
            .items_center()
            .child(method_dropdown)
            .child(div().flex_1().child(Input::new(&self.url_input)))
            .child(
                Button::new("send-req")
                    .primary()
                    .disabled(self.sending)
                    .label(if self.sending { "Sending…" } else { "Send" })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.send_current_request(window, cx);
                    })),
            );

        let params_count = self.path_param_rows.len() + self.query_param_rows.len();
        let headers_count = self.header_rows.len();
        let tests_count = self.extract_rows.len() + self.assert_rows.len();

        let selected_req_ix = match self.req_tab {
            RequestTab::Body => 0,
            RequestTab::Params => 1,
            RequestTab::Headers => 2,
            RequestTab::Auth => 3,
            RequestTab::ChainAssert => 4,
            RequestTab::Code => 5,
            RequestTab::Settings => 6,
        };

        let body_type = self.selected_request.body_type.clone();
        let raw_body = self.body_editor.read(cx).value().to_string();
        let has_json_content = body_type == BodyType::Json && !raw_body.trim().is_empty();
        let has_openapi_ref = self.selected_request.open_api_ref.is_some();

        let req_tabs_suffix = (self.req_tab == RequestTab::Body).then(|| {
            let view_bt = view.clone();
            let bt_cur = body_type.clone();
            h_flex()
                .gap_1()
                .items_center()
                .when(has_json_content, |row| {
                    row.child(
                        Button::new("format-json")
                            .xsmall()
                            .ghost()
                            .label("Format")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let raw = this.body_editor.read(cx).value().to_string();
                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw)
                                    && let Ok(pretty) = serde_json::to_string_pretty(&v)
                                {
                                    this.body_editor
                                        .update(cx, |s, cx| s.set_value(pretty, window, cx));
                                    let is_json = this.selected_request.body_type == BodyType::Json;
                                    super::json_lsp::refresh_body_diagnostics(
                                        &this.body_editor,
                                        this.selected_schema.as_ref(),
                                        is_json,
                                        cx,
                                    );
                                }
                            })),
                    )
                })
                .when(has_openapi_ref, |row| {
                    row.child(
                        Button::new("reset-sample")
                            .xsmall()
                            .ghost()
                            .label("Reset")
                            .tooltip("Reset body from OpenAPI sample")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_from_openapi_sample(window, cx);
                            })),
                    )
                })
                .child(
                    Button::new("body-type-dd")
                        .xsmall()
                        .ghost()
                        .dropdown_caret(true)
                        .label(body_type_label(&body_type))
                        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                            for (bt, lbl) in &BODY_TYPES {
                                let is_active = bt_cur == *bt;
                                let bt_clone = bt.clone();
                                let v = view_bt.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(*lbl)
                                        .checked(is_active)
                                        .on_click(move |_, _, cx| {
                                            let _ = v.update(cx, |this, cx| {
                                                this.set_body_type(bt_clone.clone(), cx);
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                )
        });

        let mut req_tab_bar = TabBar::new("req-tabs")
            .underline()
            .small()
            .px_4()
            .selected_index(selected_req_ix)
            .on_click(cx.listener(|this, ix, window, cx| {
                this.req_tab = match *ix {
                    0 => RequestTab::Body,
                    1 => RequestTab::Params,
                    2 => RequestTab::Headers,
                    3 => RequestTab::Auth,
                    4 => RequestTab::ChainAssert,
                    5 => {
                        this.refresh_code_preview(window, cx);
                        RequestTab::Code
                    }
                    _ => RequestTab::Settings,
                };
                cx.notify();
            }))
            .child("Body")
            .child(tab_label_with_count("Params", params_count))
            .child(tab_label_with_count("Headers", headers_count))
            .child("Auth")
            .child(tab_label_with_count("Tests", tests_count))
            .child("Code")
            .child("Options");

        if let Some(suffix) = req_tabs_suffix {
            req_tab_bar = req_tab_bar.suffix(suffix);
        }

        let tab_body = div().flex_1().min_h_0().map(|el| match self.req_tab {
            RequestTab::Body => el.child(self.render_body_tab(cx)),
            RequestTab::Params => el.child(self.render_params_tab(cx)),
            RequestTab::Headers => el.child(self.render_headers_tab(cx)),
            RequestTab::Auth => el.child(self.render_auth_tab(cx)),
            RequestTab::ChainAssert => el.child(self.render_chain_assert_tab(cx)),
            RequestTab::Code => el.child(self.render_code_tab(cx)),
            RequestTab::Settings => el.child(self.render_settings_tab(cx)),
        });

        v_flex()
            .size_full()
            .children(tab_strip)
            .child(hero_url_bar)
            .child(req_tab_bar)
            .child(tab_body)
            .into_any_element()
    }

    fn kv_list_mut(&mut self, kind_tag: &str) -> &mut Vec<KvInputRow> {
        match kind_tag {
            "path" => &mut self.path_param_rows,
            "query" => &mut self.query_param_rows,
            "form" => &mut self.form_field_rows,
            "multipart" => &mut self.multipart_field_rows,
            _ => &mut self.header_rows,
        }
    }

    fn render_body_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        match self.selected_request.body_type {
            BodyType::None => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("No body for this request"),
                )
                .child(
                    Button::new("use-json-body")
                        .xsmall()
                        .ghost()
                        .label("Use JSON Body")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_body_type(BodyType::Json, cx);
                        })),
                )
                .into_any_element(),
            BodyType::FormUrlencoded => v_flex()
                .size_full()
                .p_4()
                .gap_3()
                .child(
                    div().max_h(px(220.)).child(
                        self.render_kv_section(
                            "Form Fields (x-www-form-urlencoded)",
                            "form",
                            &self.form_field_rows,
                            cx,
                        )
                        .overflow_y_scrollbar(),
                    ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Raw body fallback (used when Form Fields is empty):"),
                )
                .child(div().flex_1().min_h_0().child(Editor::new(&self.body_editor).size_full()))
                .into_any_element(),
            BodyType::Multipart => v_flex()
                .size_full()
                .p_4()
                .child(
                    self.render_kv_section(
                        "Multipart Form Fields",
                        "multipart",
                        &self.multipart_field_rows,
                        cx,
                    )
                    .overflow_y_scrollbar(),
                )
                .into_any_element(),
            BodyType::Graphql => v_flex()
                .size_full()
                .p_4()
                .gap_2()
                .child(div().text_xs().font_semibold().child("GraphQL Query"))
                .child(div().flex_1().min_h_0().child(Editor::new(&self.body_editor).size_full()))
                .child(div().text_xs().font_semibold().child("Variables (JSON)"))
                .child(
                    div()
                        .h(px(140.))
                        .child(Editor::new(&self.graphql_vars_editor).size_full()),
                )
                .into_any_element(),
            BodyType::Json | BodyType::Raw => div()
                .size_full()
                .p_3()
                .child(Editor::new(&self.body_editor).size_full())
                .into_any_element(),
        }
    }

    fn render_kv_section(
        &self,
        title: &str,
        kind_tag: &'static str,
        rows: &[KvInputRow],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.theme();
        v_flex()
            .gap_1p5()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().text_xs().font_semibold().child(title.to_string()))
                    .child(
                        Button::new(SharedString::from(format!("add-kv-{kind_tag}")))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Plus)
                            .label("Add")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let row = KvInputRow {
                                    key: make_input(window, cx, "key", ""),
                                    value: make_input(window, cx, "value", ""),
                                    enabled: true,
                                };
                                this.kv_list_mut(kind_tag).push(row);
                                cx.notify();
                            })),
                    ),
            )
            .children(rows.iter().enumerate().map(|(ix, row)| {
                let checked = row.enabled;
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(
                        Checkbox::new(SharedString::from(format!("kv-en-{kind_tag}-{ix}")))
                            .xsmall()
                            .checked(checked)
                            .on_click(cx.listener(move |this, next, _, cx| {
                                if let Some(r) = this.kv_list_mut(kind_tag).get_mut(ix) {
                                    r.enabled = *next;
                                }
                                cx.notify();
                            })),
                    )
                    .child(div().w(px(200.)).child(Input::new(&row.key).small()))
                    .child(div().flex_1().child(Input::new(&row.value).small()))
                    .when(kind_tag == "multipart", |el| {
                        el.child(
                            Button::new(SharedString::from(format!("kv-file-{kind_tag}-{ix}")))
                                .xsmall()
                                .outline()
                                .label("File…")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.browse_path(
                                        window,
                                        cx,
                                        true,
                                        false,
                                        "Select File for Multipart Field",
                                        move |this, path, window, cx| {
                                            if let Some(row) =
                                                this.multipart_field_rows.get_mut(ix)
                                            {
                                                let val = format!("@file:{path}");
                                                row.value.update(cx, |s, cx| {
                                                    s.set_value(val, window, cx);
                                                });
                                            }
                                            cx.notify();
                                        },
                                    );
                                })),
                        )
                    })
                    .child(
                        Button::new(SharedString::from(format!("kv-rm-{kind_tag}-{ix}")))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Close)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let list = this.kv_list_mut(kind_tag);
                                if ix < list.len() {
                                    list.remove(ix);
                                }
                                cx.notify();
                            })),
                    )
            }))
            .when(rows.is_empty(), |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("None configured."),
                )
            })
    }

    fn render_params_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .p_4()
            .gap_4()
            .child(self.render_kv_section("Path Params", "path", &self.path_param_rows, cx))
            .child(self.render_kv_section("Query Params", "query", &self.query_param_rows, cx))
            .overflow_y_scrollbar()
            .into_any_element()
    }

    fn render_headers_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .p_4()
            .child(self.render_kv_section("Request Headers", "headers", &self.header_rows, cx))
            .overflow_y_scrollbar()
            .into_any_element()
    }

    fn render_auth_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mode = self.auth_fields.mode;
        let editing_ws = self.editing_default_auth;
        let view = cx.entity().downgrade();

        let scope_tabs = TabBar::new("auth-scope")
            .segmented()
            .small()
            .selected_index(if editing_ws { 1 } else { 0 })
            .on_click(cx.listener(|this, ix, window, cx| {
                if *ix == 0 {
                    this.editing_default_auth = false;
                    let cfg = this.selected_request.auth.clone();
                    this.set_auth_fields(&cfg, window, cx);
                } else {
                    this.editing_default_auth = true;
                    if let Some(cfg) = this.snapshot.as_ref().map(|s| s.default_auth.clone()) {
                        this.set_auth_fields(&cfg, window, cx);
                    }
                }
                cx.notify();
            }))
            .child("Request Auth")
            .child("Workspace Default");

        let mode_dropdown = Button::new("auth-mode-dd")
            .small()
            .outline()
            .dropdown_caret(true)
            .label(auth_mode_label(mode))
            .dropdown_menu(move |mut menu, _, _| {
                for m in AuthMode::ALL {
                    let is_active = mode == m;
                    let v = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(auth_mode_label(m))
                            .checked(is_active)
                            .on_click(move |_, _, cx| {
                                let _ = v.update(cx, |this, cx| {
                                    this.auth_fields.mode = m;
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });

        let header_row = h_flex()
            .gap_3()
            .items_center()
            .child(scope_tabs)
            .child(mode_dropdown)
            .child(div().flex_1())
            .when(editing_ws, |el| {
                el.child(
                    Button::new("save-ws-auth")
                        .small()
                        .primary()
                        .label("Save Default Auth")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let Some(snap) = &this.snapshot else { return };
                            let auth = this.collect_auth_config(cx);
                            this.spawn_core(
                                window,
                                cx,
                                requestie_core::save_workspace_settings(
                                    snap.root_dir.clone(),
                                    snap.active_environment.clone(),
                                    snap.accept_invalid_certs,
                                    auth,
                                ),
                                |this, res, window, cx| match res {
                                    Ok(snap) => this.apply_snapshot(snap, window, cx),
                                    Err(err) => {
                                        this.error_banner = Some(err.into());
                                        cx.notify();
                                    }
                                },
                            );
                        })),
                )
            });

        let fields = match mode {
            AuthMode::Inherit | AuthMode::None => v_flex().child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(if mode == AuthMode::Inherit {
                        "Inherits workspace default auth."
                    } else {
                        "No authentication header will be sent."
                    }),
            ),
            AuthMode::Bearer => v_flex().gap_2().max_w(px(520.)).child(Input::new(&self.auth_fields.token).small()),
            AuthMode::Basic => v_flex()
                .gap_2()
                .max_w(px(520.))
                .child(Input::new(&self.auth_fields.username).small())
                .child(Input::new(&self.auth_fields.password).small()),
            AuthMode::ApiKey => v_flex()
                .gap_2()
                .max_w(px(520.))
                .child(Input::new(&self.auth_fields.api_key_name).small())
                .child(Input::new(&self.auth_fields.api_key_value).small())
                .child(
                    Checkbox::new("api-key-query")
                        .xsmall()
                        .checked(self.auth_fields.api_key_in_query)
                        .label("Send in query parameter instead of header")
                        .on_click(cx.listener(|this, next, _, cx| {
                            this.auth_fields.api_key_in_query = *next;
                            cx.notify();
                        })),
                ),
            AuthMode::OAuth2ClientCredentials => v_flex()
                .gap_2()
                .max_w(px(520.))
                .child(Input::new(&self.auth_fields.oauth_token_url).small())
                .child(Input::new(&self.auth_fields.oauth_client_id).small())
                .child(Input::new(&self.auth_fields.oauth_client_secret).small())
                .child(Input::new(&self.auth_fields.oauth_scope).small()),
            AuthMode::OAuth2Pkce => v_flex()
                .gap_2()
                .max_w(px(520.))
                .child(Input::new(&self.auth_fields.oauth_auth_url).small())
                .child(Input::new(&self.auth_fields.oauth_token_url).small())
                .child(Input::new(&self.auth_fields.oauth_client_id).small())
                .child(Input::new(&self.auth_fields.oauth_scope).small())
                .child(Input::new(&self.auth_fields.oauth_redirect_port).small()),
            AuthMode::AzCli => v_flex()
                .gap_2()
                .max_w(px(520.))
                .child(Input::new(&self.auth_fields.az_scope).small()),
        };

        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .child(header_row)
            .child(fields)
            .overflow_y_scrollbar()
            .into_any_element()
    }

    fn render_chain_assert_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        v_flex()
            .size_full()
            .p_4()
            .gap_4()
            .child(
                v_flex()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_xs().font_semibold().child("Variable Extraction"))
                            .child(
                                Button::new("add-ext")
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .label("Add")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.extract_rows.push(ExtractInputRow {
                                            variable: make_input(window, cx, "varName", ""),
                                            json_pointer: make_input(window, cx, "/id", ""),
                                            enabled: true,
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .children(self.extract_rows.iter().enumerate().map(|(ix, row)| {
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                Checkbox::new(("ext-en", ix))
                                    .xsmall()
                                    .checked(row.enabled)
                                    .on_click(cx.listener(move |this, next, _, cx| {
                                        if let Some(r) = this.extract_rows.get_mut(ix) {
                                            r.enabled = *next;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(div().w(px(180.)).child(Input::new(&row.variable).small()))
                            .child(div().text_xs().child("←"))
                            .child(div().flex_1().child(Input::new(&row.json_pointer).small()))
                            .child(
                                Button::new(("ext-rm", ix))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Close)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if ix < this.extract_rows.len() {
                                            this.extract_rows.remove(ix);
                                        }
                                        cx.notify();
                                    })),
                            )
                    })),
            )
            .child(
                v_flex()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_xs().font_semibold().child("Assertions"))
                            .child(
                                Button::new("add-assert")
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .label("Add")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.assert_rows.push(AssertInputRow {
                                            kind: AssertionKind::StatusEq,
                                            target: make_input(window, cx, "target", ""),
                                            expected: make_input(window, cx, "200", "200"),
                                            enabled: true,
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .children(self.assert_rows.iter().enumerate().map(|(ix, row)| {
                        let cur_kind = row.kind.clone();
                        let v_kind = view.clone();
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                Checkbox::new(("as-en", ix))
                                    .xsmall()
                                    .checked(row.enabled)
                                    .on_click(cx.listener(move |this, next, _, cx| {
                                        if let Some(r) = this.assert_rows.get_mut(ix) {
                                            r.enabled = *next;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(("as-kind", ix))
                                    .xsmall()
                                    .outline()
                                    .dropdown_caret(true)
                                    .label(assertion_kind_label(&row.kind))
                                    .dropdown_menu(move |mut menu, _, _| {
                                        for kind in &ASSERTION_KINDS {
                                            let is_active = cur_kind == *kind;
                                            let k_clone = kind.clone();
                                            let v = v_kind.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(assertion_kind_label(kind))
                                                    .checked(is_active)
                                                    .on_click(move |_, _, cx| {
                                                        let _ = v.update(cx, |this, cx| {
                                                            if let Some(r) =
                                                                this.assert_rows.get_mut(ix)
                                                            {
                                                                r.kind = k_clone.clone();
                                                            }
                                                            cx.notify();
                                                        });
                                                    }),
                                            );
                                        }
                                        menu
                                    }),
                            )
                            .child(div().w(px(180.)).child(Input::new(&row.target).small()))
                            .child(div().flex_1().child(Input::new(&row.expected).small()))
                            .child(
                                Button::new(("as-rm", ix))
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Close)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if ix < this.assert_rows.len() {
                                            this.assert_rows.remove(ix);
                                        }
                                        cx.notify();
                                    })),
                            )
                    })),
            )
            .overflow_y_scrollbar()
            .into_any_element()
    }

    fn render_response_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(resp) = self.last_response.as_ref() else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("Press Send or ⌘↩ to execute request"),
                )
                .into_any_element();
        };

        let status_tag = if resp.ok { Tag::success() } else { Tag::danger() }
            .outline()
            .xsmall()
            .child(format!("{} {}", resp.status, resp.status_text));
        let meta_text = format!("{} ms · {}", resp.elapsed_ms, format_bytes(resp.size_bytes));
        let hdr_count = resp.headers.len();
        let tests_count = resp.assertions.len() + resp.extracted_vars.len();

        let selected_resp_ix = match self.resp_tab {
            ResponseTab::Body => 0,
            ResponseTab::Headers => 1,
            ResponseTab::Assertions => 2,
            ResponseTab::Diff => 3,
        };

        let resp_tab_bar = TabBar::new("resp-tabs")
            .underline()
            .small()
            .px_4()
            .selected_index(selected_resp_ix)
            .on_click(cx.listener(|this, ix, _, cx| {
                this.resp_tab = match *ix {
                    0 => ResponseTab::Body,
                    1 => ResponseTab::Headers,
                    2 => ResponseTab::Assertions,
                    _ => ResponseTab::Diff,
                };
                cx.notify();
            }))
            .prefix(
                h_flex()
                    .gap_2()
                    .pr_3()
                    .items_center()
                    .child(status_tag)
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(meta_text),
                    ),
            )
            .child("Body")
            .child(tab_label_with_count("Headers", hdr_count))
            .child(tab_label_with_count("Tests", tests_count))
            .child("Diff")
            .suffix(
                h_flex()
                    .gap_1()
                    .items_center()
                    .when(self.resp_tab == ResponseTab::Body, |row| {
                        let filter_btn = Button::new("toggle-resp-filter")
                            .xsmall()
                            .icon(IconName::Search)
                            .tooltip("Filter with JSON Pointer");
                        let filter_btn = if self.show_resp_filter {
                            filter_btn.primary()
                        } else {
                            filter_btn.ghost()
                        };
                        row.child(filter_btn.on_click(cx.listener(|this, _, window, cx| {
                            this.show_resp_filter = !this.show_resp_filter;
                            if this.show_resp_filter {
                                this.resp_pointer_input
                                    .update(cx, |s, cx| s.focus(window, cx));
                            } else {
                                this.resp_pointer_input
                                    .update(cx, |s, cx| s.set_value("", window, cx));
                                this.refresh_response_editor(window, cx);
                            }
                            cx.notify();
                        })))
                    })
                    .child(
                        Button::new("copy-resp-body")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Copy)
                            .tooltip("Copy Response Body")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let text = this.response_editor.read(cx).value().to_string();
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                            })),
                    ),
            );

        let filter_bar = (self.resp_tab == ResponseTab::Body && self.show_resp_filter).then(|| {
            h_flex()
                .px_4()
                .py_1p5()
                .gap_2()
                .border_b_1()
                .border_color(theme.border)
                .items_center()
                .child(div().flex_1().child(Input::new(&self.resp_pointer_input).small()))
                .child(
                    Button::new("close-resp-filter")
                        .xsmall()
                        .ghost()
                        .icon(IconName::Close)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show_resp_filter = false;
                            this.resp_pointer_input
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.refresh_response_editor(window, cx);
                            cx.notify();
                        })),
                )
        });

        let content = div().flex_1().min_h_0().map(|el| match self.resp_tab {
            ResponseTab::Body => el.p_3().child(
                Editor::new(&self.response_editor)
                    .readonly(true)
                    .size_full(),
            ),
            ResponseTab::Headers => {
                let list = v_flex().p_4().gap_1p5().map(|list| {
                    if resp.headers.is_empty() {
                        list.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("No response headers."),
                        )
                    } else {
                        list.children(resp.headers.iter().map(|h| {
                            h_flex()
                                .gap_3()
                                .text_xs()
                                .child(div().w(px(220.)).font_semibold().child(h.key.clone()))
                                .child(div().flex_1().child(h.value.clone()))
                        }))
                    }
                });
                el.child(list.overflow_y_scrollbar())
            }
            ResponseTab::Assertions => {
                let list = v_flex()
                    .p_4()
                    .gap_2p5()
                    .when(!resp.assertions.is_empty(), |l| {
                        l.child(div().text_xs().font_semibold().child("Assertions"))
                            .children(resp.assertions.iter().map(|a| {
                                let badge = if a.passed {
                                    Tag::success().outline().xsmall().child("PASS")
                                } else {
                                    Tag::danger().outline().xsmall().child("FAIL")
                                };
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(badge)
                                    .child(div().text_xs().child(a.message.clone()))
                            }))
                    })
                    .when(!resp.extracted_vars.is_empty(), |l| {
                        l.child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .child("Extracted Variables (saved to active env)"),
                        )
                        .children(resp.extracted_vars.iter().map(|(k, v)| {
                            h_flex()
                                .gap_2()
                                .text_xs()
                                .child(div().font_semibold().child(k.clone()))
                                .child(div().text_color(theme.muted_foreground).child("="))
                                .child(div().child(v.clone()))
                        }))
                    })
                    .when(
                        resp.assertions.is_empty() && resp.extracted_vars.is_empty(),
                        |l| {
                            l.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("No assertions or extracted variables."),
                            )
                        },
                    );
                el.child(list.overflow_y_scrollbar())
            }
            ResponseTab::Diff => el.child(self.render_response_diff_tab(cx)),
        });

        v_flex()
            .size_full()
            .child(resp_tab_bar)
            .children(filter_bar)
            .child(content)
            .into_any_element()
    }
}
