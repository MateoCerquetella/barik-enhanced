//! `~/.barik-config.toml` parsing and in-place editing.
//!
//! Mirrors the Swift `ConfigModels` / `ConfigManager` contract so existing
//! user configs keep working unchanged.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use toml::{Table, Value};

pub const DEFAULT_CONFIG: &str = include_str!("default_config.toml");

/// Default bar height in points (Swift `Constants.menuBarHeight`).
pub const MENU_BAR_HEIGHT: f64 = 55.0;
/// Height of the native macOS menu bar, used for `height = "menu-bar"` until the
/// platform layer reports the real one (it differs per display and macOS version).
pub const NATIVE_MENU_BAR_HEIGHT: f64 = 24.0;

static MEASURED_MENU_BAR_HEIGHT: AtomicU64 = AtomicU64::new(0);

pub fn set_native_menu_bar_height(h: f64) {
    if h > 0.0 {
        MEASURED_MENU_BAR_HEIGHT.store(h.to_bits(), Ordering::Relaxed);
    }
}

pub fn native_menu_bar_height() -> f64 {
    match MEASURED_MENU_BAR_HEIGHT.load(Ordering::Relaxed) {
        0 => NATIVE_MENU_BAR_HEIGHT,
        bits => f64::from_bits(bits),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetItem {
    pub id: String,
    pub inline: Table,
    /// `"<id>-<position>"`, stable across reloads while the order is unchanged.
    pub instance_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Height {
    Default,
    MenuBar,
    Points(f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorMode {
    Main,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Foreground {
    pub height: Height,
    pub horizontal_padding: f64,
    pub widgets_background: bool,
    /// Material index 1...6.
    pub widgets_background_blur: u8,
    pub spacing: f64,
    pub system_status_reservation: Option<f64>,
}

impl Foreground {
    pub fn resolved_height(&self) -> f64 {
        match self.height {
            Height::Default => MENU_BAR_HEIGHT,
            Height::MenuBar => native_menu_bar_height(),
            Height::Points(v) => v,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Background {
    pub displayed: bool,
    pub height: Height,
    /// 1...7; 7 means a flat black wash instead of a blur.
    pub blur: u8,
}

impl Background {
    pub fn black(&self) -> bool {
        self.blur == 7
    }

    pub fn blur_radius(&self) -> f64 {
        match self.blur {
            1 => 12.0,
            2 => 18.0,
            3 => 26.0,
            4 => 36.0,
            5 => 48.0,
            _ => 60.0,
        }
    }

    /// `None` means the full screen height.
    pub fn resolved_height(&self) -> Option<f64> {
        match self.height {
            Height::Default => None,
            Height::MenuBar => Some(native_menu_bar_height()),
            Height::Points(v) => Some(v),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub theme: ThemeMode,
    pub yabai_path: String,
    pub aerospace_path: String,
    pub omniwm_path: String,
    pub foreground: Foreground,
    pub background: Background,
    pub position: Position,
    pub monitors: MonitorMode,
    pub displayed: Vec<WidgetItem>,
    /// The `[widgets]` table without `displayed`.
    pub widgets: Table,
}

impl Default for Config {
    fn default() -> Self {
        Config::parse("[widgets]\ndisplayed = []\n").expect("empty config parses")
    }
}

impl Config {
    pub fn parse(src: &str) -> Result<Config, String> {
        let root: Table = src.parse().map_err(|e: toml::de::Error| e.to_string())?;

        let mut widgets = match root.get("widgets") {
            Some(Value::Table(t)) => t.clone(),
            Some(_) => return Err("`widgets` must be a table".into()),
            None => return Err("missing [widgets] table".into()),
        };
        let displayed = match widgets.remove("displayed") {
            Some(Value::Array(items)) => {
                items.iter().enumerate().map(|(i, v)| parse_item(v, i)).collect::<Result<Vec<_>, _>>()?
            }
            Some(_) => return Err("`widgets.displayed` must be an array".into()),
            None => return Err("missing `widgets.displayed`".into()),
        };

        let exp = sub_table(&root, "experimental")?;
        let fg = sub_table(&exp, "foreground")?;
        let wbg = sub_table(&fg, "widgets-background")?;
        let bg = sub_table(&exp, "background")?;

        let foreground = Foreground {
            height: height(&fg, "height")?,
            horizontal_padding: num(&fg, "horizontal-padding")?.unwrap_or(25.0),
            widgets_background: boolean(&wbg, "displayed")?.unwrap_or(false),
            widgets_background_blur: num(&wbg, "blur")?.unwrap_or(1.0).clamp(1.0, 6.0) as u8,
            spacing: num(&fg, "spacing")?.unwrap_or(15.0),
            system_status_reservation: num(&fg, "system-status-reservation")?,
        };
        let background = Background {
            displayed: boolean(&bg, "displayed")?.unwrap_or(true),
            height: height(&bg, "height")?,
            blur: num(&bg, "blur")?.unwrap_or(1.0).clamp(1.0, 7.0) as u8,
        };
        let position = match string(&exp, "position")?.as_deref() {
            None | Some("top") => Position::Top,
            Some("bottom") => Position::Bottom,
            Some(other) => return Err(format!("invalid experimental.position `{other}`")),
        };
        let monitors = match string(&sub_table(&root, "monitors")?, "mode")?.as_deref() {
            None | Some("all") => MonitorMode::All,
            Some("main") => MonitorMode::Main,
            Some(other) => return Err(format!("invalid monitors.mode `{other}`")),
        };
        let theme = match string(&root, "theme")?.as_deref() {
            Some("dark") => ThemeMode::Dark,
            Some("light") => ThemeMode::Light,
            _ => ThemeMode::System,
        };

        Ok(Config {
            theme,
            yabai_path: tool_path(&root, "yabai", &["/opt/homebrew/bin/yabai", "/usr/local/bin/yabai"])?,
            aerospace_path: tool_path(
                &root,
                "aerospace",
                &["/opt/homebrew/bin/aerospace", "/usr/local/bin/aerospace"],
            )?,
            omniwm_path: tool_path(
                &root,
                "omniwm",
                &[
                    "/Applications/OmniWM.app/Contents/MacOS/omniwmctl",
                    "/opt/homebrew/bin/omniwmctl",
                    "/usr/local/bin/omniwmctl",
                ],
            )?,
            foreground,
            background,
            position,
            monitors,
            displayed,
            widgets,
        })
    }

    /// `[widgets.default.spaces]` style table for a dotted widget id.
    pub fn global_widget_config(&self, widget_id: &str) -> Table {
        let mut current = &self.widgets;
        for key in widget_id.split('.') {
            match current.get(key) {
                Some(Value::Table(t)) => current = t,
                _ => return Table::new(),
            }
        }
        current.clone()
    }

    /// Global widget table with the item's inline params layered on top.
    pub fn widget_config(&self, item: &WidgetItem) -> Table {
        let mut merged = self.global_widget_config(&item.id);
        for (k, v) in &item.inline {
            merged.insert(k.clone(), v.clone());
        }
        merged
    }

    /// Trailing space reserved for the native status icons.
    pub fn trailing_reservation(&self, narrowest_screen_width: f64) -> f64 {
        let hp = self.foreground.horizontal_padding;
        if let Some(r) = self.foreground.system_status_reservation {
            return hp.max(r);
        }
        if narrowest_screen_width < 1500.0 {
            hp.max(220.0)
        } else {
            hp
        }
    }
}

fn parse_item(v: &Value, position: usize) -> Result<WidgetItem, String> {
    let (id, inline) = match v {
        Value::String(s) => (s.clone(), Table::new()),
        Value::Table(t) if t.len() == 1 => {
            let (id, params) = t.iter().next().expect("len checked");
            match params {
                Value::Table(p) => (id.clone(), p.clone()),
                _ => return Err(format!("inline params for `{id}` must be a table")),
            }
        }
        _ => return Err("Uncorrect inline-table in [widgets.displayed]".into()),
    };
    Ok(WidgetItem { instance_id: format!("{id}-{position}"), id, inline })
}

fn sub_table(t: &Table, key: &str) -> Result<Table, String> {
    match t.get(key) {
        None => Ok(Table::new()),
        Some(Value::Table(s)) => Ok(s.clone()),
        Some(_) => Err(format!("`{key}` must be a table")),
    }
}

fn num(t: &Table, key: &str) -> Result<Option<f64>, String> {
    match t.get(key) {
        None => Ok(None),
        Some(Value::Integer(i)) => Ok(Some(*i as f64)),
        Some(Value::Float(f)) => Ok(Some(*f)),
        Some(_) => Err(format!("`{key}` must be a number")),
    }
}

fn boolean(t: &Table, key: &str) -> Result<Option<bool>, String> {
    match t.get(key) {
        None => Ok(None),
        Some(Value::Boolean(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("`{key}` must be true or false")),
    }
}

fn string(t: &Table, key: &str) -> Result<Option<String>, String> {
    match t.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

fn height(t: &Table, key: &str) -> Result<Height, String> {
    match t.get(key) {
        None => Ok(Height::Default),
        Some(Value::Integer(i)) => Ok(Height::Points(*i as f64)),
        Some(Value::Float(f)) => Ok(Height::Points(*f)),
        Some(Value::String(s)) if s == "default" => Ok(Height::Default),
        Some(Value::String(s)) if s == "menu-bar" => Ok(Height::MenuBar),
        Some(other) => Err(format!("Expected 'default', 'menu-bar' or a float value for `{key}`, but found {other}")),
    }
}

fn tool_path(root: &Table, tool: &str, candidates: &[&str]) -> Result<String, String> {
    if let Some(p) = string(&sub_table(root, tool)?, "path")? {
        return Ok(p);
    }
    Ok(candidates.iter().find(|p| Path::new(p).exists()).unwrap_or(&candidates[0]).to_string())
}

// MARK: typed lookups for widget tables

/// Looks up a dotted path (`"space.show-key"`) in a widget table.
pub fn lookup<'a>(t: &'a Table, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.').peekable();
    let mut current = t;
    while let Some(part) = parts.next() {
        let v = current.get(part)?;
        if parts.peek().is_none() {
            return Some(v);
        }
        current = v.as_table()?;
    }
    None
}

pub fn get_str<'a>(t: &'a Table, path: &str) -> Option<&'a str> {
    lookup(t, path)?.as_str()
}

pub fn get_bool(t: &Table, path: &str) -> Option<bool> {
    lookup(t, path)?.as_bool()
}

pub fn get_i64(t: &Table, path: &str) -> Option<i64> {
    lookup(t, path)?.as_integer()
}

/// Accepts both integers and floats.
pub fn get_f64(t: &Table, path: &str) -> Option<f64> {
    match lookup(t, path)? {
        Value::Integer(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

pub fn get_str_list(t: &Table, path: &str) -> Vec<String> {
    lookup(t, path)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

// MARK: files

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn candidate_paths() -> [PathBuf; 2] {
    let h = home();
    [h.join(".barik-config.toml"), h.join(".config/barik/config.toml")]
}

/// Existing config file, if any.
pub fn existing_path() -> Option<PathBuf> {
    candidate_paths().into_iter().find(|p| p.exists())
}

/// Existing config file, writing the default one when none exists.
pub fn find_or_create() -> Result<PathBuf, String> {
    if let Some(p) = existing_path() {
        return Ok(p);
    }
    let [path, _] = candidate_paths();
    std::fs::write(&path, DEFAULT_CONFIG).map_err(|e| format!("Error creating default config: {e}"))?;
    Ok(path)
}

/// Sets a value in the config file; the file watcher then reloads it.
pub fn edit_value(key: &str, value: &str, wrap_in_quotes: bool) -> Result<(), String> {
    edit_values(&[(key, value, wrap_in_quotes)])
}

/// Sets several `(key, value, wrap_in_quotes)` entries in one write.
pub fn edit_values(edits: &[(&str, &str, bool)]) -> Result<(), String> {
    rewrite(|src| edits.iter().fold(src.to_owned(), |acc, (k, v, q)| updated_toml_string(&acc, k, v, *q)))
}

/// Rewrites `widgets.displayed`, keeping inline params and the rest of the file.
pub fn write_displayed(items: &[(String, Table)]) -> Result<(), String> {
    rewrite(|src| replace_displayed(src, items))
}

/// Read-modify-write of the config file. The new content goes to a sibling
/// temp file that is then renamed over the original, so neither the file
/// watcher nor a crash can ever see a half-written config.
fn rewrite(edit: impl FnOnce(&str) -> String) -> Result<(), String> {
    let path = existing_path().ok_or("no config file")?;
    // Follow a symlinked config (dotfiles repos) so the link itself survives.
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let src = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("toml.barik-tmp");
    std::fs::write(&tmp, edit(&src)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

// MARK: in-place editing (keeps the user's comments and formatting)

/// Sets `key` (optionally dotted, `table.path.key`) to `new_value`.
pub fn updated_toml_string(original: &str, key: &str, new_value: &str, wrap_in_quotes: bool) -> String {
    let rendered = if wrap_in_quotes { format!("\"{new_value}\"") } else { new_value.to_owned() };
    let lines: Vec<&str> = original.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 3);

    if let Some((table_path, actual_key)) = key.rsplit_once('.') {
        let table_header = format!("[{table_path}]");
        let mut inside = false;
        let mut updated = false;
        let mut found = false;
        for line in lines {
            let trimmed = line.trim();
            // Headers can carry an inline comment (`[table] # note`).
            let header = trimmed.split('#').next().unwrap_or(trimmed).trim();
            if header.starts_with('[') && header.ends_with(']') {
                if inside && !updated {
                    out.push(format!("{actual_key} = {rendered}"));
                    updated = true;
                }
                inside = header == table_header;
                found |= inside;
                out.push(line.to_owned());
            } else {
                if inside && !updated && assigns(line, actual_key) {
                    out.push(format!("{actual_key} = {rendered}"));
                    updated = true;
                    continue;
                }
                out.push(line.to_owned());
            }
        }
        if found && inside && !updated {
            out.push(format!("{actual_key} = {rendered}"));
        }
        if !found {
            out.push(String::new());
            out.push(table_header);
            out.push(format!("{actual_key} = {rendered}"));
        }
    } else {
        let mut updated = false;
        for line in lines {
            if !line.trim().starts_with('#') && assigns(line, key) {
                out.push(format!("{key} = {rendered}"));
                updated = true;
                continue;
            }
            out.push(line.to_owned());
        }
        if !updated {
            out.push(format!("{key} = {rendered}"));
        }
    }
    out.join("\n")
}

/// `^key\s*=` on the untrimmed line, like the Swift regex.
fn assigns(line: &str, key: &str) -> bool {
    line.strip_prefix(key).is_some_and(|rest| rest.trim_start().starts_with('='))
}

/// Replaces the `displayed = [...]` array (possibly multi-line) with
/// `items`; entries with inline params are written as inline tables.
pub fn replace_displayed(content: &str, items: &[(String, Table)]) -> String {
    let entry = |(id, inline): &(String, Table)| {
        let key = Value::String(id.clone());
        if inline.is_empty() {
            key.to_string()
        } else {
            format!("{{ {key} = {} }}", Value::Table(inline.clone()))
        }
    };
    let array = format!("[\n    {}\n]", items.iter().map(entry).collect::<Vec<_>>().join(",\n    "));
    let mut lines: Vec<String> = content.split('\n').map(str::to_owned).collect();
    let (mut start, mut end) = (None, None);
    let mut depth: i64 = 0;
    let bracket_delta = |s: &str| s.matches('[').count() as i64 - s.matches(']').count() as i64;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if start.is_none() {
            if trimmed.starts_with("displayed") && trimmed.contains('[') {
                start = Some(i);
                depth = bracket_delta(trimmed);
                if depth <= 0 {
                    end = Some(i);
                    break;
                }
            }
        } else {
            depth += bracket_delta(trimmed);
            if depth <= 0 {
                end = Some(i);
                break;
            }
        }
    }
    if let (Some(s), Some(e)) = (start, end) {
        lines.splice(s..=e, [format!("displayed = {array}")]);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_parses() {
        let c = Config::parse(DEFAULT_CONFIG).unwrap();
        assert_eq!(c.displayed.len(), 10);
        assert_eq!(c.displayed[0].id, "default.spaces");
        assert_eq!(c.displayed[0].instance_id, "default.spaces-0");
        assert_eq!(c.theme, ThemeMode::System);
        assert_eq!(c.foreground.resolved_height(), 55.0);
        assert_eq!(c.foreground.spacing, 15.0);
        assert_eq!(c.foreground.horizontal_padding, 25.0);
        assert!(c.background.displayed);
        assert_eq!(c.position, Position::Top);
        assert_eq!(c.monitors, MonitorMode::All);
    }

    #[test]
    fn widget_config_merges_global_and_inline() {
        let c = Config::parse(
            r#"
[widgets]
displayed = ["default.spaces", { "default.time" = { format = "HH:mm", time-zone = "UTC" } }]
[widgets.default.spaces]
space.show-key = true
window.title.max-length = 50
[widgets.default.time]
format = "E d, J:mm"
calendar.format = "J:mm"
"#,
        )
        .unwrap();
        let spaces = c.widget_config(&c.displayed[0]);
        assert_eq!(get_bool(&spaces, "space.show-key"), Some(true));
        assert_eq!(get_i64(&spaces, "window.title.max-length"), Some(50));
        let time = c.widget_config(&c.displayed[1]);
        assert_eq!(get_str(&time, "format"), Some("HH:mm"));
        assert_eq!(get_str(&time, "time-zone"), Some("UTC"));
        assert_eq!(get_str(&time, "calendar.format"), Some("J:mm"));
        assert_eq!(c.displayed[1].instance_id, "default.time-1");
    }

    #[test]
    fn rejects_missing_widgets_and_bad_height() {
        assert!(Config::parse("theme = \"dark\"").is_err());
        assert!(Config::parse("[widgets]\ndisplayed=[]\n[experimental.foreground]\nheight=\"huge\"").is_err());
        assert!(Config::parse("[widgets]\ndisplayed=[{a=1,b=2}]").is_err());
    }

    #[test]
    fn parses_experimental_values() {
        let c = Config::parse(
            r#"
theme = "dark"
[monitors]
mode = "main"
[experimental]
position = "bottom"
[experimental.foreground]
height = "menu-bar"
spacing = 8
widgets-background = { displayed = true, blur = 9 }
[experimental.background]
blur = 7
height = 40.5
[widgets]
displayed = []
"#,
        )
        .unwrap();
        assert_eq!(c.theme, ThemeMode::Dark);
        assert_eq!(c.monitors, MonitorMode::Main);
        assert_eq!(c.position, Position::Bottom);
        assert_eq!(c.foreground.resolved_height(), NATIVE_MENU_BAR_HEIGHT);
        assert_eq!(c.foreground.spacing, 8.0);
        assert_eq!(c.foreground.widgets_background_blur, 6);
        assert!(c.background.black());
        assert_eq!(c.background.resolved_height(), Some(40.5));
    }

    #[test]
    fn trailing_reservation_rules() {
        let mut c = Config::default();
        assert_eq!(c.trailing_reservation(1440.0), 220.0);
        assert_eq!(c.trailing_reservation(1728.0), 25.0);
        c.foreground.system_status_reservation = Some(90.0);
        assert_eq!(c.trailing_reservation(1440.0), 90.0);
    }

    #[test]
    fn update_dotted_key_in_existing_table_with_header_comment() {
        let src = "[experimental.background] # blur\nblur = 3\n\n[widgets]\ndisplayed = []";
        let out = updated_toml_string(src, "experimental.background.displayed", "false", false);
        assert_eq!(out, "[experimental.background] # blur\nblur = 3\n\ndisplayed = false\n[widgets]\ndisplayed = []");
        let out = updated_toml_string(&out, "experimental.background.blur", "1", false);
        assert!(out.contains("blur = 1\n") && !out.contains("blur = 3"));
    }

    #[test]
    fn update_appends_missing_table_and_root_key() {
        let out = updated_toml_string("theme = \"dark\"", "widgets.default.time.format", "HH", true);
        assert_eq!(out, "theme = \"dark\"\n\n[widgets.default.time]\nformat = \"HH\"");
        let out = updated_toml_string("# theme = \"x\"\ntheme = \"dark\"", "theme", "light", true);
        assert_eq!(out, "# theme = \"x\"\ntheme = \"light\"");
        assert_eq!(updated_toml_string("a = 1", "theme", "x", true), "a = 1\ntheme = \"x\"");
    }

    #[test]
    fn replace_multiline_displayed() {
        let src = "[widgets]\ndisplayed = [ # bar\n  \"a\",\n  \"b\"\n]\n[widgets.default.a]\nx = 1";
        let out = replace_displayed(src, &[("b".into(), Table::new()), ("a".into(), Table::new())]);
        assert_eq!(out, "[widgets]\ndisplayed = [\n    \"b\",\n    \"a\"\n]\n[widgets.default.a]\nx = 1");
        assert!(Config::parse(&out).is_ok());
    }

    #[test]
    fn replace_displayed_keeps_inline_params() {
        let src = "[widgets]\ndisplayed = [\"a\", { \"default.time\" = { format = \"HH:mm\" } }]";
        let c = Config::parse(src).unwrap();
        let items: Vec<(String, Table)> = c.displayed.iter().rev().map(|d| (d.id.clone(), d.inline.clone())).collect();
        let out = Config::parse(&replace_displayed(src, &items)).unwrap();
        assert_eq!(out.displayed[0].id, "default.time");
        assert_eq!(get_str(&out.displayed[0].inline, "format"), Some("HH:mm"));
        assert_eq!(out.displayed[1].id, "a");
    }
}
