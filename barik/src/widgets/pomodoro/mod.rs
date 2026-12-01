//! Pomodoro timer widget (Swift `Widgets/Pomodoro`).
//!
//! Like the Swift singleton manager, the timer state is process-wide so it
//! survives config reloads and is shared by the bars on every screen. The
//! one-second ticker runs only while a phase is active and some instance of
//! the widget exists.

use super::*;
use crate::config;
use crate::poll::Poller;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

mod timer;

use timer::{Phase, Pomodoro};

struct Engine {
    state: Shared<Pomodoro>,
    ticker: Mutex<Option<Poller>>,
    users: AtomicUsize,
}

fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| Engine {
        state: Shared::new(Pomodoro::default()),
        ticker: Mutex::new(None),
        users: AtomicUsize::new(0),
    })
}

impl Engine {
    fn ticker(&self) -> MutexGuard<'_, Option<Poller>> {
        self.ticker.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// (Re)starts the ticker; the first tick lands one second from now.
    fn start_ticker(&self) {
        let state = self.state.clone();
        let idle_check = self.state.clone();
        let mut last = Instant::now();
        let poller = Poller::spawn(
            "pomodoro",
            move || {
                if idle_check.lock().phase == Phase::Idle {
                    Duration::from_secs(3600)
                } else {
                    Duration::from_secs(1)
                }
            },
            move || {
                // Also absorbs the spawn-time run and `poll::poke_all` wakeups.
                if last.elapsed() < Duration::from_millis(900) || state.lock().phase == Phase::Idle {
                    return;
                }
                last = Instant::now();
                let mut note = None;
                state.update(|p| note = p.tick());
                if let Some((title, body)) = note {
                    crate::sys::notify(title, &body);
                }
            },
        );
        *self.ticker() = Some(poller);
    }

    fn stop_ticker(&self) {
        *self.ticker() = None;
    }
}

struct PomodoroWidget;

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let e = engine();
    e.users.fetch_add(1, Ordering::AcqRel);
    e.state.update(|p| {
        p.configure(
            config::get_i64(cfg, "work-duration"),
            config::get_i64(cfg, "short-break"),
            config::get_i64(cfg, "long-break"),
            config::get_i64(cfg, "pomodoros-before-long-break"),
        )
    });
    if e.state.lock().phase != Phase::Idle && e.ticker().is_none() {
        e.start_ticker();
    }
    Box::new(PomodoroWidget)
}

impl Drop for PomodoroWidget {
    fn drop(&mut self) {
        let e = engine();
        if e.users.fetch_sub(1, Ordering::AcqRel) == 1 {
            e.stop_ticker();
        }
    }
}

fn phase_icon(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "timer",
        Phase::Working => "flame.fill",
        Phase::ShortBreak => "cup.and.saucer.fill",
        Phase::LongBreak => "figure.walk",
    }
}

/// `idle` differs between the bar (theme icon) and the popup (white).
fn phase_color(phase: Phase, idle: Color) -> Color {
    match phase {
        Phase::Idle => idle,
        Phase::Working => Color::ORANGE,
        Phase::ShortBreak => Color::GREEN,
        Phase::LongBreak => Color::CYAN,
    }
}

fn phase_text(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "Ready to focus",
        Phase::Working => "Focus time",
        Phase::ShortBreak => "Short break",
        Phase::LongBreak => "Long break",
    }
}

fn button(icon: &str, label: &str, pad_h: f64, fill: Color, action: &'static str) -> Node {
    hstack(6.0, vec![symbol(icon).size(14.0), text(label).size(14.0).weight(Weight::Medium)])
        .color(Color::WHITE)
        .pad_h(pad_h)
        .pad_v(8.0)
        .bg(fill, Shape::Rounded(8.0))
        .msg(action, Arg::None)
}

impl Widget for PomodoroWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let p = engine().state.lock().clone();
        let content = hstack(
            4.0,
            vec![
                symbol(phase_icon(p.phase))
                    .size(14.0)
                    .weight(Weight::Medium)
                    .color(phase_color(p.phase, cx.theme.icon)),
                text(p.time_string()).size(10.0).weight(Weight::Medium).mono().when(p.phase != Phase::Idle),
            ],
        );
        bar_item(content, cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let p = engine().state.lock().clone();
        let color = phase_color(p.phase, Color::WHITE);
        let idle = p.phase == Phase::Idle;
        let header = hstack(
            12.0,
            vec![
                symbol(phase_icon(p.phase)).size(24.0).weight(Weight::Medium).color(color).frame(30.0, 30.0),
                vstack(
                    2.0,
                    vec![
                        text("Pomodoro").size(13.0).weight(Weight::Semibold),
                        text(phase_text(p.phase)).size(11.0).color(Color::WHITE.opacity(0.7)),
                    ],
                )
                .align(Align::Start),
                spacer(),
                text(p.completed.to_string()).size(20.0).weight(Weight::Bold).mono().color(Color::ORANGE),
            ],
        );
        let controls = hstack(
            16.0,
            vec![
                button("stop.fill", "Reset", 16.0, Color::WHITE.opacity(0.2), "reset"),
                button(
                    if idle { "play.fill" } else { "pause.fill" },
                    if idle { "Start" } else { "Stop" },
                    20.0,
                    color.opacity(0.5),
                    "toggle",
                ),
            ],
        );
        Some(
            vstack(
                20.0,
                vec![
                    header,
                    text(p.time_string()).size(48.0).weight(Weight::Light).mono().color(Color::WHITE),
                    progress(p.progress(), None, 6.0, color, Color::WHITE.opacity(0.2)),
                    controls,
                ],
            )
            .pad(25.0)
            .width(280.0),
        )
    }

    fn on_action(&mut self, name: &str, _arg: &Arg) {
        let e = engine();
        let start = match name {
            "reset" => false,
            "toggle" => e.state.lock().phase == Phase::Idle,
            _ => return,
        };
        if start {
            e.state.update(Pomodoro::start_work);
            e.start_ticker();
        } else {
            e.stop_ticker();
            e.state.update(Pomodoro::stop);
        }
    }
}
