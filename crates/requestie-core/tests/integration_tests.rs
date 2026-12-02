use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use uuid::Uuid;

use requestie_core::models::*;
use requestie_core::openapi::{dereference_schema, parse_openapi_doc, synthesize_sample};
use requestie_core::{
    clear_history, diff_texts, execute_request, export_http_file, extract_schema_completions,
    generate_code, import_bruno_collection, import_curl_request, import_postman_collection,
    interp::interpolate, load_history, load_workspace, parse_curl_command, run_collection,
    save_environment, save_request, validate_json_body, CodegenLang, DiffKind,
};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("requestie-test-{label}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn ipc_contract_serialization_matches_typescript() {
    let cases = vec![
        (AuthConfig::Inherit, json!({"type": "inherit"})),
        (AuthConfig::None, json!({"type": "none"})),
        (
            AuthConfig::Bearer {
                token: "tok".into(),
            },
            json!({"type": "bearer", "token": "tok"}),
        ),
        (
            AuthConfig::Basic {
                username: "u".into(),
                password: "p".into(),
            },
            json!({"type": "basic", "username": "u", "password": "p"}),
        ),
        (
            AuthConfig::ApiKey {
                header_name: "X-Key".into(),
                value: "secret".into(),
                in_query: Some(true),
            },
            json!({"type": "api_key", "headerName": "X-Key", "value": "secret", "inQuery": true}),
        ),
        (
            AuthConfig::OAuth2ClientCredentials {
                token_url: "https://auth/token".into(),
                client_id: "cid".into(),
                client_secret: "csec".into(),
                scope: "read".into(),
            },
            json!({
                "type": "oauth2_client_credentials",
                "tokenUrl": "https://auth/token",
                "clientId": "cid",
                "clientSecret": "csec",
                "scope": "read"
            }),
        ),
        (
            AuthConfig::OAuth2Pkce {
                auth_url: "https://auth/authorize".into(),
                token_url: "https://auth/token".into(),
                client_id: "cid".into(),
                scope: "openid".into(),
                redirect_port: Some(8400),
            },
            json!({
                "type": "oauth2_pkce",
                "authUrl": "https://auth/authorize",
                "tokenUrl": "https://auth/token",
                "clientId": "cid",
                "scope": "openid",
                "redirectPort": 8400
            }),
        ),
        (
            AuthConfig::AzCli {
                scope: "api://inventory/.default".into(),
            },
            json!({"type": "az_cli", "scope": "api://inventory/.default"}),
        ),
    ];

    for (variant, expected) in cases {
        let actual = serde_json::to_value(&variant).unwrap();
        assert_eq!(actual, expected);
        let roundtrip: AuthConfig = serde_json::from_value(actual).unwrap();
        assert_eq!(roundtrip, variant);
    }

    let req = HttpRequestSpec {
        id: "r1".into(),
        name: "Test".into(),
        folder: "Devices".into(),
        method: "POST".into(),
        url: "{{host}}/v2/test".into(),
        path_params: vec![],
        query_params: vec![],
        headers: vec![KeyValueRow {
            key: "Accept".into(),
            value: "application/json".into(),
            enabled: true,
            description: None,
        }],
        body_type: BodyType::FormUrlencoded,
        body: "a=1".into(),
        auth: AuthConfig::Inherit,
        extract: vec![ExtractionRule {
            variable: "id".into(),
            json_pointer: "/id".into(),
            enabled: true,
        }],
        assertions: vec![AssertionRule {
            kind: AssertionKind::JsonPointerEq,
            target: "/status".into(),
            expected: "ok".into(),
            enabled: true,
        }],
        open_api_ref: Some(OpenApiRef {
            spec_id: "spec-1".into(),
            operation_key: "POST /v2/test".into(),
        }),
        ..Default::default()
    };

    let req_val = serde_json::to_value(&req).unwrap();
    assert!(req_val.get("pathParams").is_some());
    assert!(req_val.get("queryParams").is_some());
    assert!(req_val.get("bodyType").is_some());
    assert_eq!(req_val["bodyType"], "form_urlencoded");
    assert!(req_val.get("openApiRef").is_some());
    assert_eq!(req_val["openApiRef"]["specId"], "spec-1");
    assert_eq!(req_val["openApiRef"]["operationKey"], "POST /v2/test");
    assert_eq!(req_val["extract"][0]["jsonPointer"], "/id");
    assert_eq!(req_val["assertions"][0]["kind"], "json_pointer_eq");
}

