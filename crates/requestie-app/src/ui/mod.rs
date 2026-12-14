mod drawers;
mod inspector_extras;
mod json_lsp;
mod palette;
mod runner_view;
mod sidebar;
mod workbench;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Anchor, App, AppContext, Bounds, Context, Entity, InteractiveElement as _, IntoElement,
    KeyBinding, Menu, MenuItem, OsAction, ParentElement as _, PathPromptOptions, PromptLevel,
    Render, SharedString, Styled as _, Subscription, SystemMenuType, Window, WindowBounds,
    WindowOptions, div, px, size,
};
use gpui_component::{
    ActiveTheme as _, IconName, Root, Sizable as _, Theme, ThemeMode, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{
        Copy, Cut, EditorState, InputEvent, InputState, Paste, Redo, SelectAll, Undo,
    },
    menu::{DropdownMenu as _, PopupMenuItem},
    resizable::{h_resizable, resizable_panel},
    tag::Tag,
    v_flex,
};
use gpui_platform::application;
use requestie_core::{
    AssertionKind, AssertionRule, AuthConfig, BodyType, CodegenLang, CollectionRunReport,
    EnvironmentData, ExecutionResponse, ExtractionRule, HistoryEntry, HttpRequestSpec, KeyValueRow,
    WorkspaceSnapshot,
};

