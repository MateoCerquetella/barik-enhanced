# Porting a widget from Swift to Rust

The Swift app lives in `/home/dyaus/Developer/projects/MateoCerquetella/Barik/barik-enhanced/BarikEnhanced/` (sources) and `/home/dyaus/Developer/projects/MateoCerquetella/Barik/barik-enhanced/BarikEnhancedTests/`.
Ignore every `*.sync-conflict-*.swift` file: those are stale Syncthing copies.

## The contract (read these files first)

- `src/widgets/mod.rs`: the `Widget` trait, `Shared<T>`, `bar_item`, `popup_header`, the registry.
- `src/ui/mod.rs`: the view tree (`Node`) and builders (`text`, `symbol`, `hstack`, `vstack`,
  `zstack`, `spacer`, `progress`, `slider`, `chart`, `image`, modifiers like `.size()`,
  `.weight()`, `.color()`, `.pad()`, `.frame()`, `.fill_w()`, `.bg()`, `.on_tap()`, `.msg()`,
  `.popup_on_tap()`, `.scroll()`, `.tooltip()`). Read its tests to see layout behavior.
- `src/poll.rs`: `Poller::spawn(name, interval_fn, job)`. One thread per poller, jobs never
  overlap, dropping the handle stops it. Store pollers in the widget struct.
- `src/cmd.rs`: `cmd::run` / `cmd::stdout` for external CLIs, always with a timeout.
- `src/sys.rs`: side effects (`invalidate`, `run_on_main`, `open_url`, `open_path`,
  `prompt_text`, `notify`, `defaults_get/set`, `defaults_get_int/set_int`).
- `src/http.rs` (macOS): `http::agent()`, the shared HTTPS client. Never build your own.
- `Widget::reconfigure`: apply a changed config in place instead of being rebuilt;
  implement it when a widget saves its own settings from its popup.
- `src/config.rs`: `get_str`, `get_bool`, `get_i64`, `get_f64` (int or float), `get_str_list`
  take dotted paths (`"space.show-key"`). `config::edit_value(key, value, quoted)` writes the
  config file; the app reloads it automatically.
- `src/perf.rs`: `perf::interval(Source::X)` for intervals the Swift app took from
  `PerformanceModeManager`.
- `src/theme.rs`: theme colors (`cx.theme.foreground_outside`, `.icon`, `.active`, ...) and
  system colors (`Color::GREEN`, ...). `.opacity(a)` like SwiftUI.

## Shape of a widget module

```rust
pub fn create(cfg: &Table, root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(State::default());
    let s = state.clone();
    let poller = Poller::spawn("battery", || perf::interval(Source::Battery), move || {
        s.set(read_battery());          // redraws only if the value changed
    });
    Box::new(BatteryWidget { state, settings: Settings::from(cfg), _poller: poller })
}
```

- `view()` returns the bar content wrapped in `bar_item(content, cx)`, with
  `.popup_on_tap()` when the Swift widget opened a popup on tap.
- `popup()` returns popup content. The host adds the black rounded chrome
  (Swift `MenuBarPopupView`), so include the inner padding the Swift view had.
- `on_action(name, arg)` receives `Action::Msg` taps and `Action::Slide` values (`arg.num()` in 0...1).
- Popups always render on black with white as the inherited text color. Bar items inherit
  `theme.foreground_outside`.

## Rules

1. Port behavior faithfully: same config keys and defaults, same labels, SF Symbol names,
   colors, thresholds, formatting, and popup sections. Read the Swift views and managers fully.
2. Fix the Swift performance and leak problems instead of porting them: no overlapping
   refreshes, a timeout on every subprocess and network call, no work when the widget is not
   displayed (the widget is only constructed while displayed), no unbounded caches or
   histories, no polling faster than the Swift app did.
3. Keep pure logic (parsing, formatting, thresholds, state machines, selection rules) in
   portable code with unit tests. Port the matching `BarikEnhancedTests/*.swift` cases where they
   exist. Tests must assert concrete values.
4. macOS data sources (IOKit, CoreAudio, EventKit, AppKit, HTTP via `ureq`) go behind
   `#[cfg(target_os = "macos")]`, with a non-macOS fallback returning `None`/empty, so
   `cargo test` builds on Linux. `ureq`, `native-tls`, `rusqlite` and all `objc2-*` crates are
   macOS-only dependencies.
5. Never guess an objc2 signature. Look it up in
   `~/.cargo/registry/src/index.crates.io-*/objc2-*-0.3.2/src/generated/` (and `objc2-0.6.*`,
   `block2-0.6.*`, `dispatch2-0.3.*`). AppKit calls needing a `MainThreadMarker` must run on the
   main thread (`sys::run_on_main`). Poller threads may use thread-safe APIs only.
6. Only edit files under your assigned `src/widgets/<module>/` directories. Do not touch core
   files. If you need a core change, work around it locally and describe the change you
   would want in your report. If you must add a crate to `Cargo.toml`, say so in the report.
7. No hover effects or animations: the host has none. A `.help()` becomes `.tooltip()`.
   A SwiftUI `TextField` becomes a button that calls `sys::prompt_text`.
8. SwiftUI fonts on macOS: largeTitle 26, title 22, title2 17, title3 15, headline 13 semibold,
   body 13, callout 12, subheadline 11, footnote 10, caption 10, caption2 10.
   `.monospacedDigit()` is `.mono_digits()`; `design: .monospaced` is `.mono()`.
   Multi-line text needs `.lines(0)` (or `.lines(n)`).
9. Comments only for a non-obvious why. No narration comments.

## Gates (both must pass before you report)

```sh
cargo test                                         # Linux: portable logic + your unit tests
cargo check --target aarch64-apple-darwin          # macOS type-check, no warnings from your files
```

## Report

Files written; Swift features ported; features skipped or approximated and why; core
changes you would want; crates added; the last lines of both gate commands.
