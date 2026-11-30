//! Performance Mode selector and the Reload button.

use super::*;
use crate::config::{get_bool, get_str};
use crate::perf::{self, Mode};

fn icon(m: Mode) -> &'static str {
    match m {
        Mode::BatterySaver => "battery.25",
        Mode::Balanced => "speedometer",
        Mode::MaxPerformance => "bolt.fill",
    }
}

fn color(m: Mode) -> Color {
    match m {
        Mode::BatterySaver => Color::YELLOW,
        Mode::Balanced => Color::ORANGE,
        Mode::MaxPerformance => Color::RED,
    }
}

fn description(m: Mode) -> &'static str {
    match m {
        Mode::BatterySaver => "Longest intervals, best for battery life",
        Mode::Balanced => "Moderate intervals, good balance",
        Mode::MaxPerformance => "Shortest intervals, most responsive",
    }
}

struct Performance;

pub fn create(_cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    Box::new(Performance)
}

impl Widget for Performance {
    fn view(&self, cx: &Ctx) -> Node {
        let m = perf::current();
        bar_item(symbol(icon(m)).size(15.0).weight(Weight::Medium).color(color(m)), cx)
            .popup_on_tap()
            .tooltip(format!("Performance Mode: {}", m.name()))
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let current = perf::current();
        let rows = Mode::ALL
            .iter()
            .enumerate()
            .map(|(i, &m)| {
                let selected = m == current;
                hstack(
                    12.0,
                    vec![
                        symbol(icon(m)).size(16.0).weight(Weight::Medium).color(color(m)).width(20.0),
                        vstack(
                            2.0,
                            vec![
                                text(m.name()).size(14.0).weight(Weight::Medium),
                                text(description(m)).size(10.0).color(Color::WHITE.opacity(0.6)),
                            ],
                        )
                        .align(Align::Start),
                        spacer(),
                        symbol("checkmark.circle.fill").color(Color::GREEN).when(selected),
                    ],
                )
                .pad_h(16.0)
                .pad_v(10.0)
                .bg(Color::WHITE.opacity(if selected { 0.1 } else { 0.05 }), Shape::Rounded(8.0))
                .msg("set-mode", Arg::Num(i as f64))
            })
            .collect();
        Some(
            vstack(
                20.0,
                vec![
                    hstack(
                        12.0,
                        vec![
                            symbol("speedometer").size(24.0).weight(Weight::Medium),
                            vstack(
                                2.0,
                                vec![
                                    text("Performance Mode").weight(Weight::Semibold),
                                    text(format!("Current: {}", current.name()))
                                        .size(11.0)
                                        .color(Color::WHITE.opacity(0.7)),
                                ],
                            )
                            .align(Align::Start),
                            spacer(),
                        ],
                    ),
                    vstack(12.0, rows),
                    text("Changes update intervals for widgets to optimize energy consumption")
                        .size(10.0)
                        .color(Color::WHITE.opacity(0.5))
                        .lines(0)
                        .text_align(Align::Center),
                ],
            )
            .pad(25.0)
            .width(320.0),
        )
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        if name == "set-mode" {
            if let Some(&m) = Mode::ALL.get(arg.num() as usize) {
                perf::set(m);
            }
        }
    }
}

struct Reload {
    show_label: bool,
    label: String,
}

pub fn create_reload(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    Box::new(Reload {
        show_label: get_bool(cfg, "show-label").unwrap_or(false),
        label: get_str(cfg, "label").unwrap_or("Reload").to_owned(),
    })
}

impl Widget for Reload {
    fn view(&self, cx: &Ctx) -> Node {
        let mut parts = vec![symbol("arrow.clockwise").size(13.0).weight(Weight::Semibold).color(cx.theme.icon)];
        if self.show_label {
            parts.push(text(&self.label).size(10.0).weight(Weight::Medium).mono());
        }
        bar_item(hstack(if self.show_label { 5.0 } else { 0.0 }, parts), cx)
            .on_tap(Action::App(AppAction::Reload))
            .tooltip("Reload config and refresh widgets")
    }
}
