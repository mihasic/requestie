# Requestie

**Native macOS OpenAPI & HTTP client (`Requestie.app` + CLI), built in Rust.**

Requestie is a fast, Git-friendly desktop API client and CLI runner built in pure Rust (`gpui` + `gpui-component` + Tree-sitter) — no cloud accounts, no Electron/WebView runtime, and no manual endpoint duplication.

---

## Quickstart

### Build & Install `Requestie.app`

```bash
# Builds release Metal binary, signs Requestie.app (v0.1.0), and installs to ~/Applications/Requestie.app
./build.sh

# Build, install, and open immediately
./build.sh --launch
```

Once installed, open **Requestie** from Spotlight, Launchpad, or `~/Applications/Requestie.app`.

- `./build.sh --no-install` — builds `build/Requestie.app` without copying to `~/Applications`
- `./build.sh --dmg` — packages `build/Requestie-0.1.0.dmg`

### Keyboard Shortcuts
| Shortcut | Action |
| :--- | :--- |
| `⌘ ↩` | Send request |
| `⌘ S` | Save request |
| `⌘ N` | New request tab |
| `⌘ W` | Close tab |
| `⌘ O` | Open workspace folder |
| `⌘ K` | Quick Switcher |
| `⌘ B` | Toggle sidebar |
| `⌘ E` | Environments & Secrets |
| `⌘ ⇧ T` | Toggle Dark / Light appearance |

---

## CLI Usage

The binary inside `Requestie.app/Contents/MacOS/requestie` (or `./target/release/requestie`) also runs headlessly for scripts and CI:

```bash
# List loaded OpenAPI specs and operations
./target/release/requestie spec examples/demo-workspace

# List environments and saved requests
./target/release/requestie list examples/demo-workspace

# Execute a saved request or OpenAPI operation
./target/release/requestie run examples/demo-workspace "Create Post (Public API)"
./target/release/requestie run examples/demo-workspace "GET /subjects"

# Run all requests (or a folder) sequentially in CI
./target/release/requestie run-all examples/demo-workspace --folder "Public API" --fail-fast

# Generate runnable code snippets (curl | python | csharp | http)
./target/release/requestie codegen examples/demo-workspace "Create Post (Public API)" --lang python
./target/release/requestie codegen examples/demo-workspace "Create Post (Public API)" --lang csharp

# Import from cURL, Bruno, or Postman v2.1
./target/release/requestie import-curl examples/demo-workspace "curl https://httpbin.org/get" --name "HTTPBin Get"
./target/release/requestie import-bruno .requestie /path/to/bruno-collection
./target/release/requestie import-postman .requestie /path/to/collection.json --env-file /path/to/env.json

# Export workspace to .http format
./target/release/requestie export-http examples/demo-workspace --output exported.http
```

---

## Workspace Format (`.requestie/`)

```text
.requestie/
├── requestie.json          # Workspace manifest (activeEnvironment, acceptInvalidCerts, defaultAuth, specSources)
├── .secrets.json           # Gitignored secret variable values keyed by environment
├── .history.json           # Gitignored recent execution history (secrets redacted)
├── environments/
│   └── default.json        # Committed variables & secretKeys list (secret values blanked)
└── requests/
    └── **/*.req.json       # Saved HTTP requests organized by folder
```

Sensitive keys listed in `secretKeys` have their values stored exclusively in gitignored `.secrets.json`.