gpui::actions!(
    requestie,
    [
        SendRequest,
        SaveRequest,
        NewRequest,
        OpenWorkspace,
        ImportSpecOrCollection,
        ExportWorkspaceHttp,
        CloseTab,
        TogglePalette,
        ToggleSidebar,
        ToggleEnvDrawer,
        RunSavedCollection,
        ReloadSpecs,
        ToggleTls,
        ToggleTheme,
        ShowAbout,
        QuitApp
    ]
);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    OpenApi,
    Saved,
    History,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RequestTab {
    Body,
    Params,
    Headers,
    Auth,
    ChainAssert,
    Code,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ResponseTab {
    Body,
    Headers,
    Assertions,
    Diff,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    OpenApi,
    Bruno,
    Postman,
    Curl,
}

#[derive(Clone)]
pub struct RequestTabSlot {
    pub id: String,
    pub title: String,
    pub request: HttpRequestSpec,
    pub schema: Option<serde_json::Value>,
    pub op_key: Option<String>,
    pub last_response: Option<ExecutionResponse>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AuthMode {
    Inherit,
    None,
    Bearer,
    ApiKey,
    Basic,
    OAuth2ClientCredentials,
    OAuth2Pkce,
    AzCli,
}

impl AuthMode {
    pub const ALL: [Self; 8] = [
        Self::Inherit,
        Self::None,
        Self::Bearer,
        Self::ApiKey,
        Self::Basic,
        Self::OAuth2ClientCredentials,
        Self::OAuth2Pkce,
        Self::AzCli,
    ];

    pub fn from_config(cfg: &AuthConfig) -> Self {
        match cfg {
            AuthConfig::Inherit => Self::Inherit,
            AuthConfig::None => Self::None,
            AuthConfig::Bearer { .. } => Self::Bearer,
            AuthConfig::ApiKey { .. } => Self::ApiKey,
            AuthConfig::Basic { .. } => Self::Basic,
            AuthConfig::OAuth2ClientCredentials { .. } => Self::OAuth2ClientCredentials,
            AuthConfig::OAuth2Pkce { .. } => Self::OAuth2Pkce,
            AuthConfig::AzCli { .. } => Self::AzCli,
        }
    }
}

pub struct KvInputRow {
    pub key: Entity<InputState>,
    pub value: Entity<InputState>,
    pub enabled: bool,
}

pub struct ExtractInputRow {
    pub variable: Entity<InputState>,
    pub json_pointer: Entity<InputState>,
    pub enabled: bool,
}

pub struct AssertInputRow {
    pub kind: AssertionKind,
    pub target: Entity<InputState>,
    pub expected: Entity<InputState>,
    pub enabled: bool,
}

pub struct EnvVarRow {
    pub key: Entity<InputState>,
    pub value: Entity<InputState>,
    pub is_secret: bool,
    pub revealed: bool,
}

pub struct AuthFields {
    pub mode: AuthMode,
    pub token: Entity<InputState>,
    pub username: Entity<InputState>,
    pub password: Entity<InputState>,
    pub api_key_name: Entity<InputState>,
    pub api_key_value: Entity<InputState>,
    pub api_key_in_query: bool,
    pub oauth_auth_url: Entity<InputState>,
    pub oauth_token_url: Entity<InputState>,
    pub oauth_client_id: Entity<InputState>,
    pub oauth_client_secret: Entity<InputState>,
    pub oauth_scope: Entity<InputState>,
    pub oauth_redirect_port: Entity<InputState>,
    pub az_scope: Entity<InputState>,
}

pub struct RequestieApp {
    pub tokio_rt: Arc<tokio::runtime::Runtime>,
    pub snapshot: Option<WorkspaceSnapshot>,
    pub filter_input: Entity<InputState>,
    pub sidebar_tab: SidebarTab,
    pub open_tabs: Vec<RequestTabSlot>,
    pub active_tab_ix: usize,
    pub selected_request: HttpRequestSpec,
    pub selected_schema: Option<serde_json::Value>,
    pub selected_op_key: Option<String>,
    pub req_name_input: Entity<InputState>,
    pub req_folder_input: Entity<InputState>,
    pub url_input: Entity<InputState>,
    pub timeout_input: Entity<InputState>,
    pub body_editor: Entity<EditorState>,
    pub graphql_vars_editor: Entity<EditorState>,
    pub code_preview_editor: Entity<EditorState>,
    pub code_lang: CodegenLang,
    pub response_editor: Entity<EditorState>,
    pub resp_pointer_input: Entity<InputState>,
    pub show_resp_filter: bool,
    pub pinned_diff_body: Option<(String, String)>,
    pub previous_response_body: Option<(String, String)>,
    pub lsp_context: Rc<RefCell<json_lsp::JsonLspContext>>,
    pub path_param_rows: Vec<KvInputRow>,
    pub query_param_rows: Vec<KvInputRow>,
    pub header_rows: Vec<KvInputRow>,
    pub form_field_rows: Vec<KvInputRow>,
    pub multipart_field_rows: Vec<KvInputRow>,
    pub extract_rows: Vec<ExtractInputRow>,
    pub assert_rows: Vec<AssertInputRow>,
    pub auth_fields: AuthFields,
    pub editing_default_auth: bool,
    pub req_tab: RequestTab,
    pub resp_tab: ResponseTab,
    pub last_response: Option<ExecutionResponse>,
    pub sending: bool,
    pub error_banner: Option<SharedString>,
    pub show_palette: bool,
    pub show_sidebar: bool,
    pub filter_palette_input: Entity<InputState>,
    pub show_env_drawer: bool,
    pub editing_env_name: String,
    pub env_var_rows: Vec<EnvVarRow>,
    pub new_env_name_input: Entity<InputState>,
    pub show_import_drawer: bool,
    pub import_mode: ImportMode,
    pub spec_name_input: Entity<InputState>,
    pub spec_location_input: Entity<InputState>,
    pub bruno_dir_input: Entity<InputState>,
    pub postman_col_input: Entity<InputState>,
    pub postman_env_input: Entity<InputState>,
    pub curl_input: Entity<EditorState>,
    pub curl_name_input: Entity<InputState>,
    pub history_entries: Vec<HistoryEntry>,
    pub collection_report: Option<CollectionRunReport>,
    pub running_collection: bool,
    pub runner_fail_fast: bool,
    pub show_runner_panel: bool,
    _subscriptions: Vec<Subscription>,
}

pub fn launch(workspace_dir: String) {
    let rt = Arc::new(tokio::runtime::Runtime::new().expect("failed to create tokio runtime"));
    application()
        .with_assets(gpui_kit_assets::Assets)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);

            cx.bind_keys([
                KeyBinding::new("cmd-enter", SendRequest, None),
                KeyBinding::new("cmd-s", SaveRequest, None),
                KeyBinding::new("cmd-n", NewRequest, None),
                KeyBinding::new("cmd-o", OpenWorkspace, None),
                KeyBinding::new("cmd-i", ImportSpecOrCollection, None),
                KeyBinding::new("cmd-w", CloseTab, None),
                KeyBinding::new("cmd-k", TogglePalette, None),
                KeyBinding::new("cmd-b", ToggleSidebar, None),
                KeyBinding::new("cmd-e", ToggleEnvDrawer, None),
                KeyBinding::new("cmd-r", ReloadSpecs, None),
                KeyBinding::new("cmd-shift-t", ToggleTheme, None),
                KeyBinding::new("cmd-q", QuitApp, None),
            ]);

            cx.set_menus([
                Menu {
                    name: "Requestie".into(),
                    items: vec![
                        MenuItem::action("About Requestie", ShowAbout),
                        MenuItem::action("Toggle Dark / Light Appearance", ToggleTheme),
                        MenuItem::separator(),
                        MenuItem::os_submenu("Services", SystemMenuType::Services),
                        MenuItem::separator(),
                        MenuItem::action("Quit Requestie", QuitApp),
                    ],
                    disabled: false,
                },
                Menu {
                    name: "File".into(),
                    items: vec![
                        MenuItem::action("New Request Tab", NewRequest),
                        MenuItem::action("Open Workspace…", OpenWorkspace),
                        MenuItem::action("Add OpenAPI Spec / Import…", ImportSpecOrCollection),
                        MenuItem::action("Export Workspace to .http", ExportWorkspaceHttp),
                        MenuItem::separator(),
                        MenuItem::action("Save Request", SaveRequest),
                        MenuItem::action("Close Tab", CloseTab),
                    ],
                    disabled: false,
                },
                Menu {
                    name: "Edit".into(),
                    items: vec![
                        MenuItem::os_action("Undo", Undo, OsAction::Undo),
                        MenuItem::os_action("Redo", Redo, OsAction::Redo),
                        MenuItem::separator(),
                        MenuItem::os_action("Cut", Cut, OsAction::Cut),
                        MenuItem::os_action("Copy", Copy, OsAction::Copy),
                        MenuItem::os_action("Paste", Paste, OsAction::Paste),
                        MenuItem::separator(),
                        MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
                    ],
                    disabled: false,
                },
                Menu {
                    name: "View".into(),
                    items: vec![
                        MenuItem::action("Quick Switcher…", TogglePalette),
                        MenuItem::action("Toggle Sidebar", ToggleSidebar),
                        MenuItem::action("Environments & Secrets…", ToggleEnvDrawer),
                    ],
                    disabled: false,
                },
                Menu {
                    name: "Request".into(),
                    items: vec![
                        MenuItem::action("Send Request", SendRequest),
                        MenuItem::action("Run Saved Collection", RunSavedCollection),
                        MenuItem::action("Reload OpenAPI Specs", ReloadSpecs),
                        MenuItem::action("Toggle Accept Self-Signed TLS", ToggleTls),
                    ],
                    disabled: false,
                },
            ]);

            cx.on_action(|_: &QuitApp, cx| cx.quit());

            let bounds = Bounds::centered(None, size(px(1360.), px(860.)), cx);
            cx.spawn(async move |cx| {
                cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        ..TitleBar::window_options()
                    },
                    move |window, cx| {
                        let view = cx.new(|cx| RequestieApp::new(workspace_dir, rt, window, cx));
                        cx.new(|cx| Root::new(view, window, cx))
                    },
                )
                .await
                .expect("failed to open window");
                cx.update(|cx| cx.activate(true));
            })
            .detach();
        });
}

