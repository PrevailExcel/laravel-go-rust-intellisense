# Laravel Go & Rust IntelliSense

The first IDE helper for **Laravel Go** and **Laravel Rust**. It gives you autocomplete, go to definition, hover, find references, error checks and quick fixes for the Laravel strings the compiler can't check:

- Inertia page names
- route names and route parameters
- routes in templates
- view names
- env keys
- tables and columns in validation rules

One language server covers both frameworks and every editor:

| Editor | How |
| --- | --- |
| VS Code, Cursor, Windsurf, VSCodium | [`vscode/`](vscode): Marketplace and Open VSX extension with the server bundled |
| Zed | [`zed/`](zed): extension that downloads the server |
| GoLand, RustRover, IntelliJ IDEA | [`jetbrains/`](jetbrains): plugin on the platform LSP API |
| Neovim, Helix, Sublime Text | Configs below |
| CI | `laravel-go-rust-ls check --format github` |

This is a community project. It is not affiliated with or endorsed by Laravel.

## Why it exists

Both frameworks type your config and models, and gopls and rust-analyzer check types. Some things are still plain strings, and a typo in them compiles fine and fails only when that page runs:

```go
return inertia.Render("Users/Shwo", props)          // no such page
link, _ := urls.Route(r, "users.shw", "user", u.ID)  // no such route
_ = env.Require("STRIPE_SECRT")                       // not in .env.example
```

```rust
inertia::render("Users/Shwo", props! { user })
#[validate(exists("categorys", "id"))]
```

```html
<a href="{{ route("posts::edit", post) }}">   <!-- no route's handler is posts::edit -->
```

The language server reads your app the same way the framework does, flags these as you type, and completes them from what actually exists.

## What it understands

| | Laravel Go | Laravel Rust |
| --- | --- | --- |
| **Inertia pages** | `inertia.Render`, `route.Inertia`, `func (T) Component() string`, `ErrorPage:` | `inertia::render`, `render` (when imported), `route.inertia` |
| **Route names** | `urls.Route`, `SignedRoute`, `TemporarySignedRoute(Until)`, `urls.Has`, `web.RedirectRoute`, `r.RouteIs("admin.*")` | Checked by the compiler through `route!` |
| **Route parameters** | Name/value pairs checked against the URI placeholders | Compiler |
| **Route definitions** | `Get/Post/...`, `.Name()`, `Prefix().Name()` chains, `Group` closures, `Resource`, `Singleton`, `View`, `Inertia`, API routes under `/api`, names built at runtime (`name + "x.edit"`) | `get/post/...`, `prefix().group()`, `view`, `inertia`, handler paths resolved to `app::http::handlers::posts::show` |
| **Template routes** | `{{route "posts.show" "post" .ID}}` | `{{ route("posts::show", post) }}`, matched by `::` suffix like the framework, ambiguous names flagged |
| **Views** | `web.View`, `route.View`, `{{template}}`, `{{define}}`/`{{block}}` | `view()`, `route.view`, `{% extends/include/import/from %}`, path names (`posts/show.html`), `ignore missing` |
| **Env keys** | `env.String/Require/Bool/Int/List/Lookup/Value` on `*config.Env` | `env.get`, `env.get::<T>`, `env.require`, `#[env("KEY", required)]` |
| **Tables and columns** | `rule.Unique`, `rule.Exists` against `schema.Create/Table` migrations | `unique(...)`, `exists(...)` in `#[validate]`, `Rule::unique/exists`, `schema().create/table` |
| **Framework tables** | `session/cache/queue/feature/workflow.CreateTable(s)` | `laravel::{session,cache,queue,workflow}::tables!()` |

**Routes from your app.** In the background the server runs your app's own `route:list --json`, after start and two seconds after you save a `.go` or `.rs` file, so routes from packages are known. It uses `laravel route:list --json` when the Laravel CLI is installed, otherwise `go run . route:list --json` or `cargo run --quiet -- route:list --json`. Until that finishes, routes are read from source and unknown route names are warnings rather than errors.

**Features:** completion, diagnostics with "Did you mean" suggestions, hover, go to definition, find references, and quick fixes:

- replace with the closest name
- create a missing page (TSX, Vue or Svelte, matching your existing pages)
- create a missing view
- add a key to `.env.example`

## Install the server

