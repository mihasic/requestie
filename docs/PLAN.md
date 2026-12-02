# Requestie — Architecture Overview

Requestie `0.1.0` is a single-binary, pure-Rust macOS desktop API client and CLI built around OpenAPI 3.0/3.1 specifications.

## Workspace Crates
1. **`crates/requestie-core`**: Pure-Rust domain library handling `.requestie/` workspaces, gitignored `.secrets.json` secret separation, OpenAPI 3.x / Swagger 2.0 YAML & JSON parsing (`serde-saphyr` + `serde_json`), `$ref` / `allOf` / `oneOf` resolution, sample JSON synthesis, JSON Schema validation, `reqwest` + `rustls` HTTP execution, 8 auth modes, declarative extractions & assertions, `cURL`/Python/C#/`.http` codegen, Bruno/Postman/cURL importers, and sequential collection execution.
2. **`crates/requestie-app`**: Native macOS GPUI desktop application (`Requestie.app`) with Tree-sitter syntax highlighting and OpenAPI JSON Schema LSP completions/diagnostics, paired with a headless CLI in the same executable.
