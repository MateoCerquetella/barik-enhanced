//! Views the host owns: the bar layout, settings menu, configurator,
//! update/what's-new banner and changelog. Portable so layout is testable.

use crate::config::{Config, WidgetItem};
use crate::theme::{Color, Theme};
use crate::ui::*;
use crate::widgets::CATALOG;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const CHANGELOG: &str = include_str!("../../CHANGELOG.md");

/// Host-level messages (taps with no widget scope).
pub mod msg {
    pub const BANNER_CHANGELOG: &str = "banner.changelog";
    pub const BANNER_DISMISS: &str = "banner.dismiss";
    pub const BANNER_UPDATE: &str = "banner.update";
    pub const CFG_UP: &str = "cfg.up";
    pub const CFG_DOWN: &str = "cfg.down";
    pub const CFG_REMOVE: &str = "cfg.remove";
    pub const CFG_ADD: &str = "cfg.add";
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Banner {
    pub whats_new: bool,
    pub update: Option<String>,
}

/// Swift `MenuBarView`: items before the first spacer/divider are a clipped
/// left section; the rest, then time items, banner and gear, are pinned right.
pub fn compose(
    config: &Config,
    items: &[(usize, &WidgetItem, Node)],
    banner: &Banner,
    theme: &Theme,
    reservation: f64,
) -> Node {
    let spacing = config.foreground.spacing;
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut time = Vec::new();
    let mut split = false;
    let mut banner_shown = false;
    for (idx, item, node) in items {
        let node = match item.id.as_str() {
            "spacer" | "divider" if !split => {
                split = true;
                continue;
            }
            "spacer" => Node::Spacer(8.0),
            "divider" => capsule(2.0, 15.0, theme.active),
            "system-banner" => {
                banner_shown = true;
                banner_view(banner)
            }
            _ => node.clone().scope(*idx),
        };
        if item.id == "default.time" {
            time.push(node);
        } else if split {
            right.push(node);
        } else {
            left.push(node);
        }
    }

    let mut pinned = vec![spacer()];
    pinned.extend(right);
    pinned.extend(time);
    if !banner_shown {
        pinned.push(banner_view(banner));
    }
    pinned.push(
        symbol("gearshape.fill")
            .size(12.0)
            .color(Color::WHITE.opacity(0.4))
            .fill_h()
            .on_tap(Action::App(AppAction::ShowSettings))
            .pad_edges(0.0, 8.0, 0.0, 0.0),
    );

    zstack(vec![
        hstack(spacing, left).clip().fill_w(Align::Start).fill_h().pad_edges(0.0, 0.0, 0.0, 180.0),
        hstack(spacing, pinned).fill_w(Align::End).fill_h(),
    ])
    .align(Align::Start)
    .height(config.foreground.resolved_height().max(1.0))
    .pad_edges(0.0, config.foreground.horizontal_padding, 0.0, reservation)
    .fg(theme.foreground_outside)
}

fn banner_button(content: Node, color: Color) -> Node {
    content.pad_v(5.0).pad_h(10.0).bg(color, Shape::Capsule).fg(Color::WHITE)
}

pub fn banner_view(b: &Banner) -> Node {
    let mut parts = Vec::new();
    if let Some(v) = &b.update {
        parts.push(
            banner_button(text(format!("Update to {v}")).weight(Weight::Semibold), Color::BLUE.opacity(0.8))
                .msg(msg::BANNER_UPDATE, Arg::None),
        );
    }
    if b.whats_new {
        parts.push(banner_button(
            hstack(
                6.0,
                vec![
                    text("What's new").weight(Weight::Semibold).msg(msg::BANNER_CHANGELOG, Arg::None),
                    symbol("xmark.circle.fill").msg(msg::BANNER_DISMISS, Arg::None),
                ],
            ),
            Color::GREEN.opacity(0.8),
        ));
    }
    hstack(8.0, parts)
}

fn menu_row(icon: &str, icon_color: Color, title: &str, action: Action) -> Node {
    hstack(10.0, vec![symbol(icon).size(13.0).color(icon_color).width(20.0), text(title).size(13.0), spacer()])
        .pad_h(12.0)
        .pad_v(8.0)
        .on_tap(action)
}

fn toggle_row(on: bool, title: &str, action: AppAction) -> Node {
    let (icon, color) =
        if on { ("checkmark.circle.fill", Color::GREEN) } else { ("circle", Color::WHITE.opacity(0.4)) };
    menu_row(icon, color, title, Action::App(action))
}

/// Swift `SettingsMenuView`.
pub fn settings_popup(background_blur: bool, launch_at_login: bool) -> Node {
    let dim = Color::WHITE.opacity(0.5);
    vstack(
        2.0,
        vec![
            menu_row("square.grid.2x2", dim, "Configure Widgets", Action::App(AppAction::Configure)),
            toggle_row(background_blur, "Blur Background", AppAction::ToggleBackgroundBlur),
            toggle_row(launch_at_login, "Launch at Login", AppAction::ToggleLaunchAtLogin),
            divider(Color::WHITE.opacity(0.15)).pad_h(12.0).pad_v(2.0),
            menu_row("info.circle", dim, "About Barik Enhanced", Action::App(AppAction::About)),
            menu_row("power", dim, "Quit", Action::App(AppAction::Quit)),
        ],
    )
    .align(Align::Start)
    .pad_v(6.0)
    .width(200.0)
}

fn catalog_entry(id: &str) -> (&str, &str) {
    CATALOG
        .iter()
        .find(|(i, _, _)| *i == id)
        .map(|(_, name, icon)| (*name, *icon))
        .unwrap_or((id, "questionmark.square"))
}

fn icon_button(icon: &str, name: &'static str, idx: usize, enabled: bool) -> Node {
    let s = symbol(icon).size(12.0).color(Color::WHITE.opacity(if enabled { 0.8 } else { 0.2 })).frame(22.0, 22.0);
    if enabled {
        s.msg(name, Arg::Num(idx as f64))
    } else {
        s
    }
}

/// Configurator window: reorder, remove and add widgets. Replaces the Swift
/// drag-and-drop grid with explicit buttons.
pub fn configurator(displayed: &[WidgetItem]) -> Node {
    let row_bg = Color::WHITE.opacity(0.06);
    let n = displayed.len();
    let active: Vec<Node> = displayed
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let (name, icon) = catalog_entry(&item.id);
            hstack(
                8.0,
                vec![
                    symbol(icon).size(13.0).width(20.0),
                    text(name).size(13.0),
                    spacer(),
                    icon_button("chevron.up", msg::CFG_UP, i, i > 0),
                    icon_button("chevron.down", msg::CFG_DOWN, i, i + 1 < n),
                    icon_button("minus.circle.fill", msg::CFG_REMOVE, i, true),
                ],
            )
            .pad_h(10.0)
            .pad_v(4.0)
            .bg(row_bg, Shape::Rounded(8.0))
        })
        .collect();
    let available: Vec<Node> = CATALOG
        .iter()
        .enumerate()
        .filter(|(_, (id, _, _))| matches!(*id, "spacer" | "divider") || !displayed.iter().any(|d| d.id == *id))
        .map(|(i, (_, name, icon))| {
            hstack(
                8.0,
                vec![
                    symbol(*icon).size(13.0).width(20.0),
                    text(*name).size(13.0),
                    spacer(),
                    icon_button("plus.circle.fill", msg::CFG_ADD, i, true),
                ],
            )
            .pad_h(10.0)
            .pad_v(4.0)
            .bg(row_bg, Shape::Rounded(8.0))
        })
        .collect();
    let column = |title: &str, rows: Vec<Node>, id: &'static str| {
        vstack(
            8.0,
            vec![
                text(title).size(12.0).weight(Weight::Semibold).color(Color::WHITE.opacity(0.6)).fill_w(Align::Start),
                vstack(4.0, rows).scroll(id, 460.0),
            ],
        )
        .width(300.0)
        .align(Align::Start)
    };
    hstack(
        20.0,
        vec![column("ACTIVE (left to right)", active, "cfg.active"), column("AVAILABLE", available, "cfg.available")],
    )
    .align(Align::Start)
    .pad(20.0)
    .fg(Color::WHITE)
}