#[tokio::test]
async fn secrets_separation_and_roundtrip() {
    let dir = temp_dir("secrets");
    let root = dir.to_string_lossy().to_string();

    let mut vars = BTreeMap::new();
    vars.insert("host".into(), "https://dev.example.com".into());
    vars.insert("apiToken".into(), "super-secret-token-123".into());

    let env = EnvironmentData {
        name: "dev".into(),
        variables: vars,
        secret_keys: vec!["apiToken".into()],
    };

    let snap = save_environment(root.clone(), env).await.unwrap();
    let loaded_dev = snap.environments.iter().find(|e| e.name == "dev").unwrap();
    assert_eq!(
        loaded_dev.variables.get("apiToken").map(String::as_str),
        Some("super-secret-token-123")
    );

    // Check raw environments/dev.json has blanked secret
    let env_raw: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("environments/dev.json")).unwrap())
            .unwrap();
    assert_eq!(env_raw["variables"]["apiToken"], "");
    assert_eq!(env_raw["variables"]["host"], "https://dev.example.com");

    // Check .secrets.json has the secret
    let secrets_raw: Value =
        serde_json::from_str(&fs::read_to_string(dir.join(".secrets.json")).unwrap()).unwrap();
    assert_eq!(secrets_raw["dev"]["apiToken"], "super-secret-token-123");

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn openapi_demo_workspace_parses_refs_samples_and_x_requestie() {
    let demo_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/demo-workspace")
        .canonicalize()
        .unwrap();
    let snap = load_workspace(Some(demo_dir.to_string_lossy().to_string()))
        .await
        .unwrap();

    assert_eq!(snap.name, "Demo Workspace");
    assert_eq!(snap.environments.len(), 2);
    assert_eq!(snap.saved_requests.len(), 3);
    assert_eq!(snap.loaded_specs.len(), 2);

    let public_spec = snap
        .loaded_specs
        .iter()
        .find(|s| s.source.id == "public-posts")
        .unwrap();
    assert!(
        public_spec.load_error.is_none(),
        "load_error: {:?}",
        public_spec.load_error
    );
    assert_eq!(public_spec.operations.len(), 4);

    let create_post = public_spec
        .operations
        .iter()
        .find(|op| op.operation_key == "POST /posts")
        .unwrap();
    assert_eq!(create_post.default_request.url, "{{publicApiUrl}}/posts");
    assert_eq!(create_post.default_request.extract.len(), 1);
    assert_eq!(create_post.default_request.extract[0].variable, "lastPostId");
    assert_eq!(create_post.default_request.assertions.len(), 1);
    assert_eq!(
        create_post.default_request.assertions[0].kind,
        AssertionKind::StatusEq
    );
    assert_eq!(create_post.default_request.assertions[0].expected, "201");

    let body_json: Value = serde_json::from_str(&create_post.default_request.body).unwrap();
    assert_eq!(body_json["title"], "Hello from Requestie");
    assert_eq!(body_json["body"], "Sent from a native macOS API client.");
    assert_eq!(body_json["userId"], 1);

    let schema = create_post.request_json_schema.as_ref().unwrap();
    // $ref #/components/schemas/NewPost should be dereferenced
    assert_eq!(schema["properties"]["title"]["type"], "string");
    assert!(schema["required"]
        .as_array()
        .unwrap()
        .contains(&json!("userId")));

    let registry_spec = snap
        .loaded_specs
        .iter()
        .find(|s| s.source.id == "local-registry")
        .unwrap();
    assert!(
        registry_spec.load_error.is_none(),
        "load_error: {:?}",
        registry_spec.load_error
    );
    assert!(registry_spec
        .operations
        .iter()
        .any(|op| op.operation_key == "GET /subjects"));
}

#[test]
fn openapi_cycle_guard_handles_recursive_refs() {
    let doc = json!({
        "openapi": "3.0.3",
        "info": {"title": "Recursive", "version": "1.0"},
        "components": {
            "schemas": {
                "Node": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string"},
                        "next": {"$ref": "#/components/schemas/Node"}
                    }
                }
            }
        },
        "paths": {
            "/nodes": {
                "post": {
                    "requestBody": {
                        "content": {
                            "application/json": {
                                "schema": {"$ref": "#/components/schemas/Node"}
                            }
                        }
                    }
                }
            }
        }
    });

    let source = OpenApiSource {
        id: "rec".into(),
        name: "Recursive".into(),
        location: "rec.json".into(),
        default_base_url: None,
    };
    let parsed = parse_openapi_doc(&source, &doc).unwrap();
    assert_eq!(parsed.operations.len(), 1);

    let deref = dereference_schema(&doc, &doc["components"]["schemas"]["Node"], 0);
    assert!(deref.is_object());
    let sample = synthesize_sample(&doc, &doc["components"]["schemas"]["Node"], 0);
    assert_eq!(sample["name"], "string");
}

