# Repository Guidelines

## Project Structure & Module Organization
This repository is a Windows-only Rust service with a small amount of legacy reference code. Current layout:

- `src/` for Rust sources (entry point in `src/main.rs`).
- `ScreenUtil.kt` is a Kotlin reference for screen capture behavior; keep it as a reference unless removed intentionally.
- `.idea/` contains IDE metadata.

If you add more modules, prefer `src/<module>.rs` and `src/<module>/mod.rs`. Put integration tests in `tests/` and assets (e.g., icons) in `assets/`.

## Build, Test, and Development Commands
Common commands (run from repo root):

- `cargo run` — build and start the WebSocket server on port `17777`.
- `cargo build` — compile the project.
- `cargo test` — run tests (none are defined yet).

If you add a release build, use `cargo build --release`.

## Coding Style & Naming Conventions
Follow standard Rust conventions:

- Indentation: 4 spaces (Rustfmt default).
- Naming: `snake_case` for functions/modules, `CamelCase` for types, `SCREAMING_SNAKE_CASE` for constants.
- Format with `cargo fmt`; lint with `cargo clippy`.
- Keep Windows-only code behind `#[cfg(target_os = "windows")]`.

## Testing Guidelines
No test framework is configured beyond Rust’s built-in test runner.

- Unit tests go in the same file under `#[cfg(test)]`.
- Integration tests go in `tests/` (e.g., `tests/ws_smoke.rs`).
- Name tests after behavior (e.g., `compare_returns_secondary_screen`).

## Commit & Pull Request Guidelines
No strict convention exists yet. Until one is defined:

- Use clear, imperative commit messages (e.g., “Add tray menu for exit”).
- PRs should describe changes, include test results, and note any Windows-only constraints.
- If you change protocol behavior, include an example request/response in the PR description.

## Security & Configuration Notes
The server listens on `0.0.0.0:17777`. If you expose it beyond localhost, consider adding authentication or IP allowlisting. Avoid logging sensitive screen data.