/// Applies a configurator message to the displayed entries (id, inline params).
pub fn configurator_apply(ids: &mut Vec<(String, toml::Table)>, name: &str, idx: usize) {
    match name {
        msg::CFG_UP if idx > 0 && idx < ids.len() => ids.swap(idx, idx - 1),
        msg::CFG_DOWN if idx + 1 < ids.len() => ids.swap(idx, idx + 1),
        msg::CFG_REMOVE if idx < ids.len() => {
            ids.remove(idx);
        }
        msg::CFG_ADD => {
            if let Some((id, _, _)) = CATALOG.get(idx) {
                ids.push(((*id).to_owned(), toml::Table::new()));
            }
        }
        _ => {}
    }
}

/// The CHANGELOG.md section for `version` (`## [x.y.z]` or `## x.y.z`).
pub fn changelog_section(changelog: &str, version: &str) -> String {
    let mut out = Vec::new();
    let mut inside = false;
    for line in changelog.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            if inside {
                break;
            }
            inside = title.contains(&format!("[{version}]")) || title.trim().starts_with(version);
        }
        if inside {
            out.push(line);
        }
    }
    out.join("\n").trim().to_owned()
}

/// Whether CHANGELOG.md has a section for this build's version.
pub fn has_changelog_entry() -> bool {
    !changelog_section(CHANGELOG, VERSION).is_empty()
}

/// Minimal Markdown: headings, bullets and paragraphs.
pub fn markdown(src: &str) -> Node {
    let rows = src
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let t = l.trim_start();
            let clean = |s: &str| s.replace("**", "").replace('`', "");
            if let Some(h) = t.strip_prefix("### ") {
                text(clean(h)).size(13.0).weight(Weight::Semibold).lines(0).pad_edges(8.0, 0.0, 0.0, 0.0)
            } else if let Some(h) = t.strip_prefix("## ") {
                text(clean(h)).size(15.0).weight(Weight::Bold).lines(0)
            } else if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                hstack(6.0, vec![text("•").size(12.0), text(clean(b)).size(12.0).lines(0)]).align(Align::Start)
            } else {
                text(clean(t)).size(12.0).lines(0)
            }
        })
        .map(|n| n.fill_w(Align::Start))
        .collect();
    vstack(6.0, rows).align(Align::Start)
}

