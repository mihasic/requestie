use std::collections::BTreeMap;

use gpui::{
    Anchor, Context, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
};
use gpui_component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    tab::{Tab, TabBar},
    tag::Tag,
    v_flex,
};
use requestie_core::{HttpRequestSpec, OpenApiOperationSummary};

use super::inspector_extras::format_response_body;
use super::{ImportMode, RequestieApp, SidebarTab, method_tag};

impl RequestieApp {
    pub fn render_sidebar(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme().clone();
        let query = self.filter_input.read(cx).value().to_ascii_lowercase();
        let view = cx.entity().downgrade();

        let list_body = v_flex().p_2().gap_2().map(|el| match self.sidebar_tab {
            SidebarTab::OpenApi => self.render_openapi_list(el, &query, cx),
            SidebarTab::Saved => self.render_saved_list(el, &query, cx),
            SidebarTab::History => self.render_history_list(el, &query, cx),
        });

        let selected_tab_ix = match self.sidebar_tab {
            SidebarTab::OpenApi => 0,
            SidebarTab::Saved => 1,
            SidebarTab::History => 2,
        };

        v_flex()
            .size_full()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .p_2p5()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(div().flex_1().child(Input::new(&self.filter_input).small()))
                            .child(
                                Button::new("sidebar-add-btn")
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .tooltip("New Request or Import…")
                                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                        let v_new = view.clone();
                                        let v_api = view.clone();
                                        let v_bruno = view.clone();
                                        let v_pm = view.clone();
                                        let v_curl = view.clone();
                                        let v_run = view.clone();
                                        menu.item(PopupMenuItem::new("New Request").on_click(
                                            move |_, window, cx| {
                                                let _ = v_new.update(cx, |this, cx| {
                                                    this.open_new_blank_tab(window, cx);
                                                });
                                            },
                                        ))
                                        .separator()
                                        .item(
                                            PopupMenuItem::new("Add OpenAPI Spec…").on_click(
                                                move |_, _, cx| {
                                                    let _ = v_api.update(cx, |this, cx| {
                                                        this.import_mode = ImportMode::OpenApi;
                                                        this.show_import_drawer = true;
                                                        this.show_env_drawer = false;
                                                        cx.notify();
                                                    });
                                                },
                                            ),
                                        )
                                        .item(
                                            PopupMenuItem::new("Import Bruno Folder…").on_click(
                                                move |_, _, cx| {
                                                    let _ = v_bruno.update(cx, |this, cx| {
                                                        this.import_mode = ImportMode::Bruno;
                                                        this.show_import_drawer = true;
                                                        this.show_env_drawer = false;
                                                        cx.notify();
                                                    });
                                                },
                                            ),
                                        )
                                        .item(
                                            PopupMenuItem::new("Import Postman JSON…").on_click(
                                                move |_, _, cx| {
                                                    let _ = v_pm.update(cx, |this, cx| {
                                                        this.import_mode = ImportMode::Postman;
                                                        this.show_import_drawer = true;
                                                        this.show_env_drawer = false;
                                                        cx.notify();
                                                    });
                                                },
                                            ),
                                        )
                                        .item(
                                            PopupMenuItem::new("Import from cURL…").on_click(
                                                move |_, _, cx| {
                                                    let _ = v_curl.update(cx, |this, cx| {
                                                        this.import_mode = ImportMode::Curl;
                                                        this.show_import_drawer = true;
                                                        this.show_env_drawer = false;
                                                        cx.notify();
                                                    });
                                                },
                                            ),
                                        )
                                        .separator()
                                        .item(
                                            PopupMenuItem::new("Run All Saved Requests").on_click(
                                                move |_, window, cx| {
                                                    let _ = v_run.update(cx, |this, cx| {
                                                        this.run_collection_flow(None, window, cx);
                                                    });
                                                },
                                            ),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        TabBar::new("sidebar-mode")
                            .segmented()
                            .small()
                            .w_full()
                            .selected_index(selected_tab_ix)
                            .on_click(cx.listener(|this, ix, _, cx| {
                                this.sidebar_tab = match *ix {
                                    0 => SidebarTab::OpenApi,
                                    1 => SidebarTab::Saved,
                                    _ => {
                                        this.refresh_history();
                                        SidebarTab::History
                                    }
                                };
                                cx.notify();
                            }))
                            .child(Tab::new().label("API").flex_1())
                            .child(Tab::new().label("Saved").flex_1())
                            .child(Tab::new().label("History").flex_1()),
                    ),
            )
            .child(div().flex_1().min_h_0().child(list_body.overflow_y_scrollbar()))
    }

