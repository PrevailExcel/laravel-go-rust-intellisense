# Changelog

## 0.1.1

- Finds `go`, `cargo` and the Laravel CLI in their usual install folders when VS Code was started without your shell's PATH (for example from the Linux app menu), so `route:list` runs.
- A clearer message, with the setting to change, when they still can't be found.

## 0.1.0

- First release: completion, diagnostics, hover, go to definition, references and quick fixes for Inertia pages, route names, views, env keys and tables in Laravel Go and Laravel Rust apps.
- Exact routes from `route:list --json`.