/// Swift `ChangelogPopup`.
pub fn changelog_popup() -> Node {
    let section = changelog_section(CHANGELOG, VERSION);
    let body = if section.is_empty() { format!("No changelog entry for {VERSION}.") } else { section };
    vstack(
        0.0,
        vec![
            text(format!("v{VERSION} Changelog")).size(14.0).weight(Weight::Medium).pad(15.0),
            divider(Color::WHITE.opacity(0.2)),
            markdown(&body).pad_edges(20.0, 20.0, 20.0, 20.0).scroll("changelog", 540.0),
        ],
    )
    .width(500.0)
}

/// `1` if `a` is newer than `b`, `-1` if older, `0` if equal. Ignores a `v` prefix.
pub fn compare_versions(a: &str, b: &str) -> i32 {
    let parts =
        |s: &str| -> Vec<u64> { s.trim_start_matches('v').split('.').map(|p| p.trim().parse().unwrap_or(0)).collect() };
    let (pa, pb) = (parts(a), parts(b));
    for i in 0..pa.len().max(pb.len()) {
        let (x, y) = (pa.get(i).copied().unwrap_or(0), pb.get(i).copied().unwrap_or(0));
        if x != y {
            return if x > y { 1 } else { -1 };
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;

    fn item(id: &str, pos: usize) -> WidgetItem {
        WidgetItem { id: id.into(), inline: Default::default(), instance_id: format!("{id}-{pos}") }
    }

    fn scopes_in_order(scene: &Scene) -> Vec<usize> {
        let mut v: Vec<(f64, usize)> = scene.hits.iter().filter_map(|h| h.scope.map(|s| (h.rect.x, s))).collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v.into_iter().map(|(_, s)| s).collect()
    }

    #[test]
    fn splits_left_and_right_and_pins_time_last() {
        let config = Config::default();
        let ids = ["default.spaces", "default.time", "spacer", "default.battery", "default.cpuram"];
        let items: Vec<WidgetItem> = ids.iter().enumerate().map(|(i, id)| item(id, i)).collect();
        let views: Vec<(usize, &WidgetItem, Node)> =
            items.iter().enumerate().map(|(i, it)| (i, it, text(&it.id).popup_on_tap())).collect();
        let theme = Theme::new(true);
        let node = compose(&config, &views, &Banner::default(), &theme, 25.0);
        let scene = render(&node, &FakeMeasure, Size::new(2000.0, 55.0), &Default::default(), Color::WHITE);
        assert_eq!(scopes_in_order(&scene), vec![0, 3, 4, 1]);
        let spaces = scene.hits.iter().find(|h| h.scope == Some(0)).unwrap();
        assert_eq!(spaces.rect.x, 25.0);
        let gear = scene.hits.iter().find(|h| h.action == Action::App(AppAction::ShowSettings)).unwrap();
        assert!(gear.rect.x + gear.rect.w <= 2000.0 - 25.0 + 0.5);
        assert!(gear.rect.x > 1900.0);
    }

    #[test]
    fn configurator_edits_id_list() {
        let entry = |id: &str| (id.to_owned(), toml::Table::new());
        let mut list: Vec<(String, toml::Table)> = ["a", "b", "c"].map(entry).to_vec();
        let ids = |l: &[(String, toml::Table)]| l.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
        configurator_apply(&mut list, msg::CFG_UP, 2);
        assert_eq!(ids(&list), ["a", "c", "b"]);
        configurator_apply(&mut list, msg::CFG_DOWN, 0);
        assert_eq!(ids(&list), ["c", "a", "b"]);
        configurator_apply(&mut list, msg::CFG_REMOVE, 1);
        assert_eq!(ids(&list), ["c", "b"]);
        configurator_apply(&mut list, msg::CFG_ADD, 0);
        assert_eq!(ids(&list), ["c", "b", "default.spaces"]);
        configurator_apply(&mut list, msg::CFG_UP, 0);
        assert_eq!(ids(&list), ["c", "b", "default.spaces"]);
    }

    #[test]
    fn version_compare_and_changelog_section() {
        assert_eq!(compare_versions("v1.10.0", "1.9.9"), 1);
        assert_eq!(compare_versions("1.2", "1.2.0"), 0);
        assert_eq!(compare_versions("1.2.0", "1.3"), -1);
        let log = "# Changelog\n\n## [2.0.0] - 2026\n- Rust\n\n## [1.9.1]\n- old";
        assert_eq!(changelog_section(log, "2.0.0"), "## [2.0.0] - 2026\n- Rust");
        assert_eq!(changelog_section(log, "3.0.0"), "");
    }
}
