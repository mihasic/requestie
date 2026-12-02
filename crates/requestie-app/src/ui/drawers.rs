use std::collections::BTreeMap;

use gpui::{
    AppContext, Context, ParentElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Editor, Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    tab::{Tab, TabBar},
    v_flex,
};
use requestie_core::EnvironmentData;

use super::{EnvVarRow, ImportMode, RequestieApp, make_input};

impl RequestieApp {
    pub fn render_env_drawer(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme().clone();
        let view = cx.entity().downgrade();
        let envs: Vec<String> = self
            .snapshot
            .as_ref()
            .map(|s| s.environments.iter().map(|e| e.name.clone()).collect())
            .unwrap_or_default();
        let editing_name = self.editing_env_name.clone();

        v_flex()
            .px_4()
            .py_3()
            .gap_2p5()
            .bg(theme.secondary)
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().text_xs().font_semibold().child("Environments & Secrets"))
                    .child(
                        Button::new("env-edit-dd")
                            .xsmall()
                            .outline()
                            .dropdown_caret(true)
                            .label(editing_name.clone())
                            .dropdown_menu(move |mut menu, _, _| {
                                for name in &envs {
                                    let is_active = name == &editing_name;
                                    let target = name.clone();
                                    let v = view.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(name.clone())
                                            .checked(is_active)
                                            .on_click(move |_, window, cx| {
                                                let _ = v.update(cx, |this, cx| {
                                                    this.editing_env_name = target.clone();
                                                    this.sync_env_rows(window, cx);
                                                    cx.notify();
                                                });
                                            }),
                                    );
                                }
                                menu
                            }),
                    )
                    .child(div().w(px(120.)).child(Input::new(&self.new_env_name_input).small()))
                    .child(
                        Button::new("create-env")
                            .xsmall()
                            .outline()
                            .icon(IconName::Plus)
                            .label("New Env")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let name = this.new_env_name_input.read(cx).value().trim().to_string();
                                let root = this.root_dir();
                                if name.is_empty() || root.is_empty() {
                                    return;
                                }
                                this.editing_env_name = name.clone();
                                let env = EnvironmentData {
                                    name,
                                    variables: BTreeMap::new(),
                                    secret_keys: Vec::new(),
                                };
                                this.spawn_core(
                                    window,
                                    cx,
                                    requestie_core::save_environment(root, env),
                                    |this, res, window, cx| match res {
                                        Ok(snap) => {
                                            this.new_env_name_input
                                                .update(cx, |s, cx| s.set_value("", window, cx));
                                            this.apply_snapshot(snap, window, cx);
                                            this.sync_env_rows(window, cx);
                                        }
                                        Err(err) => {
                                            this.error_banner = Some(err.into());
                                            cx.notify();
                                        }
                                    },
                                );
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("add-env-var")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Plus)
                            .label("Variable")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let value = cx.new(|cx| {
                                    InputState::new(window, cx).placeholder("value")
                                });
                                this.env_var_rows.push(EnvVarRow {
                                    key: make_input(window, cx, "KEY", ""),
                                    value,
                                    is_secret: false,
                                    revealed: false,
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("save-env")
                            .xsmall()
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_active_env(window, cx);
                            })),
                    )
                    .child(
                        Button::new("close-env-drawer")
                            .xsmall()
                            .ghost()
                            .label("Done")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_env_drawer = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div().max_h(px(200.)).child(
                    v_flex()
                        .gap_1p5()
                        .children(self.env_var_rows.iter().enumerate().map(|(ix, row)| {
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .child(div().w(px(200.)).child(Input::new(&row.key).small()))
                                .child(div().flex_1().child(Input::new(&row.value).small()))
                                .child(
                                    Checkbox::new(("env-sec", ix))
                                        .xsmall()
                                        .checked(row.is_secret)
                                        .label("Secret")
                                        .on_click(cx.listener(move |this, next, window, cx| {
                                            if let Some(r) = this.env_var_rows.get_mut(ix) {
                                                r.is_secret = *next;
                                                let mask = r.is_secret && !r.revealed;
                                                r.value.update(cx, |s, cx| {
                                                    s.set_masked(mask, window, cx)
                                                });
                                            }
                                            cx.notify();
                                        })),
                                )
                                .when(row.is_secret, |el| {
                                    el.child(
                                        Button::new(("env-rev", ix))
                                            .xsmall()
                                            .ghost()
                                            .icon(if row.revealed {
                                                IconName::EyeOff
                                            } else {
                                                IconName::Eye
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if let Some(r) = this.env_var_rows.get_mut(ix) {
                                                    r.revealed = !r.revealed;
                                                    let mask = r.is_secret && !r.revealed;
                                                    r.value.update(cx, |s, cx| {
                                                        s.set_masked(mask, window, cx)
                                                    });
                                                }
                                                cx.notify();
                                            })),
                                    )
                                })
                                .child(
                                    Button::new(("env-rm", ix))
                                        .xsmall()
                                        .ghost()
                                        .icon(IconName::Close)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if ix < this.env_var_rows.len() {
                                                this.env_var_rows.remove(ix);
                                            }
                                            cx.notify();
                                        })),
                                )
                        }))
                        .overflow_y_scrollbar(),
                ),
            )
    }

    pub fn render_import_drawer(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme().clone();
        let mode = self.import_mode;
        let selected_ix = match mode {
            ImportMode::OpenApi => 0,
            ImportMode::Bruno => 1,
            ImportMode::Postman => 2,
            ImportMode::Curl => 3,
        };

        v_flex()
            .px_4()
            .py_3()
            .gap_2p5()
            .bg(theme.secondary)
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        TabBar::new("import-mode-tabs")
                            .segmented()
                            .small()
                            .selected_index(selected_ix)
                            .on_click(cx.listener(|this, ix, _, cx| {
                                this.import_mode = match *ix {
                                    0 => ImportMode::OpenApi,
                                    1 => ImportMode::Bruno,
                                    2 => ImportMode::Postman,
                                    _ => ImportMode::Curl,
                                };
                                cx.notify();
                            }))
                            .child(Tab::new().label("OpenAPI"))
                            .child(Tab::new().label("Bruno"))
                            .child(Tab::new().label("Postman"))
                            .child(Tab::new().label("cURL")),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("close-import-drawer")
                            .xsmall()
                            .ghost()
                            .label("Done")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_import_drawer = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(match mode {
                ImportMode::OpenApi => h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(200.)).child(Input::new(&self.spec_name_input).small()))
                    .child(div().flex_1().child(Input::new(&self.spec_location_input).small()))
                    .child(
                        Button::new("browse-spec-btn")
                            .small()
                            .outline()
                            .label("Browse…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse_path(
                                    window,
                                    cx,
                                    true,
                                    false,
                                    "Select OpenAPI Spec (.yaml / .json)",
                                    |this, path, window, cx| {
                                        this.spec_location_input
                                            .update(cx, |s, cx| s.set_value(&path, window, cx));
                                        if this.spec_name_input.read(cx).value().trim().is_empty()
                                            && let Some(stem) = std::path::Path::new(&path)
                                                .file_stem()
                                                .and_then(|s| s.to_str())
                                        {
                                            this.spec_name_input
                                                .update(cx, |s, cx| s.set_value(stem, window, cx));
                                        }
                                        cx.notify();
                                    },
                                );
                            })),
                    )
                    .child(
                        Button::new("load-spec-btn")
                            .small()
                            .primary()
                            .label("Add Spec")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let root = this.root_dir();
                                let name = this.spec_name_input.read(cx).value().trim().to_string();
                                let loc = this.spec_location_input.read(cx).value().trim().to_string();
                                if root.is_empty() || name.is_empty() || loc.is_empty() {
                                    return;
                                }
                                this.spawn_core(
                                    window,
                                    cx,
                                    requestie_core::add_openapi_spec(root, name, loc),
                                    |this, res, window, cx| match res {
                                        Ok(snap) => {
                                            this.show_import_drawer = false;
                                            this.apply_snapshot(snap, window, cx);
                                        }
                                        Err(err) => {
                                            this.error_banner = Some(err.into());
                                            cx.notify();
                                        }
                                    },
                                );
                            })),
                    ),
                ImportMode::Bruno => h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.bruno_dir_input).small()))
                    .child(
                        Button::new("browse-bruno-btn")
                            .small()
                            .outline()
                            .label("Browse…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse_path(
                                    window,
                                    cx,
                                    false,
                                    true,
                                    "Select Bruno Collection Folder",
                                    |this, dir, window, cx| {
                                        this.bruno_dir_input
                                            .update(cx, |s, cx| s.set_value(&dir, window, cx));
                                        cx.notify();
                                    },
                                );
                            })),
                    )
                    .child(
                        Button::new("imp-bruno-btn")
                            .small()
                            .primary()
                            .label("Import")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let root = this.root_dir();
                                let dir = this.bruno_dir_input.read(cx).value().trim().to_string();
                                if root.is_empty() || dir.is_empty() {
                                    return;
                                }
                                this.spawn_core(
                                    window,
                                    cx,
                                    requestie_core::import_bruno_collection(root, dir),
                                    |this, res, window, cx| match res {
                                        Ok(snap) => {
                                            this.show_import_drawer = false;
                                            this.sidebar_tab = super::SidebarTab::Saved;
                                            this.apply_snapshot(snap, window, cx);
                                        }
                                        Err(err) => {
                                            this.error_banner = Some(err.into());
                                            cx.notify();
                                        }
                                    },
                                );
                            })),
                    ),
                ImportMode::Postman => h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.postman_col_input).small()))
                    .child(
                        Button::new("browse-pm-col-btn")
                            .small()
                            .outline()
                            .label("Browse…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse_path(
                                    window,
                                    cx,
                                    true,
                                    false,
                                    "Select Postman Collection (.json)",
                                    |this, path, window, cx| {
                                        this.postman_col_input
                                            .update(cx, |s, cx| s.set_value(&path, window, cx));
                                        cx.notify();
                                    },
                                );
                            })),
                    )
                    .child(div().flex_1().child(Input::new(&self.postman_env_input).small()))
                    .child(
                        Button::new("browse-pm-env-btn")
                            .small()
                            .outline()
                            .label("Env…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse_path(
                                    window,
                                    cx,
                                    true,
                                    false,
                                    "Select Postman Environment (.json)",
                                    |this, path, window, cx| {
                                        this.postman_env_input
                                            .update(cx, |s, cx| s.set_value(&path, window, cx));
                                        cx.notify();
                                    },
                                );
                            })),
                    )
                    .child(
                        Button::new("imp-pm-btn")
                            .small()
                            .primary()
                            .label("Import")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let root = this.root_dir();
                                let col = this.postman_col_input.read(cx).value().trim().to_string();
                                let env_raw = this.postman_env_input.read(cx).value().trim().to_string();
                                let env_file = if env_raw.is_empty() { None } else { Some(env_raw) };
                                if root.is_empty() || col.is_empty() {
                                    return;
                                }
                                this.spawn_core(
                                    window,
                                    cx,
                                    requestie_core::import_postman_collection(root, col, env_file),
                                    |this, res, window, cx| match res {
                                        Ok(snap) => {
                                            this.show_import_drawer = false;
                                            this.sidebar_tab = super::SidebarTab::Saved;
                                            this.apply_snapshot(snap, window, cx);
                                        }
                                        Err(err) => {
                                            this.error_banner = Some(err.into());
                                            cx.notify();
                                        }
                                    },
                                );
                            })),
                    ),
                ImportMode::Curl => v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().w(px(240.)).child(Input::new(&self.curl_name_input).small()))
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Paste a curl command below"),
                            )
                            .child(
                                Button::new("imp-curl-btn")
                                    .small()
                                    .primary()
                                    .label("Import cURL")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let root = this.root_dir();
                                        let curl_cmd = this.curl_input.read(cx).value().to_string();
                                        let custom_name = this.curl_name_input.read(cx).value().trim().to_string();
                                        let name_opt = if custom_name.is_empty() {
                                            None
                                        } else {
                                            Some(custom_name)
                                        };
                                        if root.is_empty() || curl_cmd.trim().is_empty() {
                                            return;
                                        }
                                        this.spawn_core(
                                            window,
                                            cx,
                                            requestie_core::import_curl_request(root, curl_cmd, name_opt),
                                            |this, res, window, cx| match res {
                                                Ok((snap, req)) => {
                                                    this.show_import_drawer = false;
                                                    this.curl_input
                                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                                    this.curl_name_input
                                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                                    this.sidebar_tab = super::SidebarTab::Saved;
                                                    this.apply_snapshot(snap, window, cx);
                                                    this.open_request_in_tab(req, None, None, true, window, cx);
                                                }
                                                Err(err) => {
                                                    this.error_banner = Some(err.into());
                                                    cx.notify();
                                                }
                                            },
                                        );
                                    })),
                            ),
                    )
                    .child(div().h(px(90.)).child(Editor::new(&self.curl_input).size_full())),
            })
    }
}