    fn render_openapi_list(
        &self,
        mut root: gpui::Div,
        query: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.theme();
        let view = cx.entity().downgrade();
        let Some(snap) = &self.snapshot else {
            return root.child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No workspace loaded"),
            );
        };
        if snap.loaded_specs.is_empty() {
            return root.child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No OpenAPI specs loaded. Click + to add one."),
            );
        }

        for (spec_ix, spec) in snap.loaded_specs.iter().enumerate() {
            let mut by_tag: BTreeMap<String, Vec<&OpenApiOperationSummary>> = BTreeMap::new();
            for op in &spec.operations {
                let hay = format!(
                    "{} {} {} {}",
                    op.method,
                    op.path,
                    op.summary.as_deref().unwrap_or(""),
                    op.tags.join(" ")
                )
                .to_ascii_lowercase();
                if !query.is_empty() && !hay.contains(query) {
                    continue;
                }
                let tag = op
                    .tags
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "General".to_string());
                by_tag.entry(tag).or_default().push(op);
            }

            if by_tag.is_empty() && spec.load_error.is_none() {
                continue;
            }

            let mut spec_box = v_flex().gap_1().child(
                div()
                    .px_2p5()
                    .pt_1()
                    .text_xs()
                    .font_semibold()
                    .text_color(theme.muted_foreground)
                    .child(spec.title.clone()),
            );

            if let Some(err) = &spec.load_error {
                spec_box = spec_box.child(
                    div()
                        .px_2p5()
                        .text_xs()
                        .text_color(theme.danger)
                        .child(format!("Load error: {err}")),
                );
            }

            for (tag_name, ops) in by_tag {
                spec_box = spec_box.child(
                    div()
                        .px_2p5()
                        .pt_1p5()
                        .text_xs()
                        .font_semibold()
                        .text_color(theme.muted_foreground)
                        .child(tag_name.to_ascii_uppercase()),
                );
                for (op_ix, op) in ops.into_iter().enumerate() {
                    let active = self.selected_op_key.as_deref() == Some(&op.operation_key);
                    let req = op.default_request.clone();
                    let req_tab = req.clone();
                    let schema = op.request_json_schema.clone();
                    let schema_tab = schema.clone();
                    let label = op
                        .summary
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&op.path)
                        .to_string();
                    let show_sub_path = label != op.path;
                    let item_id = spec_ix * 10_000 + op_ix;
                    let view_ctx = view.clone();

                    spec_box = spec_box.child(
                        h_flex()
                            .id(("op", item_id))
                            .gap_2()
                            .px_2p5()
                            .py_1p5()
                            .rounded_md()
                            .cursor_pointer()
                            .items_center()
                            .when(active, |el| el.bg(theme.list_active))
                            .hover(|el| el.bg(theme.list_hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_request_in_tab(
                                    req.clone(),
                                    schema.clone(),
                                    None,
                                    false,
                                    window,
                                    cx,
                                );
                            }))
                            .context_menu(move |menu, _, _| {
                                let req = req_tab.clone();
                                let schema = schema_tab.clone();
                                let view_ctx = view_ctx.clone();
                                menu.item(PopupMenuItem::new("Open in New Tab").on_click(
                                    move |_, window, cx| {
                                        let _ = view_ctx.update(cx, |this, cx| {
                                            this.open_request_in_tab(
                                                req.clone(),
                                                schema.clone(),
                                                None,
                                                true,
                                                window,
                                                cx,
                                            );
                                        });
                                    },
                                ))
                            })
                            .child(method_tag(&op.method))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().text_xs().truncate().child(label))
                                    .when(show_sub_path, |col| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .truncate()
                                                .child(op.path.clone()),
                                        )
                                    }),
                            ),
                    );
                }
            }
            root = root.child(spec_box);
        }
        root
    }

    fn render_saved_list(
        &self,
        mut root: gpui::Div,
        query: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.theme();
        let view = cx.entity().downgrade();
        let Some(snap) = &self.snapshot else {
            return root;
        };

        let mut by_folder: BTreeMap<String, Vec<&HttpRequestSpec>> = BTreeMap::new();
        for req in &snap.saved_requests {
            let hay = format!("{} {} {} {}", req.folder, req.name, req.method, req.url)
                .to_ascii_lowercase();
            if !query.is_empty() && !hay.contains(query) {
                continue;
            }
            by_folder.entry(req.folder.clone()).or_default().push(req);
        }
        if by_folder.is_empty() {
            return root.child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No saved requests."),
            );
        }

        for (folder_raw, reqs) in by_folder {
            let folder_display = if folder_raw.trim().is_empty() {
                "GENERAL".to_string()
            } else {
                folder_raw.to_ascii_uppercase()
            };
            let folder_filter = (!folder_raw.trim().is_empty()).then_some(folder_raw);

            let mut group = v_flex().gap_1().child(
                div()
                    .px_2p5()
                    .pt_1p5()
                    .text_xs()
                    .font_semibold()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(folder_display),
            );
            for req in reqs {
                let active = self.selected_request.id == req.id && self.selected_op_key.is_none();
                let req_clone = req.clone();
                let req_newtab = req.clone();
                let del_id = req.id.clone();
                let folder_arg = folder_filter.clone();
                let view_ctx = view.clone();

                group = group.child(
                    h_flex()
                        .id(SharedString::from(format!("saved-{}", req.id)))
                        .gap_2()
                        .px_2p5()
                        .py_1p5()
                        .rounded_md()
                        .cursor_pointer()
                        .items_center()
                        .when(active, |el| el.bg(theme.list_active))
                        .hover(|el| el.bg(theme.list_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_request_in_tab(req_clone.clone(), None, None, false, window, cx);
                        }))
                        .context_menu(move |menu, _, _| {
                            let req_nt = req_newtab.clone();
                            let del_id = del_id.clone();
                            let folder_arg = folder_arg.clone();
                            let v_nt = view_ctx.clone();
                            let v_run = view_ctx.clone();
                            let v_del = view_ctx.clone();

                            let mut m = menu.item(PopupMenuItem::new("Open in New Tab").on_click(
                                move |_, window, cx| {
                                    let _ = v_nt.update(cx, |this, cx| {
                                        this.open_request_in_tab(
                                            req_nt.clone(),
                                            None,
                                            None,
                                            true,
                                            window,
                                            cx,
                                        );
                                    });
                                },
                            ));
                            if let Some(folder) = folder_arg {
                                m = m.item(PopupMenuItem::new("Run Folder").on_click(
                                    move |_, window, cx| {
                                        let _ = v_run.update(cx, |this, cx| {
                                            this.run_collection_flow(
                                                Some(folder.clone()),
                                                window,
                                                cx,
                                            );
                                        });
                                    },
                                ));
                            }
                            m.separator().item(
                                PopupMenuItem::new("Delete Request").danger().on_click(
                                    move |_, window, cx| {
                                        let _ = v_del.update(cx, |this, cx| {
                                            let root = this.root_dir();
                                            if root.is_empty() {
                                                return;
                                            }
                                            this.spawn_core(
                                                window,
                                                cx,
                                                requestie_core::delete_request(root, del_id.clone()),
                                                |this, res, window, cx| match res {
                                                    Ok(snap) => this.apply_snapshot(snap, window, cx),
                                                    Err(err) => {
                                                        this.error_banner = Some(err.into());
                                                        cx.notify();
                                                    }
                                                },
                                            );
                                        });
                                    },
                                ),
                            )
                        })
                        .child(method_tag(&req.method))
                        .child(div().flex_1().text_xs().truncate().child(req.name.clone())),
                );
            }
            root = root.child(group);
        }
        root
    }

    fn render_history_list(
        &self,
        mut root: gpui::Div,
        query: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.theme();
        let view = cx.entity().downgrade();

        let filtered: Vec<_> = self
            .history_entries
            .iter()
            .filter(|entry| {
                if query.is_empty() {
                    return true;
                }
                let hay = format!(
                    "{} {} {} {} {}",
                    entry.request.method,
                    entry.request.name,
                    entry.request.url,
                    entry.response.resolved_url,
                    entry.response.status
                )
                .to_ascii_lowercase();
                hay.contains(query)
            })
            .collect();

        if filtered.is_empty() {
            return root.child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No execution history yet."),
            );
        }

        root = root.child(
            h_flex()
                .px_2p5()
                .pt_1()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .font_semibold()
                        .text_color(theme.muted_foreground)
                        .child("RECENT"),
                )
                .child(
                    Button::new("clear-history")
                        .xsmall()
                        .ghost()
                        .label("Clear")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_workspace_history(cx);
                        })),
                ),
        );

        for entry in filtered {
            let status_tag = if entry.response.ok {
                Tag::success()
            } else {
                Tag::danger()
            }
            .outline()
            .xsmall()
            .child(entry.response.status.to_string());

            let title = if entry.request.name.trim().is_empty() {
                entry.response.resolved_url.clone()
            } else {
                entry.request.name.clone()
            };
            let sub = format!("{} ms · {}", entry.response.elapsed_ms, entry.environment);
            let req_click = entry.request.clone();
            let resp_click = entry.response.clone();

            let baseline_label = format!(
                "{} {} ({})",
                entry.request.method, title, entry.response.status
            );
            let baseline_body = format_response_body(&entry.response);
            let view_ctx = view.clone();

            root = root.child(
                v_flex()
                    .id(SharedString::from(format!("hist-{}", entry.id)))
                    .gap_1()
                    .px_2p5()
                    .py_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|el| el.bg(theme.list_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_request_in_tab(
                            req_click.clone(),
                            None,
                            Some(resp_click.clone()),
                            false,
                            window,
                            cx,
                        );
                    }))
                    .context_menu(move |menu, _, _| {
                        let lbl = baseline_label.clone();
                        let body = baseline_body.clone();
                        let v_pin = view_ctx.clone();
                        menu.item(PopupMenuItem::new("Pin as Diff Baseline").on_click(
                            move |_, _, cx| {
                                let _ = v_pin.update(cx, |this, cx| {
                                    this.pinned_diff_body = Some((lbl.clone(), body.clone()));
                                    cx.notify();
                                });
                            },
                        ))
                    })
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(status_tag)
                            .child(method_tag(&entry.request.method))
                            .child(div().flex_1().text_xs().truncate().child(title)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(sub),
                    ),
            );
        }
        root
    }
}