fn empty_request() -> HttpRequestSpec {
    HttpRequestSpec {
        id: uuid::Uuid::new_v4().to_string(),
        name: "New Request".into(),
        folder: String::new(),
        method: "GET".into(),
        url: "{{host}}/".into(),
        body_type: BodyType::None,
        auth: AuthConfig::Inherit,
        ..Default::default()
    }
}

pub fn make_input(
    window: &mut Window,
    cx: &mut Context<RequestieApp>,
    placeholder: &str,
    value: &str,
) -> Entity<InputState> {
    let placeholder = placeholder.to_string();
    let value = value.to_string();
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value)
    })
}

pub fn method_tag(method: &str) -> Tag {
    let upper = method.to_ascii_uppercase();
    let tag = match upper.as_str() {
        "POST" => Tag::success(),
        "PUT" | "PATCH" => Tag::warning(),
        "DELETE" => Tag::danger(),
        "GET" => Tag::info(),
        _ => Tag::secondary(),
    };
    tag.outline().xsmall().child(upper)
}

impl RequestieApp {
    fn new(
        initial_workspace: String,
        tokio_rt: Arc<tokio::runtime::Runtime>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = make_input(window, cx, "Search…", "");
        let filter_palette_input =
            make_input(window, cx, "Jump to OpenAPI endpoint, saved request, env, or action...", "");
        let req_name_input = make_input(window, cx, "Request name", "New Request");
        let req_folder_input = make_input(window, cx, "Folder", "");
        let url_input = make_input(window, cx, "https://... or {{host}}/path", "{{host}}/");
        let timeout_input = make_input(window, cx, "e.g. 30000 (optional)", "");
        let body_editor = cx.new(|cx| EditorState::new(window, cx).language("json"));
        let graphql_vars_editor = cx.new(|cx| EditorState::new(window, cx).language("json"));
        let code_preview_editor = cx.new(|cx| EditorState::new(window, cx).language("bash"));
        let response_editor = cx.new(|cx| EditorState::new(window, cx).language("json"));
        let resp_pointer_input = make_input(window, cx, "JSON Pointer (e.g. /data/0)", "");
        let curl_input = cx.new(|cx| EditorState::new(window, cx));
        let curl_name_input = make_input(window, cx, "Optional request name", "");

        let lsp_context = Rc::new(RefCell::new(json_lsp::JsonLspContext::default()));
        let lsp_provider = Rc::new(json_lsp::JsonSchemaLspProvider::new(lsp_context.clone()));
        body_editor.update(cx, |state, _| {
            state.lsp_mut().completion_provider = Some(lsp_provider.clone());
            state.lsp_mut().hover_provider = Some(lsp_provider);
        });

        let body_sub = cx.subscribe_in(&body_editor, window, |this, editor, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) {
                let is_json = this.selected_request.body_type == BodyType::Json;
                json_lsp::refresh_body_diagnostics(
                    editor,
                    this.selected_schema.as_ref(),
                    is_json,
                    cx,
                );
                if this.req_tab == RequestTab::Code {
                    this.refresh_code_preview(window, cx);
                }
                cx.notify();
            }
        });

        let url_sub = cx.subscribe_in(&url_input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) && this.req_tab == RequestTab::Code {
                this.refresh_code_preview(window, cx);
                cx.notify();
            }
        });

        let name_sub = cx.subscribe_in(&req_name_input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) {
                if this.req_tab == RequestTab::Code {
                    this.refresh_code_preview(window, cx);
                }
                cx.notify();
            }
        });

        let ptr_sub = cx.subscribe_in(
            &resp_pointer_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.refresh_response_editor(window, cx);
                    cx.notify();
                }
            },
        );

        let palette_sub = cx.subscribe_in(
            &filter_palette_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    this.execute_first_palette_match(window, cx);
                }
                _ => {}
            },
        );

        let filter_sub = cx.subscribe_in(&filter_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });

        let auth_fields = AuthFields {
            mode: AuthMode::Inherit,
            token: make_input(window, cx, "Bearer token or {{apiToken}}", ""),
            username: make_input(window, cx, "Username", ""),
            password: make_input(window, cx, "Password", ""),
            api_key_name: make_input(window, cx, "Header / query param name", "X-Api-Key"),
            api_key_value: make_input(window, cx, "API Key value", ""),
            api_key_in_query: false,
            oauth_auth_url: make_input(window, cx, "Authorization URL", ""),
            oauth_token_url: make_input(window, cx, "Token URL", ""),
            oauth_client_id: make_input(window, cx, "Client ID", ""),
            oauth_client_secret: make_input(window, cx, "Client Secret", ""),
            oauth_scope: make_input(window, cx, "Scope", ""),
            oauth_redirect_port: make_input(window, cx, "8400", "8400"),
            az_scope: make_input(window, cx, "https://management.azure.com/.default", ""),
        };

        let initial_blank = empty_request();
        let initial_tab = RequestTabSlot {
            id: initial_blank.id.clone(),
            title: initial_blank.name.clone(),
            request: initial_blank.clone(),
            schema: None,
            op_key: None,
            last_response: None,
        };

        let mut app = Self {
            tokio_rt,
            snapshot: None,
            filter_input,
            sidebar_tab: SidebarTab::OpenApi,
            open_tabs: vec![initial_tab],
            active_tab_ix: 0,
            selected_request: initial_blank,
            selected_schema: None,
            selected_op_key: None,
            req_name_input,
            req_folder_input,
            url_input,
            timeout_input,
            body_editor,
            graphql_vars_editor,
            code_preview_editor,
            code_lang: CodegenLang::Curl,
            response_editor,
            resp_pointer_input,
            show_resp_filter: false,
            pinned_diff_body: None,
            previous_response_body: None,
            lsp_context,
            path_param_rows: Vec::new(),
            query_param_rows: Vec::new(),
            header_rows: Vec::new(),
            form_field_rows: Vec::new(),
            multipart_field_rows: Vec::new(),
            extract_rows: Vec::new(),
            assert_rows: Vec::new(),
            auth_fields,
            editing_default_auth: false,
            req_tab: RequestTab::Body,
            resp_tab: ResponseTab::Body,
            last_response: None,
            sending: false,
            error_banner: None,
            show_palette: false,
            show_sidebar: true,
            filter_palette_input,
            show_env_drawer: false,
            editing_env_name: "default".into(),
            env_var_rows: Vec::new(),
            new_env_name_input: make_input(window, cx, "new-env", ""),
            show_import_drawer: false,
            import_mode: ImportMode::OpenApi,
            spec_name_input: make_input(window, cx, "Spec name (e.g. Users API)", ""),
            spec_location_input: make_input(window, cx, "File path or http(s)://.../openapi.json", ""),
            bruno_dir_input: make_input(window, cx, "Bruno collection folder path", ""),
            postman_col_input: make_input(window, cx, "Postman collection .json path", ""),
            postman_env_input: make_input(window, cx, "Optional Postman env .json path", ""),
            curl_input,
            curl_name_input,
            history_entries: Vec::new(),
            collection_report: None,
            running_collection: false,
            runner_fail_fast: false,
            show_runner_panel: false,
            _subscriptions: vec![
                body_sub,
                url_sub,
                name_sub,
                ptr_sub,
                palette_sub,
                filter_sub,
            ],
        };
        let rt = app.tokio_rt.clone();
        match rt.block_on(requestie_core::load_workspace(Some(initial_workspace))) {
            Ok(snap) => app.apply_snapshot(snap, window, cx),
            Err(err) => app.error_banner = Some(err.into()),
        }
        app
    }

    pub fn spawn_core<T, F>(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        fut: F,
        on_done: impl FnOnce(&mut Self, Result<T, String>, &mut Window, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T, String>> + Send + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.tokio_rt.spawn(async move {
            let _ = tx.send(fut.await);
        });
        let window_handle = window.window_handle();
        let view = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let res = rx
                    .await
                    .unwrap_or_else(|_| Err("Background task cancelled".into()));
                let _ = window_handle.update(cx, |_, window, cx| {
                    let _ = view.update(cx, |this, cx| on_done(this, res, window, cx));
                });
            })
            .detach();
    }

    pub fn root_dir(&self) -> String {
        self.snapshot
            .as_ref()
            .map(|s| s.root_dir.clone())
            .unwrap_or_default()
    }

    pub fn refresh_history(&mut self) {
        let root = self.root_dir();
        if root.is_empty() {
            self.history_entries.clear();
        } else {
            self.history_entries = requestie_core::load_history(&root);
        }
    }

    pub fn clear_workspace_history(&mut self, cx: &mut Context<Self>) {
        let root = self.root_dir();
        if root.is_empty() {
            return;
        }
        match requestie_core::clear_history(&root) {
            Ok(()) => {
                self.history_entries.clear();
            }
            Err(err) => {
                self.error_banner = Some(err.into());
            }
        }
        cx.notify();
    }

    pub fn export_http_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(snap) = &self.snapshot else {
            return;
        };
        let http_text = requestie_core::export_http_file(snap, None);
        let export_path = std::path::Path::new(&snap.root_dir).join("exported.http");
        match std::fs::write(&export_path, &http_text) {
            Ok(()) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(http_text));
            }
            Err(err) => {
                self.error_banner = Some(format!("Failed to write {}: {err}", export_path.display()).into());
            }
        }
        cx.notify();
    }

    pub fn browse_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browse_path(
            window,
            cx,
            false,
            true,
            "Open Requestie Workspace Directory",
            |this, dir, window, cx| {
                this.open_workspace(dir, window, cx);
            },
        );
    }

    pub fn open_workspace(&mut self, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        self.error_banner = None;
        self.spawn_core(
            window,
            cx,
            requestie_core::load_workspace(Some(dir)),
            |this, res, window, cx| match res {
                Ok(snap) => {
                    let initial_req = snap
                        .saved_requests
                        .iter()
                        .find(|r| r.name == "Create Post (Public API)")
                        .map(|r| (r.clone(), None))
                        .or_else(|| {
                            snap.loaded_specs
                                .iter()
                                .flat_map(|s| s.operations.first())
                                .next()
                                .map(|op| {
                                    (op.default_request.clone(), op.request_json_schema.clone())
                                })
                        })
                        .or_else(|| snap.saved_requests.first().map(|r| (r.clone(), None)));
                    this.apply_snapshot(snap, window, cx);
                    if let Some((req, schema)) = initial_req {
                        this.open_tabs.clear();
                        this.active_tab_ix = 0;
                        this.open_request_in_tab(req, schema, None, true, window, cx);
                    }
                }
                Err(err) => {
                    this.error_banner = Some(err.into());
                    cx.notify();
                }
            },
        );
    }

    pub fn sync_lsp_context(&self) {
        let mut ctx = self.lsp_context.borrow_mut();
        ctx.schema = self.selected_schema.clone();
        if let Some(snap) = &self.snapshot
            && let Some(env) = snap
                .environments
                .iter()
                .find(|e| e.name == snap.active_environment)
        {
            ctx.env_vars = env.variables.clone();
            ctx.secret_keys = env.secret_keys.clone();
        } else {
            ctx.env_vars.clear();
            ctx.secret_keys.clear();
        }
    }

    pub fn apply_snapshot(
        &mut self,
        snap: WorkspaceSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !snap.environments.iter().any(|e| e.name == self.editing_env_name) {
            self.editing_env_name = snap.active_environment.clone();
        }
        self.snapshot = Some(snap);
        self.refresh_history();
        self.sync_lsp_context();
        if self.req_tab == RequestTab::Code {
            self.refresh_code_preview(window, cx);
        }
        if self.show_env_drawer {
            self.sync_env_rows(window, cx);
        }
        cx.notify();
    }

    fn make_tab_slot(
        req: HttpRequestSpec,
        schema: Option<serde_json::Value>,
        last_response: Option<ExecutionResponse>,
    ) -> RequestTabSlot {
        let title = if req.name.trim().is_empty() {
            req.url.clone()
        } else {
            req.name.clone()
        };
        let op_key = req.open_api_ref.as_ref().map(|r| r.operation_key.clone());
        RequestTabSlot {
            id: req.id.clone(),
            title,
            request: req,
            schema,
            op_key,
            last_response,
        }
    }

    pub fn snapshot_active_tab(&mut self, cx: &App) {
        if self.active_tab_ix >= self.open_tabs.len() {
            return;
        }
        let req = self.collect_request(cx);
        let schema = self.selected_schema.clone();
        let last_response = self.last_response.clone();
        if let Some(slot) = self.open_tabs.get_mut(self.active_tab_ix) {
            let title = if req.name.trim().is_empty() {
                req.url.clone()
            } else {
                req.name.clone()
            };
            slot.id = req.id.clone();
            slot.title = title;
            slot.op_key = req.open_api_ref.as_ref().map(|r| r.operation_key.clone());
            slot.request = req;
            slot.schema = schema;
            slot.last_response = last_response;
        }
    }

    pub fn switch_to_tab(&mut self, target_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if target_ix >= self.open_tabs.len() || target_ix == self.active_tab_ix {
            return;
        }
        self.snapshot_active_tab(cx);
        self.active_tab_ix = target_ix;
        let slot = self.open_tabs[target_ix].clone();
        self.last_response = slot.last_response.clone();
        self.load_request(slot.request, slot.schema, window, cx);
        self.refresh_response_editor(window, cx);
    }

    pub fn open_new_blank_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_request_in_tab(empty_request(), None, None, true, window, cx);
    }

    pub fn open_request_in_tab(
        &mut self,
        req: HttpRequestSpec,
        schema: Option<serde_json::Value>,
        resp: Option<ExecutionResponse>,
        force_new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let req_op_key = req.open_api_ref.as_ref().map(|r| r.operation_key.as_str());
        if !force_new_tab {
            let existing_ix = self.open_tabs.iter().position(|t| {
                if let Some(ok) = req_op_key
                    && t.op_key.as_deref() == Some(ok)
                {
                    return true;
                }
                t.id == req.id
            });
            if let Some(ix) = existing_ix {
                if ix != self.active_tab_ix {
                    self.switch_to_tab(ix, window, cx);
                }
                if let Some(r) = resp {
                    if let Some(slot) = self.open_tabs.get_mut(self.active_tab_ix) {
                        slot.last_response = Some(r.clone());
                    }
                    self.last_response = Some(r);
                    self.refresh_response_editor(window, cx);
                }
                cx.notify();
                return;
            }
        }

        if force_new_tab || self.open_tabs.is_empty() {
            if !self.open_tabs.is_empty() {
                self.snapshot_active_tab(cx);
            }
            let slot = Self::make_tab_slot(req.clone(), schema.clone(), resp.clone());
            self.open_tabs.push(slot);
            self.active_tab_ix = self.open_tabs.len() - 1;
        } else if let Some(slot) = self.open_tabs.get_mut(self.active_tab_ix) {
            *slot = Self::make_tab_slot(req.clone(), schema.clone(), resp.clone());
        }

        self.last_response = resp;
        self.load_request(req, schema, window, cx);
        self.refresh_response_editor(window, cx);
    }

    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_tabs.len() <= 1 || ix >= self.open_tabs.len() {
            return;
        }
        if ix != self.active_tab_ix {
            self.snapshot_active_tab(cx);
            self.open_tabs.remove(ix);
            if ix < self.active_tab_ix {
                self.active_tab_ix -= 1;
            }
            cx.notify();
            return;
        }

        self.open_tabs.remove(ix);
        self.active_tab_ix = ix.min(self.open_tabs.len() - 1);
        let slot = self.open_tabs[self.active_tab_ix].clone();
        self.last_response = slot.last_response.clone();
        self.load_request(slot.request, slot.schema, window, cx);
        self.refresh_response_editor(window, cx);
    }

    pub fn load_request(
        &mut self,
        req: HttpRequestSpec,
        schema: Option<serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let resolved_schema = schema.or_else(|| {
            self.snapshot.as_ref().and_then(|snap| {
                let r = req.open_api_ref.as_ref()?;
                snap.loaded_specs
                    .iter()
                    .find(|s| s.source.id == r.spec_id)
                    .and_then(|s| s.operations.iter().find(|o| o.operation_key == r.operation_key))
                    .and_then(|o| o.request_json_schema.clone())
            })
        });
        self.selected_op_key = req.open_api_ref.as_ref().map(|r| r.operation_key.clone());
        self.selected_schema = resolved_schema;
        self.req_name_input
            .update(cx, |s, cx| s.set_value(&req.name, window, cx));
        self.req_folder_input
            .update(cx, |s, cx| s.set_value(&req.folder, window, cx));
        self.url_input
            .update(cx, |s, cx| s.set_value(&req.url, window, cx));
        let timeout_str = req
            .timeout_ms
            .map(|ms| ms.to_string())
            .unwrap_or_default();
        self.timeout_input
            .update(cx, |s, cx| s.set_value(timeout_str, window, cx));
        let body_lang = workbench::body_type_language(&req.body_type);
        self.body_editor.update(cx, |s, cx| {
            if s.language_name().as_ref() != body_lang {
                s.set_highlighter(body_lang, cx);
            }
            s.set_value(&req.body, window, cx);
        });
        self.graphql_vars_editor
            .update(cx, |s, cx| s.set_value(&req.graphql_variables, window, cx));

        self.path_param_rows = Self::build_kv_rows(&req.path_params, window, cx);
        self.query_param_rows = Self::build_kv_rows(&req.query_params, window, cx);
        self.header_rows = Self::build_kv_rows(&req.headers, window, cx);
        self.form_field_rows = Self::build_kv_rows(&req.form_fields, window, cx);
        self.multipart_field_rows = Self::build_kv_rows(&req.multipart_fields, window, cx);
        self.extract_rows = req
            .extract
            .iter()
            .map(|r| ExtractInputRow {
                variable: make_input(window, cx, "variable", &r.variable),
                json_pointer: make_input(window, cx, "/id", &r.json_pointer),
                enabled: r.enabled,
            })
            .collect();
        self.assert_rows = req
            .assertions
            .iter()
            .map(|a| AssertInputRow {
                kind: a.kind.clone(),
                target: make_input(window, cx, "target", &a.target),
                expected: make_input(window, cx, "expected", &a.expected),
                enabled: a.enabled,
            })
            .collect();

        if !self.editing_default_auth {
            self.set_auth_fields(&req.auth, window, cx);
        }
        let is_json = req.body_type == BodyType::Json;
        self.selected_request = req;
        self.sync_lsp_context();
        json_lsp::refresh_body_diagnostics(
            &self.body_editor,
            self.selected_schema.as_ref(),
            is_json,
            cx,
        );
        if self.req_tab == RequestTab::Code {
            self.refresh_code_preview(window, cx);
        }
        cx.notify();
    }

    fn build_kv_rows(
        rows: &[KeyValueRow],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<KvInputRow> {
        rows.iter()
            .map(|r| KvInputRow {
                key: make_input(window, cx, "key", &r.key),
                value: make_input(window, cx, "value", &r.value),
                enabled: r.enabled,
            })
            .collect()
    }

    pub fn set_auth_fields(&mut self, cfg: &AuthConfig, window: &mut Window, cx: &mut Context<Self>) {
        self.auth_fields.mode = AuthMode::from_config(cfg);
        match cfg {
            AuthConfig::Bearer { token } => {
                self.auth_fields.token.update(cx, |s, cx| s.set_value(token, window, cx));
            }
            AuthConfig::Basic { username, password } => {
                self.auth_fields.username.update(cx, |s, cx| s.set_value(username, window, cx));
                self.auth_fields.password.update(cx, |s, cx| s.set_value(password, window, cx));
            }
            AuthConfig::ApiKey {
                header_name,
                value,
                in_query,
            } => {
                self.auth_fields.api_key_name.update(cx, |s, cx| s.set_value(header_name, window, cx));
                self.auth_fields.api_key_value.update(cx, |s, cx| s.set_value(value, window, cx));
                self.auth_fields.api_key_in_query = in_query.unwrap_or(false);
            }
            AuthConfig::OAuth2ClientCredentials {
                token_url,
                client_id,
                client_secret,
                scope,
            } => {
                self.auth_fields.oauth_token_url.update(cx, |s, cx| s.set_value(token_url, window, cx));
                self.auth_fields.oauth_client_id.update(cx, |s, cx| s.set_value(client_id, window, cx));
                self.auth_fields.oauth_client_secret.update(cx, |s, cx| s.set_value(client_secret, window, cx));
                self.auth_fields.oauth_scope.update(cx, |s, cx| s.set_value(scope, window, cx));
            }
            AuthConfig::OAuth2Pkce {
                auth_url,
                token_url,
                client_id,
                scope,
                redirect_port,
            } => {
                self.auth_fields.oauth_auth_url.update(cx, |s, cx| s.set_value(auth_url, window, cx));
                self.auth_fields.oauth_token_url.update(cx, |s, cx| s.set_value(token_url, window, cx));
                self.auth_fields.oauth_client_id.update(cx, |s, cx| s.set_value(client_id, window, cx));
                self.auth_fields.oauth_scope.update(cx, |s, cx| s.set_value(scope, window, cx));
                let port = redirect_port.unwrap_or(8400).to_string();
                self.auth_fields.oauth_redirect_port.update(cx, |s, cx| s.set_value(port, window, cx));
            }
            AuthConfig::AzCli { scope } => {
                self.auth_fields.az_scope.update(cx, |s, cx| s.set_value(scope, window, cx));
            }
            AuthConfig::Inherit | AuthConfig::None => {}
        }
    }

    pub fn collect_auth_config(&self, cx: &App) -> AuthConfig {
        let f = &self.auth_fields;
        match f.mode {
            AuthMode::Inherit => AuthConfig::Inherit,
            AuthMode::None => AuthConfig::None,
            AuthMode::Bearer => AuthConfig::Bearer {
                token: f.token.read(cx).value().to_string(),
            },
            AuthMode::Basic => AuthConfig::Basic {
                username: f.username.read(cx).value().to_string(),
                password: f.password.read(cx).value().to_string(),
            },
            AuthMode::ApiKey => AuthConfig::ApiKey {
                header_name: f.api_key_name.read(cx).value().to_string(),
                value: f.api_key_value.read(cx).value().to_string(),
                in_query: Some(f.api_key_in_query),
            },
            AuthMode::OAuth2ClientCredentials => AuthConfig::OAuth2ClientCredentials {
                token_url: f.oauth_token_url.read(cx).value().to_string(),
                client_id: f.oauth_client_id.read(cx).value().to_string(),
                client_secret: f.oauth_client_secret.read(cx).value().to_string(),
                scope: f.oauth_scope.read(cx).value().to_string(),
            },
            AuthMode::OAuth2Pkce => AuthConfig::OAuth2Pkce {
                auth_url: f.oauth_auth_url.read(cx).value().to_string(),
                token_url: f.oauth_token_url.read(cx).value().to_string(),
                client_id: f.oauth_client_id.read(cx).value().to_string(),
                scope: f.oauth_scope.read(cx).value().to_string(),
                redirect_port: f.oauth_redirect_port.read(cx).value().trim().parse::<u16>().ok(),
            },
            AuthMode::AzCli => AuthConfig::AzCli {
                scope: f.az_scope.read(cx).value().to_string(),
            },
        }
    }

    pub fn collect_request(&self, cx: &App) -> HttpRequestSpec {
        let collect_kv = |rows: &[KvInputRow]| -> Vec<KeyValueRow> {
            rows.iter()
                .map(|r| KeyValueRow {
                    key: r.key.read(cx).value().to_string(),
                    value: r.value.read(cx).value().to_string(),
                    enabled: r.enabled,
                    description: None,
                })
                .filter(|r| !r.key.trim().is_empty() || !r.value.trim().is_empty())
                .collect()
        };
        let mut req = self.selected_request.clone();
        req.name = self.req_name_input.read(cx).value().to_string();
        req.folder = self.req_folder_input.read(cx).value().to_string();
        req.url = self.url_input.read(cx).value().to_string();
        req.timeout_ms = self
            .timeout_input
            .read(cx)
            .value()
            .trim()
            .parse::<u64>()
            .ok();
        req.body = self.body_editor.read(cx).value().to_string();
        req.graphql_variables = self.graphql_vars_editor.read(cx).value().to_string();
        req.path_params = collect_kv(&self.path_param_rows);
        req.query_params = collect_kv(&self.query_param_rows);
        req.headers = collect_kv(&self.header_rows);
        req.form_fields = collect_kv(&self.form_field_rows);
        req.multipart_fields = collect_kv(&self.multipart_field_rows);
        req.extract = self
            .extract_rows
            .iter()
            .map(|r| ExtractionRule {
                variable: r.variable.read(cx).value().to_string(),
                json_pointer: r.json_pointer.read(cx).value().to_string(),
                enabled: r.enabled,
            })
            .filter(|r| !r.variable.trim().is_empty())
            .collect();
        req.assertions = self
            .assert_rows
            .iter()
            .map(|a| AssertionRule {
                kind: a.kind.clone(),
                target: a.target.read(cx).value().to_string(),
                expected: a.expected.read(cx).value().to_string(),
                enabled: a.enabled,
            })
            .collect();
        if !self.editing_default_auth {
            req.auth = self.collect_auth_config(cx);
        }
        req
    }

    pub fn sync_env_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let env = self
            .snapshot
            .as_ref()
            .and_then(|s| s.environments.iter().find(|e| e.name == self.editing_env_name));
        self.env_var_rows = match env {
            Some(env) => env
                .variables
                .iter()
                .map(|(k, v)| {
                    let is_secret = env.secret_keys.contains(k);
                    let val_input = cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder("value")
                            .default_value(v.clone())
                            .masked(is_secret)
                    });
                    EnvVarRow {
                        key: make_input(window, cx, "KEY", k),
                        value: val_input,
                        is_secret,
                        revealed: false,
                    }
                })
                .collect(),
            None => Vec::new(),
        };
    }

    pub fn save_active_env(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root_dir();
        if root.is_empty() {
            return;
        }
        let mut variables = BTreeMap::new();
        let mut secret_keys = Vec::new();
        for row in &self.env_var_rows {
            let k = row.key.read(cx).value().trim().to_string();
            if k.is_empty() {
                continue;
            }
            let v = row.value.read(cx).value().to_string();
            variables.insert(k.clone(), v);
            if row.is_secret {
                secret_keys.push(k);
            }
        }
        let env = EnvironmentData {
            name: self.editing_env_name.clone(),
            variables,
            secret_keys,
        };
        self.spawn_core(
            window,
            cx,
            requestie_core::save_environment(root, env),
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

    fn switch_environment(&mut self, env_name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = &self.snapshot else { return };
        let root = snap.root_dir.clone();
        let accept = snap.accept_invalid_certs;
        let auth = snap.default_auth.clone();
        self.editing_env_name = env_name.clone();
        self.spawn_core(
            window,
            cx,
            requestie_core::save_workspace_settings(root, env_name, accept, auth),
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

    fn toggle_tls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = &self.snapshot else { return };
        self.spawn_core(
            window,
            cx,
            requestie_core::save_workspace_settings(
                snap.root_dir.clone(),
                snap.active_environment.clone(),
                !snap.accept_invalid_certs,
                snap.default_auth.clone(),
            ),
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

    pub fn browse_path(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        files: bool,
        directories: bool,
        prompt: &'static str,
        on_pick: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files,
            directories,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        let window_handle = window.window_handle();
        let view = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                if let Ok(Ok(Some(paths))) = rx.await
                    && let Some(path) = paths.into_iter().next()
                {
                    let path_str = path.to_string_lossy().to_string();
                    let _ = window_handle.update(cx, |_, window, cx| {
                        let _ = view.update(cx, |this, cx| on_pick(this, path_str, window, cx));
                    });
                }
            })
            .detach();
    }

    pub fn reload_specs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root_dir();
        if root.is_empty() {
            return;
        }
        self.spawn_core(
            window,
            cx,
            requestie_core::reload_openapi_specs(root),
            |this, res, window, cx| match res {
                Ok(snap) => this.apply_snapshot(snap, window, cx),
                Err(err) => {
                    this.error_banner = Some(err.into());
                    cx.notify();
                }
            },
        );
    }

    pub fn toggle_theme(&self, cx: &mut Context<Self>) {
        let next = if cx.theme().mode.is_dark() {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        Theme::change(next, None, cx);
        cx.notify();
    }

    fn workspace_display_name(&self) -> String {
        if let Some(snap) = &self.snapshot {
            if !snap.name.trim().is_empty() {
                return snap.name.clone();
            }
            if let Some(base) = std::path::Path::new(&snap.root_dir)
                .file_name()
                .and_then(|s| s.to_str())
            {
                return base.to_string();
            }
        }
        "Workspace".to_string()
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> TitleBar {
        let ws_name = self.workspace_display_name();
        let active_env = self
            .snapshot
            .as_ref()
            .map(|s| s.active_environment.clone())
            .unwrap_or_else(|| "default".to_string());
        let envs: Vec<String> = self
            .snapshot
            .as_ref()
            .map(|s| s.environments.iter().map(|e| e.name.clone()).collect())
            .unwrap_or_default();
        let view = cx.entity().downgrade();

        let left_cluster = h_flex()
            .gap_1()
            .items_center()
            .child(
                Button::new("toggle-sidebar")
                    .xsmall()
                    .ghost()
                    .icon(IconName::PanelLeft)
                    .tooltip("Toggle Sidebar (⌘B)")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_sidebar = !this.show_sidebar;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("workspace-picker")
                    .xsmall()
                    .ghost()
                    .icon(IconName::FolderOpen)
                    .label(ws_name)
                    .tooltip("Open Workspace… (⌘O)")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browse_workspace(window, cx);
                    })),
            );

        let right_cluster = h_flex().pr_3().items_center().child(
            Button::new("env-dd")
                .small()
                .ghost()
                .dropdown_caret(true)
                .label(format!("Env: {active_env}"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                    for env_name in &envs {
                        let is_active = env_name == &active_env;
                        let target = env_name.clone();
                        let view = view.clone();
                        menu = menu.item(
                            PopupMenuItem::new(env_name.clone())
                                .checked(is_active)
                                .on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.switch_environment(target.clone(), window, cx);
                                    });
                                }),
                        );
                    }
                    let view_env = view.clone();
                    let view_imp = view.clone();
                    menu.separator()
                        .item(PopupMenuItem::new("Edit Variables & Secrets…").on_click(
                            move |_, window, cx| {
                                let _ = view_env.update(cx, |this, cx| {
                                    this.show_env_drawer = true;
                                    this.show_import_drawer = false;
                                    this.sync_env_rows(window, cx);
                                    cx.notify();
                                });
                            },
                        ))
                        .item(PopupMenuItem::new("Import OpenAPI / Collection…").on_click(
                            move |_, _, cx| {
                                let _ = view_imp.update(cx, |this, cx| {
                                    this.show_import_drawer = true;
                                    this.show_env_drawer = false;
                                    cx.notify();
                                });
                            },
                        ))
                }),
        );

        TitleBar::new()
            .child(left_cluster)
            .child(div().flex_1())
            .child(right_cluster)
    }
}

