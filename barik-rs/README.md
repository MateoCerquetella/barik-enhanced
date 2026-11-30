# Barik Enhanced (Rust)

A Rust rewrite of the original Swift/SwiftUI app, which remains available at tag
`v1.9.1`. It reads the same `~/.barik-config.toml` and uses the same bundle id,
so it replaces the Swift app in place (only one instance runs at a time).

## Build and run (macOS 14+)

```sh
cd barik-rs
cargo run --release                  # quick run from the terminal, no app bundle
scripts/bundle.sh                    # builds "target/Barik Enhanced.app" (ad-hoc signed)
open "target/Barik Enhanced.app"
```

Use the bundle for daily use: Launch at Login, the About panel, and the
calendar/location/automation permission prompts need a real `.app`.
`UNIVERSAL=1 scripts/bundle.sh` builds arm64 + x86_64. `SIGN_ID="Developer ID Application: ..."`
signs with hardened runtime for notarization.

## Architecture

- `src/ui/`: a small declarative view tree (`Node`) and a SwiftUI-like layout
  engine that produces a flat display list plus hit regions (`Scene`).
- `src/platform/`: the only AppKit code. One `CanvasView` (NSView subclass)
  draws scenes for every bar, the popup and the configurator, and routes clicks,
  slider drags, scrolling and tooltips. Redraws are coalesced and skipped when
  the scene did not change.
- `src/widgets/`: one module per widget. A widget exists only while it is listed
  in `widgets.displayed`, and owns its pollers.
- `src/poll.rs`: one thread per data source. A refresh never overlaps the
  previous one and dropping the widget stops the thread.
- `src/cmd.rs`: external CLIs (yabai, aerospace, omniwmctl, ps, ...) always run
  with a timeout, in their own process group, and drain their output while running.
- `src/http.rs`: one shared HTTPS client (Security.framework TLS, keep-alive).
- `src/config.rs`, `src/bar.rs`, `src/perf.rs`: config parsing and editing, bar
  layout, performance modes. Portable and unit-tested.

## Tests

`cargo test` runs on any OS (the portable core and every widget's parsing and
formatting logic). `cargo check --target aarch64-apple-darwin` type-checks the
macOS code from Linux.
