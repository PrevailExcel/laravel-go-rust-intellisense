# Laravel Go & Rust IntelliSense

IntelliSense for **Laravel Go** and **Laravel Rust** apps in VS Code, Cursor and other VS Code-based editors. Autocomplete, go to definition, hover and error checks for the Laravel strings your compiler can't see: Inertia page names, route names, view names, env keys and database tables.

gopls and rust-analyzer already check your types. This extension runs next to them and covers the rest. It understands the parts of your app that are plain strings, so a typo in `inertia.Render("Users/Shwo")` shows up in the editor rather than as a runtime error.

## Features

| | Laravel Go | Laravel Rust |
| --- | --- | --- |
| Inertia pages: `inertia.Render`, `route.Inertia`, `Component()`, `ErrorPage` / `inertia::render`, `route.inertia` | Yes | Yes |
| Route names: `urls.Route`, `urls.SignedRoute`, `urls.Has`, `web.RedirectRoute`, `r.RouteIs("admin.*")` | Yes | Routes are checked by `route!` at compile time |
| Route parameters: missing `{post}` in `urls.Route(r, "posts.show", "id", 1)` | Yes | Compile time |
| Routes in templates: `{{route "posts.show" ...}}` / `{{ route("posts::show", post) }}` | Yes | Yes |
| Views: `web.View`, `route.View`, `{{template "..."}}` / `view(...)`, `route.view`, `{% extends %}`, `{% include %}` | Yes | Yes |
| Env keys: `env.String/Require/Bool/Int/List/Lookup/Value` / `env.get`, `env.require`, `#[env("KEY")]` | Yes | Yes |
| Tables and columns in `rule.Unique` / `rule.Exists` / `unique(...)`, `exists(...)`, from your migrations | Yes | Yes |

For each of these you get:

- **Autocomplete** inside the string, with the file or URI beside each item.
- **Diagnostics** for names that don't exist, with "Did you mean" suggestions.
- **Hover**: method and URI of a route, handler, file path of a page, env value from `.env.example`, table columns.
- **Go to definition**: jump to the page component, the view file, the `.Name("...")` call, the handler function, the `.env.example` line or the migration.
- **Find all references** for a page, route, view or env key.
- **Quick fixes**: replace a typo with the closest name, create a missing page or view from a stub, or add a missing key to `.env.example`.
- **Exact routes from your app**: in the background the extension runs your app's `route:list --json` after start and after each save, so routes registered by packages or at runtime are known. Without it, routes are read from source.

## Requirements

- A Laravel Go (`go.laravel.com`) or Laravel Rust (`laravel-rust`) application in the workspace.
- For exact route data, your app must build: the extension runs `laravel route:list --json` when the Laravel CLI is installed, otherwise `go run . route:list --json` or `cargo run --quiet -- route:list --json`.

The language server is bundled for Linux, macOS and Windows. You can also install it yourself from [GitHub releases](https://github.com/PrevailExcel/laravel-go-rust-intellisense/releases) and set `laravelGoRust.serverPath`.

## Settings

| Setting | Default | What it does |
| --- | --- | --- |
| `laravelGoRust.routeList` | `true` | Run `route:list --json` in the background for exact routes |
| `laravelGoRust.routeListCommand` | empty | Custom command, such as `go run ./cmd/web route:list --json` |
| `laravelGoRust.routeListTimeoutSecs` | `300` | How long to wait for it |
| `laravelGoRust.envInfo` | `true` | Note optional env keys that aren't in `.env.example` |
| `laravelGoRust.serverPath` | empty | Use your own `laravel-go-rust-ls` binary |

## Commands

- **Laravel Go & Rust: Refresh routes (route:list)**
- **Laravel Go & Rust: Restart language server**
- **Laravel Go & Rust: Show output**

The status bar shows the framework and version found, and whether routes came from `route:list`.

## In CI

The same checks run from the command line:

```sh
laravel-go-rust-ls check . --format github
```

## Other editors

The same language server works in Zed, GoLand, RustRover, Neovim and Helix. See the [project README](https://github.com/PrevailExcel/laravel-go-rust-intellisense#readme).

This is a community project. It is not affiliated with or endorsed by Laravel.