#[tokio::test]
async fn bruno_importer_parses_collection_envs_auth_and_tests() {
    let bruno_dir = temp_dir("bruno-src");
    let ws_dir = temp_dir("bruno-ws");

    fs::write(bruno_dir.join("bruno.json"), r#"{"name": "Grid Bruno"}"#).unwrap();
    fs::write(
        bruno_dir.join("collection.bru"),
        r#"
auth:oauth2 {
  grant_type: authorization_code
  authorization_url: https://auth.example.com/authorize
  access_token_url: https://auth.example.com/token
  client_id: bruno-cli
  scope: openid grid.read
}
"#,
    )
    .unwrap();

    fs::create_dir_all(bruno_dir.join("environments")).unwrap();
    fs::write(
        bruno_dir.join("environments/staging.bru"),
        r#"
vars {
  host: https://staging.example.com
  apiKey: secret-123
}
vars:secret [
  apiKey
]
"#,
    )
    .unwrap();

    fs::create_dir_all(bruno_dir.join("devices")).unwrap();
    fs::write(
        bruno_dir.join("devices/onboard.bru"),
        r#"
meta {
  name: Onboard Device
  type: http
  seq: 1
}

post {
  url: {{host}}/v2/devices
  body: json
  auth: inherit
}

headers {
  X-Correlation: {{$uuid}}
}

body:json {
  {
    "serial": "DEV-1",
    "nested": {
      "kw": 100
    }
  }
}

tests {
  test("created", function() {
    expect(res.status).to.equal(201);
  });
}
"#,
    )
    .unwrap();

    let snap = import_bruno_collection(
        ws_dir.to_string_lossy().to_string(),
        bruno_dir.to_string_lossy().to_string(),
    )
    .await
    .unwrap();

    assert_eq!(snap.name, "Grid Bruno");
    assert!(matches!(snap.default_auth, AuthConfig::OAuth2Pkce { .. }));

    let staging = snap.environments.iter().find(|e| e.name == "staging").unwrap();
    assert_eq!(
        staging.variables.get("host").map(String::as_str),
        Some("https://staging.example.com")
    );
    assert!(staging.secret_keys.contains(&"apiKey".to_string()));
    assert_eq!(staging.variables.get("apiKey").map(String::as_str), Some("secret-123"));

    assert_eq!(snap.saved_requests.len(), 1);
    let req = &snap.saved_requests[0];
    assert_eq!(req.name, "Onboard Device");
    assert_eq!(req.folder, "devices");
    assert_eq!(req.method, "POST");
    assert_eq!(req.body_type, BodyType::Json);
    assert!(req.body.contains("\"kw\": 100"));
    assert_eq!(req.assertions.len(), 1);
    assert_eq!(req.assertions[0].kind, AssertionKind::StatusEq);
    assert_eq!(req.assertions[0].expected, "201");

    let _ = fs::remove_dir_all(&bruno_dir);
    let _ = fs::remove_dir_all(&ws_dir);
}

#[tokio::test]
async fn postman_v21_importer_handles_nested_folders_and_secret_env() {
    let src_dir = temp_dir("pm-src");
    let ws_dir = temp_dir("pm-ws");

    let col_path = src_dir.join("grid.postman_collection.json");
    let env_path = src_dir.join("prod.postman_environment.json");

    fs::write(
        &col_path,
        serde_json::to_string_pretty(&json!({
            "info": {
                "name": "Postman Grid",
                "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
            },
            "item": [
                {
                    "name": "Pools",
                    "item": [
                        {
                            "name": "Get Pool",
                            "request": {
                                "method": "GET",
                                "header": [{"key": "Accept", "value": "application/json"}],
                                "url": {
                                    "raw": "{{host}}/v2/pools/:poolId?tier=standard",
                                    "variable": [{"key": "poolId", "value": "pool-1"}],
                                    "query": [{"key": "tier", "value": "standard"}]
                                },
                                "auth": {
                                    "type": "bearer",
                                    "bearer": [{"key": "token", "value": "{{apiToken}}"}]
                                }
                            }
                        }
                    ]
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    fs::write(
        &env_path,
        serde_json::to_string_pretty(&json!({
            "name": "prod",
            "values": [
                {"key": "host", "value": "https://prod.example.com", "type": "default", "enabled": true},
                {"key": "apiToken", "value": "pm-secret-999", "type": "secret", "enabled": true}
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let snap = import_postman_collection(
        ws_dir.to_string_lossy().to_string(),
        col_path.to_string_lossy().to_string(),
        Some(env_path.to_string_lossy().to_string()),
    )
    .await
    .unwrap();

    assert_eq!(snap.name, "Postman Grid");
    assert_eq!(snap.saved_requests.len(), 1);
    let req = &snap.saved_requests[0];
    assert_eq!(req.folder, "Pools");
    assert_eq!(req.url, "{{host}}/v2/pools/:poolId");
    assert_eq!(req.path_params.len(), 1);
    assert_eq!(req.query_params.len(), 1);
    assert_eq!(
        req.auth,
        AuthConfig::Bearer {
            token: "{{apiToken}}".into()
        }
    );

    let prod = snap.environments.iter().find(|e| e.name == "prod").unwrap();
    assert_eq!(prod.secret_keys, vec!["apiToken".to_string()]);
    assert_eq!(
        prod.variables.get("apiToken").map(String::as_str),
        Some("pm-secret-999")
    );

    let raw_secrets: Value =
        serde_json::from_str(&fs::read_to_string(ws_dir.join(".secrets.json")).unwrap()).unwrap();
    assert_eq!(raw_secrets["prod"]["apiToken"], "pm-secret-999");

    let _ = fs::remove_dir_all(&src_dir);
    let _ = fs::remove_dir_all(&ws_dir);
}

#[tokio::test]
async fn execute_request_oauth2_cc_extracts_and_asserts_against_mock_server() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let server_handle = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap();
            let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
            let first_line = req_text.lines().next().unwrap_or("");

            let (status_line, extra_headers, body) = if first_line.starts_with("POST /oauth/token") {
                assert!(req_text.contains("grant_type=client_credentials"));
                (
                    "HTTP/1.1 200 OK",
                    "Content-Type: application/json\r\n",
                    r#"{"access_token":"mock-cc-token","expires_in":3600}"#,
                )
            } else if first_line.starts_with("POST /v2/org-west/devices?dryRun=false") {
                assert!(
                    req_text
                        .to_ascii_lowercase()
                        .contains("authorization: bearer mock-cc-token"),
                    "missing bearer header in:\n{req_text}"
                );
                assert!(req_text.contains("INV-100"));
                (
                    "HTTP/1.1 201 Created",
                    "Content-Type: application/json\r\nX-Trace-Id: trace-abc\r\n",
                    r#"{"deviceId":"dev-777","status":"pending_validation"}"#,
                )
            } else {
                ("HTTP/1.1 404 Not Found", "", r#"{"error":"not found"}"#)
            };

            let resp = format!(
                "{status_line}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
        }
    });

    let ws_dir = temp_dir("mock-exec");
    let root = ws_dir.to_string_lossy().to_string();

    let mut vars = BTreeMap::new();
    vars.insert("host".into(), format!("http://127.0.0.1:{port}"));
    vars.insert("owner".into(), "org-west".into());
    save_environment(
        root.clone(),
        EnvironmentData {
            name: "local".into(),
            variables: vars,
            secret_keys: vec![],
        },
    )
    .await
    .unwrap();

    let req = HttpRequestSpec {
        id: "exec-1".into(),
        name: "Create Device".into(),
        folder: "Devices".into(),
        method: "POST".into(),
        url: "{{host}}/v2/{owner}/devices".into(),
        path_params: vec![KeyValueRow {
            key: "owner".into(),
            value: "{{owner}}".into(),
            enabled: true,
            description: None,
        }],
        query_params: vec![KeyValueRow {
            key: "dryRun".into(),
            value: "false".into(),
            enabled: true,
            description: None,
        }],
        headers: vec![],
        body_type: BodyType::Json,
        body: r#"{"serial":"INV-100","corr":"{{$uuid}}"}"#.into(),
        auth: AuthConfig::OAuth2ClientCredentials {
            token_url: format!("http://127.0.0.1:{port}/oauth/token"),
            client_id: "demo-cid".into(),
            client_secret: "demo-sec".into(),
            scope: "grid.write".into(),
        },
        extract: vec![ExtractionRule {
            variable: "createdDeviceId".into(),
            json_pointer: "/deviceId".into(),
            enabled: true,
        }],
        assertions: vec![
            AssertionRule {
                kind: AssertionKind::StatusEq,
                target: String::new(),
                expected: "201".into(),
                enabled: true,
            },
            AssertionRule {
                kind: AssertionKind::JsonPointerEq,
                target: "/status".into(),
                expected: "pending_validation".into(),
                enabled: true,
            },
            AssertionRule {
                kind: AssertionKind::BodyContains,
                target: String::new(),
                expected: "dev-777".into(),
                enabled: true,
            },
            AssertionRule {
                kind: AssertionKind::HeaderExists,
                target: "x-trace-id".into(),
                expected: String::new(),
                enabled: true,
            },
        ],
        open_api_ref: None,
        ..Default::default()
    };

    save_request(root.clone(), req.clone()).await.unwrap();
    let resp = execute_request(root.clone(), req, None).await.unwrap();
    server_handle.await.unwrap();

    assert!(resp.ok, "expected ok, assertions: {:?}", resp.assertions);
    assert_eq!(resp.status, 201);
    assert!(resp.is_json);
    assert!(resp.assertions.iter().all(|a| a.passed));
    assert_eq!(
        resp.extracted_vars.get("createdDeviceId").map(String::as_str),
        Some("dev-777")
    );

    // Verify extracted variable was persisted to active environment
    let reloaded = load_workspace(Some(root)).await.unwrap();
    let local = reloaded
        .environments
        .iter()
        .find(|e| e.name == "local")
        .unwrap();
    assert_eq!(
        local.variables.get("createdDeviceId").map(String::as_str),
        Some("dev-777")
    );

    let _ = fs::remove_dir_all(&ws_dir);
}

#[test]
fn validate_json_body_catches_syntax_and_schema_errors() {
    let syntax_issues = validate_json_body("{\n  \"name\": \n}", None);
    assert_eq!(syntax_issues.len(), 1);
    assert!(syntax_issues[0].is_error);
    assert_eq!(syntax_issues[0].path, "$");
    assert!(syntax_issues[0].message.contains("JSON syntax error"));

    let schema = json!({
        "type": "object",
        "required": ["name", "role", "age"],
        "additionalProperties": false,
        "properties": {
            "name": { "type": "string", "minLength": 3, "description": "Display name" },
            "role": { "type": "string", "enum": ["admin", "viewer"], "default": "viewer" },
            "age": { "type": "integer", "minimum": 18, "maximum": 120 }
        }
    });

    let body = r#"{
  "name": "ab",
  "role": "guest",
  "age": "not-an-int",
  "extra": true
}"#;
    let issues = validate_json_body(body, Some(&schema));
    let messages: Vec<&str> = issues.iter().map(|i| i.message.as_str()).collect();
    assert!(
        messages.iter().any(|m| m.contains("minLength 3")),
        "missing minLength issue in {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("enum")),
        "missing enum issue in {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("Expected type 'integer'")),
        "missing type issue in {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("Additional property 'extra'")),
        "missing additionalProperties issue in {messages:?}"
    );

    let missing_req = validate_json_body(r#"{"name": "alice"}"#, Some(&schema));
    assert!(missing_req
        .iter()
        .any(|i| i.message.contains("Missing required property 'role'")));
    assert!(missing_req
        .iter()
        .any(|i| i.message.contains("Missing required property 'age'")));

    let valid = validate_json_body(
        r#"{"name": "alice", "role": "admin", "age": 30}"#,
        Some(&schema),
    );
    assert!(valid.is_empty(), "expected valid, got {valid:?}");

    let hints = extract_schema_completions(&schema);
    assert_eq!(hints.len(), 3);
    let role_hint = hints.iter().find(|h| h.name == "role").unwrap();
    assert!(role_hint.required);
    assert_eq!(role_hint.enum_values, vec!["admin", "viewer"]);
    assert_eq!(role_hint.sample_value, "\"viewer\"");
}

#[test]
fn openapi_allof_oneof_responses_and_security_hint() {
    let doc = json!({
        "openapi": "3.0.3",
        "info": {"title": "Composite API", "version": "2.0"},
        "components": {
            "securitySchemes": {
                "bearerAuth": {"type": "http", "scheme": "bearer"}
            },
            "schemas": {
                "Base": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": {"type": "string", "format": "uuid"}
                    }
                },
                "CreatePayload": {
                    "allOf": [
                        {"$ref": "#/components/schemas/Base"},
                        {
                            "type": "object",
                            "required": ["kind"],
                            "properties": {
                                "kind": {"type": "string", "enum": ["solar", "wind"]}
                            }
                        }
                    ]
                },
                "ResponseUnion": {
                    "oneOf": [
                        {"type": "object", "properties": {"ok": {"type": "boolean"}}},
                        {"type": "object", "properties": {"err": {"type": "string"}}}
                    ]
                }
            }
        },
        "security": [{"bearerAuth": []}],
        "paths": {
            "/assets": {
                "post": {
                    "summary": "Create asset",
                    "requestBody": {
                        "content": {
                            "application/json": {
                                "schema": {"$ref": "#/components/schemas/CreatePayload"}
                            }
                        }
                    },
                    "responses": {
                        "201": {
                            "description": "Created",
                            "content": {
                                "application/json": {
                                    "schema": {"$ref": "#/components/schemas/ResponseUnion"}
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    let source = OpenApiSource {
        id: "comp".into(),
        name: "Composite".into(),
        location: "comp.json".into(),
        default_base_url: Some("https://api.example.com".into()),
    };
    let parsed = parse_openapi_doc(&source, &doc).unwrap();
    let op = &parsed.operations[0];
    assert_eq!(op.security_hint.as_deref(), Some("bearer (bearerAuth)"));
    assert!(op.response_schemas.contains_key("201"));

    let req_schema = op.request_json_schema.as_ref().unwrap();
    let req_arr = req_schema["required"].as_array().unwrap();
    assert!(req_arr.contains(&json!("id")));
    assert!(req_arr.contains(&json!("kind")));
    assert!(req_schema["properties"]["id"].is_object());
    assert!(req_schema["properties"]["kind"].is_object());

    let sample_body: Value = serde_json::from_str(&op.default_request.body).unwrap();
    assert_eq!(sample_body["kind"], "solar");
    assert_eq!(sample_body["id"], "00000000-0000-0000-0000-000000000000");

    let union_sample = synthesize_sample(&doc, &doc["components"]["schemas"]["ResponseUnion"], 0);
    assert_eq!(union_sample["ok"], true);
}

#[test]
fn codegen_and_curl_import_and_diff_and_interp() {
    let mut vars = BTreeMap::new();
    vars.insert("host".into(), "https://api.example.com".into());
    vars.insert("token".into(), "tok-abc".into());
    std::env::set_var("REQUESTIE_TEST_ENV_VAR", "env-val-99");

    let rendered = interpolate(
        "email={{$randomEmail}}&str={{$randomString}}&ev={{$env.REQUESTIE_TEST_ENV_VAR}}",
        &vars,
    );
    assert!(rendered.contains("@example.com"));
    assert!(rendered.contains("&ev=env-val-99"));
    assert!(!rendered.contains("{{$randomString}}"));

    let req = HttpRequestSpec {
        id: "cg-1".into(),
        name: "Create User".into(),
        folder: "Users".into(),
        method: "POST".into(),
        url: "{{host}}/v1/users/{org}".into(),
        path_params: vec![KeyValueRow {
            key: "org".into(),
            value: "acme".into(),
            enabled: true,
            description: None,
        }],
        query_params: vec![KeyValueRow {
            key: "active".into(),
            value: "true".into(),
            enabled: true,
            description: None,
        }],
        headers: vec![KeyValueRow {
            key: "X-Trace".into(),
            value: "trace-1".into(),
            enabled: true,
            description: None,
        }],
        body_type: BodyType::Json,
        body: r#"{"name":"Alice"}"#.into(),
        auth: AuthConfig::Bearer {
            token: "{{token}}".into(),
        },
        ..Default::default()
    };

    let curl = generate_code(&req, &vars, &AuthConfig::None, CodegenLang::Curl);
    assert!(curl.contains("curl -X POST 'https://api.example.com/v1/users/acme?active=true'"));
    assert!(curl.contains("Authorization: Bearer tok-abc"));
    assert!(curl.contains("--data-raw '{\"name\":\"Alice\"}'"));

    let py = generate_code(&req, &vars, &AuthConfig::None, CodegenLang::Python);
    assert!(py.contains("import httpx"));
    assert!(py.contains("httpx.request(\"POST\", url"));

    let cs = generate_code(&req, &vars, &AuthConfig::None, CodegenLang::CSharp);
    assert!(cs.contains("using System.Net.Http;"));
    assert!(cs.contains("HttpClient"));
    assert!(cs.contains("SendAsync(request)"));

    let http = generate_code(&req, &vars, &AuthConfig::None, CodegenLang::HttpFile);
    assert!(http.starts_with("### Create User\nPOST https://api.example.com/v1/users/acme?active=true"));
    assert!(http.contains("Authorization: Bearer tok-abc"));

    // Parse curl command back
    let parsed_curl = parse_curl_command(
        r#"curl -X PUT 'https://api.example.com/items?limit=10' \
           -H 'Authorization: Bearer my-jwt' \
           -H 'Content-Type: application/json' \
           --data-raw '{"enabled":true}'"#,
    )
    .unwrap();
    assert_eq!(parsed_curl.method, "PUT");
    assert_eq!(parsed_curl.url, "https://api.example.com/items");
    assert_eq!(parsed_curl.query_params.len(), 1);
    assert_eq!(parsed_curl.query_params[0].key, "limit");
    assert_eq!(parsed_curl.body_type, BodyType::Json);
    assert_eq!(
        parsed_curl.auth,
        AuthConfig::Bearer {
            token: "my-jwt".into()
        }
    );

    let parsed_multipart = parse_curl_command(
        r#"curl -F 'title=hello' -F 'file=@/tmp/doc.txt' https://api.example.com/upload"#,
    )
    .unwrap();
    assert_eq!(parsed_multipart.method, "POST");
    assert_eq!(parsed_multipart.body_type, BodyType::Multipart);
    assert_eq!(parsed_multipart.multipart_fields[1].value, "@file:/tmp/doc.txt");

    // Diff helper
    let diff = diff_texts("a\nb\nc\n", "a\nx\nc\nd\n");
    assert!(diff.iter().any(|l| l.kind == DiffKind::Same && l.text == "a"));
    assert!(diff.iter().any(|l| l.kind == DiffKind::Removed && l.text == "b"));
    assert!(diff.iter().any(|l| l.kind == DiffKind::Added && l.text == "x"));
    assert!(diff.iter().any(|l| l.kind == DiffKind::Added && l.text == "d"));
}

#[tokio::test]
async fn collection_runner_chains_vars_multipart_graphql_and_records_redacted_history() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let server_handle = tokio::spawn(async move {
        for _ in 0..4 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 16384];
            let n = socket.read(&mut buf).await.unwrap();
            let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
            let first_line = req_text.lines().next().unwrap_or("");

            let (status_line, extra_headers, body) = if first_line.starts_with("POST /login") {
                assert!(req_text.contains("grant_type=password"));
                (
                    "HTTP/1.1 200 OK",
                    "Content-Type: application/json\r\nX-Session-Id: sess-999\r\n",
                    r#"{"token":"chained-jwt"}"#,
                )
            } else if first_line.starts_with("POST /graphql") {
                assert!(req_text.contains("\"query\":\"query { me { id } }\""));
                assert!(req_text.contains("\"id\":\"sess-999\""));
                (
                    "HTTP/1.1 200 OK",
                    "Content-Type: application/json\r\nX-Mode: gql\r\n",
                    r#"{"data":{"me":{"id":"user-42"}}}"#,
                )
            } else if first_line.starts_with("POST /upload") {
                assert!(req_text.to_ascii_lowercase().contains("multipart/form-data; boundary="));
                assert!(req_text.contains("filename=\"sample.txt\""));
                assert!(req_text.contains("hello-file-bytes"));
                (
                    "HTTP/1.1 201 Created",
                    "Content-Type: application/json\r\n",
                    r#"{"uploaded":true}"#,
                )
            } else {
                ("HTTP/1.1 404 Not Found", "", r#"{"error":"not found"}"#)
            };

            let resp = format!(
                "{status_line}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
        }
    });

    let ws_dir = temp_dir("collection-chain");
    let root = ws_dir.to_string_lossy().to_string();
    let sample_file = ws_dir.join("sample.txt");
    fs::write(&sample_file, "hello-file-bytes").unwrap();

    let mut vars = BTreeMap::new();
    vars.insert("host".into(), format!("http://127.0.0.1:{port}"));
    vars.insert("apiSecret".into(), "top-secret-xyz".into());
    save_environment(
        root.clone(),
        EnvironmentData {
            name: "local".into(),
            variables: vars,
            secret_keys: vec!["apiSecret".into()],
        },
    )
    .await
    .unwrap();

    let step1 = HttpRequestSpec {
        id: "01-login".into(),
        name: "01 Login".into(),
        folder: "Flow".into(),
        method: "POST".into(),
        url: "{{host}}/login".into(),
        headers: vec![KeyValueRow {
            key: "X-Api-Secret".into(),
            value: "{{apiSecret}}".into(),
            enabled: true,
            description: None,
        }],
        body_type: BodyType::FormUrlencoded,
        form_fields: vec![KeyValueRow {
            key: "grant_type".into(),
            value: "password".into(),
            enabled: true,
            description: None,
        }],
        extract: vec![ExtractionRule {
            variable: "sessionId".into(),
            json_pointer: "header:x-session-id".into(),
            enabled: true,
        }],
        assertions: vec![
            AssertionRule {
                kind: AssertionKind::StatusInRange,
                target: String::new(),
                expected: "2xx".into(),
                enabled: true,
            },
            AssertionRule {
                kind: AssertionKind::JsonPointerExists,
                target: "/token".into(),
                expected: String::new(),
                enabled: true,
            },
            AssertionRule {
                kind: AssertionKind::ResponseTimeLtMs,
                target: String::new(),
                expected: "5000".into(),
                enabled: true,
            },
        ],
        ..Default::default()
    };

    let step2 = HttpRequestSpec {
        id: "02-gql".into(),
        name: "02 GraphQL".into(),
        folder: "Flow".into(),
        method: "POST".into(),
        url: "{{host}}/graphql".into(),
        body_type: BodyType::Graphql,
        body: "query { me { id } }".into(),
        graphql_variables: r#"{"id":"{{sessionId}}"}"#.into(),
        assertions: vec![
            AssertionRule {
                kind: AssertionKind::StatusInRange,
                target: String::new(),
                expected: "200..299".into(),
                enabled: true,
            },
            AssertionRule {
                kind: AssertionKind::HeaderEquals,
                target: "x-mode".into(),
                expected: "gql".into(),
                enabled: true,
            },
        ],
        ..Default::default()
    };

    let step3 = HttpRequestSpec {
        id: "03-upload".into(),
        name: "03 Upload".into(),
        folder: "Flow".into(),
        method: "POST".into(),
        url: "{{host}}/upload".into(),
        body_type: BodyType::Multipart,
        multipart_fields: vec![
            KeyValueRow {
                key: "note".into(),
                value: "test".into(),
                enabled: true,
                description: None,
            },
            KeyValueRow {
                key: "doc".into(),
                value: format!("@file:{}", sample_file.display()),
                enabled: true,
                description: None,
            },
        ],
        ..Default::default()
    };

    let other_folder = HttpRequestSpec {
        id: "99-other".into(),
        name: "99 Other".into(),
        folder: "Other".into(),
        method: "GET".into(),
        url: "{{host}}/other".into(),
        ..Default::default()
    };

    save_request(root.clone(), step1).await.unwrap();
    save_request(root.clone(), step2).await.unwrap();
    save_request(root.clone(), step3).await.unwrap();
    save_request(root.clone(), other_folder).await.unwrap();

    // Test curl import into workspace + HTTP export (secrets excluded)
    let (snap, imported) = import_curl_request(
        root.clone(),
        "curl 'https://example.com/health'".into(),
        Some("Health Check".into()),
    )
    .await
    .unwrap();
    assert_eq!(imported.name, "Health Check");
    let http_export = export_http_file(&snap, Some("Flow"));
    assert!(http_export.contains("@host = "));
    assert!(!http_export.contains("top-secret-xyz"));
    assert!(http_export.contains("### 01 Login"));
    assert!(!http_export.contains("### 99 Other"));

    // Run Flow folder sequentially
    let report = run_collection(root.clone(), Some("Flow".into()), None, true)
        .await
        .unwrap();
    assert_eq!(report.total_requests, 3);
    assert_eq!(report.passed_requests, 3);
    assert_eq!(report.failed_requests, 0);

    // Run extra request to exhaust the 4th server accept
    let _ = execute_request(
        root.clone(),
        HttpRequestSpec {
            id: "extra".into(),
            name: "Extra".into(),
            folder: "Extra".into(),
            method: "GET".into(),
            url: "{{host}}/missing".into(),
            headers: vec![KeyValueRow {
                key: "X-Raw-Secret".into(),
                value: "top-secret-xyz".into(),
                enabled: true,
                description: None,
            }],
            ..Default::default()
        },
        None,
    )
    .await
    .unwrap();
    server_handle.await.unwrap();

    // Check history recorded & secret redacted
    let history = load_history(&root);
    assert_eq!(history.len(), 4);
    assert_eq!(history[0].request.headers[0].value, "[REDACTED]");
    clear_history(&root).unwrap();
    assert!(load_history(&root).is_empty());

    let _ = fs::remove_dir_all(&ws_dir);
}
