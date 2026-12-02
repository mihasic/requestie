use gpui::{
    Context, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    scroll::ScrollableElement as _,
    tag::Tag,
    v_flex,
};
use requestie_core::HttpRequestSpec;

use super::{RequestieApp, method_tag};

impl RequestieApp {
    pub fn run_collection_flow(
        &mut self,
        folder_filter: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self.root_dir();
        if root.is_empty() || self.running_collection {
            return;
        }
        let active_env = self.snapshot.as_ref().map(|s| s.active_environment.clone());
        let fail_fast = self.runner_fail_fast;

        self.running_collection = true;
        self.show_runner_panel = true;
        self.error_banner = None;
        cx.notify();

        self.spawn_core(
            window,
            cx,
            async move {
                let report =
                    requestie_core::run_collection(root.clone(), folder_filter, active_env, fail_fast)
                        .await?;
                let snap = requestie_core::load_workspace(Some(root)).await?;
                Ok((report, snap))
            },
            |this, res, window, cx| {
                this.running_collection = false;
                match res {
                    Ok((report, snap)) => {
                        this.collection_report = Some(report);
                        this.apply_snapshot(snap, window, cx);
                    }
                    Err(err) => {
                        this.error_banner = Some(err.into());
                        cx.notify();
                    }
                }
            },
        );
    }

    pub fn render_runner_panel(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme().clone();
        let report = self.collection_report.as_ref();

        v_flex()
            .p_2()
            .gap_1p5()
            .bg(theme.secondary)
            .border_t_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().text_xs().font_semibold().child("Collection Run Report"))
                    .when_some(report, |el, rep| {
                        let scope = rep
                            .folder_filter
                            .as_deref()
                            .unwrap_or("All folders")
                            .to_string();
                        let passed_tag = if rep.failed_requests == 0 {
                            Tag::success()
                        } else {
                            Tag::warning()
                        }
                        .outline()
                        .xsmall()
                        .child(format!("{}/{} passed", rep.passed_requests, rep.total_requests));

                        el.child(passed_tag)
                            .when(rep.failed_requests > 0, |el| {
                                el.child(
                                    Tag::danger()
                                        .outline()
                                        .xsmall()
                                        .child(format!("{} failed", rep.failed_requests)),
                                )
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "{} · env={} · {} ms",
                                        scope, rep.environment, rep.total_elapsed_ms
                                    )),
                            )
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("close-runner-panel")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Close)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_runner_panel = false;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.running_collection, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Running saved requests sequentially..."),
                )
            })
            .when_some(report, |el, rep| {
                el.child(
                    div().max_h(px(210.)).child(
                        v_flex()
                            .gap_1()
                            .when(rep.steps.is_empty(), |l| {
                                l.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("No saved requests matched this run."),
                                )
                            })
                            .children(rep.steps.iter().enumerate().map(|(ix, step)| {
                                let step_ok = step.response.as_ref().is_ok_and(|r| r.ok);
                                let badge = if step_ok {
                                    Tag::success().outline().xsmall().child("PASS")
                                } else {
                                    Tag::danger().outline().xsmall().child("FAIL")
                                };
                                let detail = match &step.response {
                                    Ok(r) => {
                                        let assert_summary = if r.assertions.is_empty() {
                                            String::new()
                                        } else {
                                            let passed =
                                                r.assertions.iter().filter(|a| a.passed).count();
                                            format!(" · assertions {}/{}", passed, r.assertions.len())
                                        };
                                        format!(
                                            "{} {} · {} ms{}",
                                            r.status, r.status_text, r.elapsed_ms, assert_summary
                                        )
                                    }
                                    Err(err) => format!("Error: {err}"),
                                };
                                let req_id = step.request_id.clone();
                                let req_name = step.request_name.clone();
                                let req_folder = step.folder.clone();
                                let req_method = step.method.clone();
                                let resp_opt = step.response.clone().ok();

                                v_flex()
                                    .id(SharedString::from(format!("run-step-{ix}")))
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|el| el.bg(theme.list_hover))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let req = this
                                            .snapshot
                                            .as_ref()
                                            .and_then(|s| {
                                                s.saved_requests
                                                    .iter()
                                                    .find(|r| r.id == req_id)
                                                    .cloned()
                                            })
                                            .unwrap_or_else(|| HttpRequestSpec {
                                                id: req_id.clone(),
                                                name: req_name.clone(),
                                                folder: req_folder.clone(),
                                                method: req_method.clone(),
                                                url: resp_opt
                                                    .as_ref()
                                                    .map(|r| r.resolved_url.clone())
                                                    .unwrap_or_default(),
                                                ..Default::default()
                                            });
                                        this.open_request_in_tab(
                                            req,
                                            None,
                                            resp_opt.clone(),
                                            false,
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        h_flex()
                                            .gap_1p5()
                                            .items_center()
                                            .child(badge)
                                            .child(method_tag(&step.method))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_semibold()
                                                    .child(step.request_name.clone()),
                                            )
                                            .when(!step.folder.trim().is_empty(), |r| {
                                                r.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .child(format!("[{}]", step.folder)),
                                                )
                                            })
                                            .child(div().flex_1())
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(detail),
                                            ),
                                    )
                                    .when_some(step.response.as_ref().ok(), |el, r| {
                                        el.when(!r.assertions.is_empty(), |el| {
                                            el.child(
                                                h_flex().gap_1p5().pl_4().flex_wrap().children(
                                                    r.assertions.iter().map(|a| {
                                                        let color = if a.passed {
                                                            theme.success
                                                        } else {
                                                            theme.danger
                                                        };
                                                        let prefix = if a.passed { "✓" } else { "✗" };
                                                        div()
                                                            .text_xs()
                                                            .text_color(color)
                                                            .child(format!("{prefix} {}", a.message))
                                                    }),
                                                ),
                                            )
                                        })
                                    })
                            }))
                            .overflow_y_scrollbar(),
                    ),
                )
            })
    }
}