The VS Code extension bundles it. For other editors, download it from [Releases](https://github.com/PrevailExcel/laravel-go-rust-intellisense/releases), or build it:

```sh
cargo install --git https://github.com/PrevailExcel/laravel-go-rust-intellisense laravel-go-rust-ls
```

```sh
laravel-go-rust-ls --version
laravel-go-rust-ls check path/to/app            # problems, for CI
laravel-go-rust-ls check . --format github      # GitHub Actions annotations
laravel-go-rust-ls check . --route-list         # run route:list first
laravel-go-rust-ls index .                      # what was found, as JSON
```

`check` exits with 1 when it finds errors (`--fail-on warning` to be stricter) and 2 when no app is found.

### GitHub Actions

```yaml
- run: cargo install --git https://github.com/PrevailExcel/laravel-go-rust-intellisense laravel-go-rust-ls
- run: laravel-go-rust-ls check . --format github
```

## Editor setup

### Neovim (0.11+)

```lua
vim.lsp.config('laravel_go_rust', {
  cmd = { 'laravel-go-rust-ls' },
  filetypes = { 'go', 'rust', 'html' },
  root_markers = { 'go.mod', 'Cargo.toml' },
  init_options = { routeList = true },
})
vim.lsp.enable('laravel_go_rust')
```

### Helix (`languages.toml`)

```toml
[language-server.laravel-go-rust]
command = "laravel-go-rust-ls"

[[language]]
name = "go"
language-servers = ["gopls", "laravel-go-rust"]

[[language]]
name = "rust"
language-servers = ["rust-analyzer", "laravel-go-rust"]

[[language]]
name = "html"
language-servers = ["vscode-html-language-server", "laravel-go-rust"]
```

### Sublime Text (LSP package settings)

```json
{
  "clients": {
    "laravel-go-rust": {
      "enabled": true,
      "command": ["laravel-go-rust-ls"],
      "selector": "source.go | source.rust | text.html"
    }
  }
}
```

### Zed

Install **Laravel Go & Rust IntelliSense** from Extensions. To build from source, run `zed: install dev extension` and pick the `zed/` folder. It runs next to the default servers.

```json
{
  "languages": {
    "Go": { "language_servers": ["...", "laravel-go-rust"] },
    "Rust": { "language_servers": ["...", "laravel-go-rust"] }
  },
  "lsp": {
    "laravel-go-rust": { "initialization_options": { "routeList": true } }
  }
}
```

### Settings (initialization options)

| Option | Default | |
| --- | --- | --- |
| `routeList` | `true` | Run `route:list --json` in the background |
| `routeListCommand` | none | Custom command, such as `go run ./cmd/web route:list --json` |
| `routeListTimeoutSecs` | `300` | |
| `envInfo` | `true` | Information note for optional env keys missing from `.env.example` |

The server also handles the `laravel-go-rust.refreshRoutes` command and sends a `laravelGoRust/status` notification with the app, its version and the route:list state.

## How it works

```
editors ── LSP ──▶ laravel-go-rust-ls (Rust, one binary)
                     ├─ Go adapter    tree-sitter-go + html/template
                     ├─ Rust adapter  tree-sitter-rust + MiniJinja
                     ├─ shared index  routes, pages, views, env keys, tables, handlers
                     └─ sources       project files, route:list --json
```

Each adapter turns its framework's syntax into the same index records, so every editor feature works for both frameworks. The server only answers inside known Laravel calls, string literals and templates, so it never duplicates gopls or rust-analyzer. Indexing a 658-file Go app takes about 0.6 s. After that, only the edited file is read again.

## Development

```sh
cd server
cargo test                                               # unit tests + fixture apps with deliberate mistakes
cargo build && python3 tests/lsp_smoke.py target/debug/laravel-go-rust-ls       # end-to-end LSP over stdio
python3 tests/lsp_smoke_rust.py target/debug/laravel-go-rust-ls
```

`server/tests/fixtures/` holds a Go app and a Rust app, each with a known list of mistakes. The tests also require that nothing else is reported. The parsers follow the framework sources (go.laravel.com and laravel-rust v0.3.0). Both frameworks are in beta, so expect adapter updates as their APIs change.

Release: push a `v*` tag. [`release.yml`](.github/workflows/release.yml) builds the server for Linux, macOS and Windows (x64 and arm64), one VS Code extension per platform, and the JetBrains plugin. It creates the GitHub release and publishes to the VS Code Marketplace with Trusted Publishing (no token), and to Open VSX (`OVSX_PAT`, or Trusted Publishing with the `OVSX_TRUSTED_PUBLISHING=true` repository variable), JetBrains Marketplace (`JETBRAINS_MARKETPLACE_TOKEN`) and crates.io (`CARGO_REGISTRY_TOKEN`) when those are set.

## License

MIT. [Sponsor](https://github.com/sponsors/PrevailExcel) the project to keep it in step with both frameworks.