impl Render for RequestieApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let title_bar = self.render_title_bar(cx);
        let palette_panel = if self.show_palette {
            Some(self.render_palette(cx))
        } else {
            None
        };
        let env_drawer = if self.show_env_drawer {
            Some(self.render_env_drawer(cx))
        } else {
            None
        };
        let import_drawer = if self.show_import_drawer {
            Some(self.render_import_drawer(cx))
        } else {
            None
        };
        let err_bar = self.error_banner.clone().map(|msg| {
            h_flex()
                .px_4()
                .py_1p5()
                .gap_2()
                .items_center()
                .bg(theme.danger.opacity(0.12))
                .border_b_1()
                .border_color(theme.danger)
                .child(div().flex_1().text_xs().text_color(theme.danger).child(msg))
                .child(
                    Button::new("dismiss-err")
                        .xsmall()
                        .ghost()
                        .icon(IconName::Close)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.error_banner = None;
                            cx.notify();
                        })),
                )
        });

        let workbench = self.render_workbench(cx);
        let main_body = if self.show_sidebar {
            let sidebar = self.render_sidebar(cx);
            h_resizable("main-split")
                .child(resizable_panel().size(px(250.)).child(sidebar))
                .child(resizable_panel().child(workbench))
                .into_any_element()
        } else {
            workbench
        };

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_action(cx.listener(|this, _: &SendRequest, window, cx| {
                this.send_current_request(window, cx);
            }))
            .on_action(cx.listener(|this, _: &SaveRequest, window, cx| {
                this.save_current_request(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewRequest, window, cx| {
                this.open_new_blank_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenWorkspace, window, cx| {
                this.browse_workspace(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ImportSpecOrCollection, _, cx| {
                this.show_import_drawer = true;
                this.show_env_drawer = false;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ExportWorkspaceHttp, _, cx| {
                this.export_http_workspace(cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close_tab(this.active_tab_ix, window, cx);
            }))
            .on_action(cx.listener(|this, _: &TogglePalette, window, cx| {
                this.toggle_palette(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.show_sidebar = !this.show_sidebar;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleEnvDrawer, window, cx| {
                this.show_env_drawer = !this.show_env_drawer;
                if this.show_env_drawer {
                    this.show_import_drawer = false;
                    this.sync_env_rows(window, cx);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &RunSavedCollection, window, cx| {
                this.run_collection_flow(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ReloadSpecs, window, cx| {
                this.reload_specs(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleTls, window, cx| {
                this.toggle_tls(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, _, cx| {
                this.toggle_theme(cx);
            }))
            .on_action(cx.listener(|_, _: &ShowAbout, window, cx| {
                let rx = window.prompt(
                    PromptLevel::Info,
                    concat!("Requestie ", env!("CARGO_PKG_VERSION")),
                    Some("Native macOS API Client & OpenAPI Workbench"),
                    &["OK"],
                    cx,
                );
                window
                    .spawn(cx, async move |_| {
                        let _ = rx.await;
                    })
                    .detach();
            }))
            .on_action(cx.listener(|_, _: &QuitApp, _, cx| {
                cx.quit();
            }))
            .child(title_bar)
            .children(palette_panel)
            .children(err_bar)
            .children(env_drawer)
            .children(import_drawer)
            .child(div().flex_1().min_h_0().child(main_body))
    }
}
