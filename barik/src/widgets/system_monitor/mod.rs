//! CPU & RAM widget, Network Activity widget and the shared System Monitor
//! popup (Swift `SystemMonitor/`).
//!
//! Both widgets read one process-wide [`Monitor`], like the Swift singleton:
//! a single 1 Hz poller that exists only while at least one of them is
//! displayed. `ps` runs only while a System Monitor popup is open.

mod probe;
mod stats;

use super::*;
use crate::config;
use crate::poll::Poller;
use crate::theme::rgba;
use stats::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Weak;
use std::time::{Duration, Instant};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
const KILL_CONFIRM_WINDOW: Duration = Duration::from_secs(3);

const POPUP_PADDING: f64 = 16.0;
const POPUP_INNER_W: f64 = 320.0 - 2.0 * POPUP_PADDING;
const POPUP_MAX_H: f64 = 640.0;

const NEON: Color = rgba(0.30, 1.00, 0.45, 1.0);
const NEON_CYAN: Color = rgba(0.25, 0.85, 1.00, 1.0);
const SECONDARY: Color = rgba(1.0, 1.0, 1.0, 0.55);
const TERTIARY: Color = rgba(1.0, 1.0, 1.0, 0.25);

// MARK: sampler

struct Sampler {
    stats: Stats,
    prev_cpu: Option<Vec<CpuTicks>>,
    prev_net: NetCounters,
    last_net: Instant,
    tick: u64,
    cpu_seeded: bool,
    ram_seeded: bool,
}

impl Sampler {
    fn new(now: Instant) -> Sampler {
        Sampler {
            stats: Stats::default(),
            prev_cpu: None,
            prev_net: NetCounters::new(),
            last_net: now,
            tick: 0,
            cpu_seeded: false,
            ram_seeded: false,
        }
    }

    fn apply_cpu(&mut self, ticks: Option<Vec<CpuTicks>>) {
        let Some(cur) = ticks else {
            let s = &mut self.stats;
            (s.cpu_load, s.user_load, s.system_load, s.idle_load) = (0.0, 0.0, 0.0, 100.0);
            return;
        };
        if let Some(split) = self.prev_cpu.as_deref().and_then(|prev| cpu_split(prev, &cur)) {
            let s = &mut self.stats;
            s.user_load = split.user;
            s.system_load = split.system;
            s.idle_load = split.idle;
            s.cpu_load = split.total();
            seed_or_push(&mut s.cpu_history, &mut self.cpu_seeded, s.cpu_load);
        }
        self.prev_cpu = Some(cur);
    }

    fn apply_memory(&mut self, mem: Option<Memory>) {
        let s = &mut self.stats;
        let Some(m) = mem else {
            (s.ram_usage, s.total_ram, s.active_ram, s.wired_ram, s.compressed_ram) = (0.0, 0.0, 0.0, 0.0, 0.0);
            return;
        };
        s.ram_usage = m.usage;
        s.total_ram = m.total_gb;
        s.active_ram = m.active_gb;
        s.wired_ram = m.wired_gb;
        s.compressed_ram = m.compressed_gb;
        seed_or_push(&mut s.ram_history, &mut self.ram_seeded, m.usage);
    }

    fn apply_net(&mut self, counters: Option<NetCounters>, now: Instant) {
        let Some(cur) = counters else { return };
        let dt = now.duration_since(self.last_net).as_secs_f64();
        if let Some((up, down)) = net_speeds(&self.prev_net, &cur, dt) {
            let s = &mut self.stats;
            s.upload = up;
            s.download = down;
            push_history(&mut s.upload_history, up);
            push_history(&mut s.download_history, down);
        }
        self.prev_net = cur;
        self.last_net = now;
    }

    fn apply_processes(&mut self, all: Vec<TopProcess>) {
        if all.is_empty() {
            return;
        }
        (self.stats.top_cpu, self.stats.top_ram) = top_processes(&all);
    }

    fn sample(&mut self, live: bool, force_processes: bool) {
        self.tick += 1;
        self.apply_net(probe::net_counters(), Instant::now());
        self.apply_cpu(probe::cpu_ticks());
        self.apply_memory(probe::memory());
        // `ps` is a subprocess: popup only, every other tick.
        if force_processes || (live && self.tick.is_multiple_of(2)) {
            self.apply_processes(probe::processes());
        }
    }
}

/// The first sample fills the whole history so the trace starts flat at the
/// current value instead of ramping up from zero.
fn seed_or_push(history: &mut Vec<f64>, seeded: &mut bool, value: f64) {
    if *seeded {
        push_history(history, value);
    } else {
        history.iter_mut().for_each(|v| *v = value);
        *seeded = true;
    }
}

// MARK: shared monitor

struct Monitor {
    stats: Shared<Stats>,
    live_clients: Arc<AtomicUsize>,
    refresh_processes: Arc<AtomicBool>,
    poller: Poller,
}

static MONITOR: Mutex<Weak<Monitor>> = Mutex::new(Weak::new());

impl Monitor {
    fn acquire() -> Arc<Monitor> {
        let mut slot = MONITOR.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = slot.upgrade() {
            return m;
        }
        let m = Arc::new(Monitor::start());
        *slot = Arc::downgrade(&m);
        m
    }

    fn start() -> Monitor {
        let stats = Shared::new(Stats::default());
        let live_clients = Arc::new(AtomicUsize::new(0));
        let refresh_processes = Arc::new(AtomicBool::new(false));
        let (s, live, refresh) = (stats.clone(), live_clients.clone(), refresh_processes.clone());
        let mut sampler = Sampler::new(Instant::now());
        let poller = Poller::spawn(
            "system-monitor",
            || SAMPLE_INTERVAL,
            move || {
                let force = refresh.swap(false, Ordering::AcqRel);
                sampler.sample(live.load(Ordering::Acquire) > 0, force);
                s.set(sampler.stats.clone());
            },
        );
        Monitor { stats, live_clients, refresh_processes, poller }
    }

    /// Popup opened: refresh everything now, including the process list.
    fn begin_live(&self) {
        self.live_clients.fetch_add(1, Ordering::AcqRel);
        self.refresh_processes.store(true, Ordering::Release);
        self.poller.poke();
    }

    fn end_live(&self) {
        let _ = self.live_clients.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
    }

    /// SIGTERM; the list refreshes on the next 1 s tick. False for protected
    /// PIDs or when the signal cannot be delivered (root-owned).
    fn kill(&self, pid: i32) -> bool {
        // SAFETY: plain syscall.
        if pid <= 1 || unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
            return false;
        }
        self.refresh_processes.store(true, Ordering::Release);
        true
    }
}

// MARK: popup state shared by both widgets

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Metric {
    Cpu,
    Ram,
}

impl Metric {
    fn label(self) -> &'static str {
        match self {
            Metric::Cpu => "CPU",
            Metric::Ram => "RAM",
        }
    }
}

/// One widget's handle on the monitor plus its popup's local state.
struct Client {
    monitor: Arc<Monitor>,
    metric: Metric,
    kill_candidate: Option<(i32, Instant)>,
    live: bool,
}

impl Client {
    fn new() -> Client {
        Client { monitor: Monitor::acquire(), metric: Metric::Cpu, kill_candidate: None, live: false }
    }

    fn stats(&self) -> Stats {
        self.monitor.stats.lock().clone()
    }

    fn pending_kill(&self) -> Option<i32> {
        self.kill_candidate.filter(|(_, at)| at.elapsed() < KILL_CONFIRM_WINDOW).map(|(pid, _)| pid)
    }

    fn popup(&self) -> Node {
        popup_view(&self.stats(), self.metric, self.pending_kill(), &local_clock())
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        match name {
            "metric" => {
                self.metric = if arg.str() == "RAM" { Metric::Ram } else { Metric::Cpu };
            }
            "kill" => {
                let pid = arg.num() as i32;
                if self.pending_kill() == Some(pid) {
                    self.monitor.kill(pid);
                    self.kill_candidate = None;
                } else {
                    self.kill_candidate = Some((pid, Instant::now()));
                }
            }
            _ => return,
        }
        crate::sys::invalidate();
    }

    fn popup_visibility(&mut self, open: bool) {
        if open == self.live {
            return;
        }
        self.live = open;
        if open {
            self.monitor.begin_live();
        } else {
            self.monitor.end_live();
            self.kill_candidate = None;
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if self.live {
            self.monitor.end_live();
        }
    }
}

fn local_clock() -> String {
    // SAFETY: time/localtime_r with valid out-params.
    unsafe {
        let mut t: libc::time_t = 0;
        libc::time(&mut t);
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        clock_text(tm.tm_hour as u32, tm.tm_min as u32)
    }
}

// MARK: widgets

struct CpuRamSettings {
    show_icon: bool,
    cpu_warning: f64,
    cpu_critical: f64,
    ram_warning: f64,
    ram_critical: f64,
}

impl CpuRamSettings {
    fn from(cfg: &Table) -> CpuRamSettings {
        let level = |key: &str, default: f64| config::get_f64(cfg, key).unwrap_or(default);
        CpuRamSettings {
            show_icon: config::get_bool(cfg, "show-icon").unwrap_or(false),
            cpu_warning: level("cpu-warning-level", 70.0),
            cpu_critical: level("cpu-critical-level", 90.0),
            ram_warning: level("ram-warning-level", 70.0),
            ram_critical: level("ram-critical-level", 90.0),
        }
    }
}

pub fn create_cpuram(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    Box::new(CpuRamWidget { settings: CpuRamSettings::from(cfg), client: Client::new() })
}

pub fn create_network_activity(_cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    Box::new(NetworkActivityWidget { client: Client::new() })
}

struct CpuRamWidget {
    settings: CpuRamSettings,
    client: Client,
}

impl Widget for CpuRamWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let s = self.client.stats();
        bar_item(cpuram_bar(&s, &self.settings, cx.theme.foreground_outside), cx).popup_on_tap().tooltip(format!(
            "CPU {}% · RAM {}%",
            whole(s.cpu_load),
            whole(s.ram_usage)
        ))
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        Some(self.client.popup())
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        self.client.on_action(name, arg);
    }

    fn popup_visibility(&mut self, open: bool) {
        self.client.popup_visibility(open);
    }
}

struct NetworkActivityWidget {
    client: Client,
}

impl Widget for NetworkActivityWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let s = self.client.stats();
        bar_item(network_bar(&s), cx).popup_on_tap().tooltip(format!(
            "NET I/O · ↑ {} ↓ {}",
            full_speed(s.upload),
            full_speed(s.download)
        ))
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        Some(self.client.popup())
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        self.client.on_action(name, arg);
    }

    fn popup_visibility(&mut self, open: bool) {
        self.client.popup_visibility(open);
    }
}

// MARK: bar views

fn fixed_w(n: Node, w: f64, align: Align) -> Node {
    n.frame_spec(FrameSpec { w: Some(w), align_h: align, ..Default::default() })
}

/// Swift `LiveTrace`: a stroke-only waveform. `scale` fixes the maximum
/// (percentages); without it the trace scales to its own peak.
fn live_trace(values: Vec<f64>, color: Color, scale: Option<f64>) -> Node {
    let peak = scale.unwrap_or_else(|| values.iter().copied().fold(0.0, f64::max)).max(0.05);
    Node::Chart { values, max: peak, w: 34.0, h: 8.0, color, fill: false }
}

fn threshold_color(value: f64, warning: f64, critical: f64, normal: Color) -> Color {
    if value >= critical {
        Color::RED
    } else if value >= warning {
        Color::YELLOW
    } else {
        normal
    }
}

fn cpuram_bar(s: &Stats, cfg: &CpuRamSettings, neutral: Color) -> Node {
    let channel = |title: &str, value: f64, history: &[f64], color: Color| {
        hstack(
            4.0,
            vec![
                fixed_w(
                    text(title).size(8.0).weight(Weight::Bold).mono().color(color.opacity(0.65)),
                    23.0,
                    Align::Start,
                ),
                fixed_w(
                    text(format!("{}%", whole(value))).size(9.0).weight(Weight::Semibold).mono().color(color),
                    30.0,
                    Align::End,
                ),
                live_trace(tail(history, TRACE_LEN), color, Some(100.0)),
            ],
        )
    };
    let cpu_color = threshold_color(s.cpu_load, cfg.cpu_warning, cfg.cpu_critical, neutral);
    let ram_color = threshold_color(s.ram_usage, cfg.ram_warning, cfg.ram_critical, neutral);
    hstack(
        6.0,
        vec![
            symbol("cpu").size(12.0).weight(Weight::Medium).color(neutral.opacity(0.8)).when(cfg.show_icon),
            vstack(
                3.0,
                vec![
                    channel("CPU", s.cpu_load, &s.cpu_history, cpu_color),
                    channel("RAM", s.ram_usage, &s.ram_history, ram_color),
                ],
            )
            .align(Align::Start),
        ],
    )
    .pad_edges(4.0, 7.0, 4.0, 7.0)
}

fn network_bar(s: &Stats) -> Node {
    let channel = |glyph: &str, speed: f64, history: &[f64], color: Color| {
        let active = speed > 0.001;
        hstack(
            4.0,
            vec![
                text(glyph).size(7.0).weight(Weight::Bold).mono().color(color.opacity(if active { 1.0 } else { 0.35 })),
                fixed_w(
                    text(compact_speed(speed)).size(9.0).weight(Weight::Semibold).mono().color(color),
                    44.0,
                    Align::Start,
                ),
                live_trace(tail(history, TRACE_LEN), color, None),
            ],
        )
    };
    vstack(
        3.0,
        vec![channel("▲", s.upload, &s.upload_history, NEON), channel("▼", s.download, &s.download_history, NEON_CYAN)],
    )
    .align(Align::Start)
    .pad_edges(4.0, 7.0, 4.0, 7.0)
}

// MARK: popup

fn level_color(v: f64) -> Color {
    match whole(v) {
        n if n >= 90 => Color::RED,
        n if n >= 70 => Color::YELLOW,
        _ => Color::GREEN,
    }
}

fn live_badge(label: &str, dot: f64, opacity: f64) -> Node {
    hstack(
        4.0,
        vec![
            circle(dot, Color::GREEN),
            text(label).size(9.0).weight(Weight::Bold).mono().color(Color::GREEN.opacity(opacity)),
        ],
    )
}

fn section_divider() -> Node {
    divider(Color::GRAY.opacity(0.3))
}

/// Swift `CPUChart`/`RAMChart` on its dark rounded plate.
fn chart_plate(data: &[f64], color: Color) -> Node {
    zstack(vec![
        Node::Shape {
            shape: Shape::Rounded(8.0),
            fill: Color::BLACK.opacity(0.3),
            stroke: None,
            w: None,
            h: Some(60.0),
        },
        chart(data.to_vec(), 100.0, POPUP_INNER_W - 16.0, 50.0, color).pad_h(8.0),
    ])
}

fn stat_column(label: &str, value: f64) -> Node {
    vstack(
        2.0,
        vec![
            text(label).size(10.0).color(Color::GRAY),
            text(format!("{}%", whole(value))).size(10.0).weight(Weight::Medium).color(Color::WHITE),
        ],
    )
    .align(Align::Start)
}

fn memory_bar(label: &str, value: f64, total: f64, color: Color) -> Node {
    let pct = if total > 0.0 { value / total * 100.0 } else { 0.0 };
    let bar =
        |fill: Color, w: Option<f64>| Node::Shape { shape: Shape::Rounded(3.0), fill, stroke: None, w, h: Some(6.0) };
    hstack(
        8.0,
        vec![
            fixed_w(text(label).size(10.0).color(Color::GRAY), 70.0, Align::Start),
            Node::ZStack {
                align_h: Align::Start,
                align_v: Align::Center,
                children: vec![bar(Color::GRAY.opacity(0.2), None), bar(color, Some((pct * 1.5).max(2.0)))],
            },
            fixed_w(text(format!("{value:.1} GB")).size(10.0).color(Color::WHITE), 50.0, Align::End),
        ],
    )
}

fn io_channel(label: &str, glyph: &str, speed: f64, history: &[f64], color: Color) -> Node {
    let peak = history.iter().copied().fold(0.0, f64::max).max(0.05);
    vstack(
        6.0,
        vec![
            hstack(
                6.0,
                vec![
                    text(glyph).size(9.0).weight(Weight::Bold).mono(),
                    text(label).size(10.0).weight(Weight::Bold).mono().color(Color::WHITE.opacity(0.7)),
                    spacer(),
                    text(full_speed(speed)).size(12.0).weight(Weight::Semibold).mono(),
                ],
            )
            .fg(color),
            chart(history.to_vec(), peak, POPUP_INNER_W - 20.0, 26.0, color),
        ],
    )
    .align(Align::Start)
    .pad_edges(8.0, 10.0, 8.0, 10.0)
    .bg(color.opacity(0.06), Shape::Rounded(6.0))
    .border(color.opacity(0.18), 1.0, Shape::Rounded(6.0))
}

fn popup_view(s: &Stats, metric: Metric, kill_candidate: Option<i32>, clock: &str) -> Node {
    let cpu_color = level_color(s.cpu_load);
    let ram_color = level_color(s.ram_usage);

    let header = hstack(
        8.0,
        vec![
            symbol("cpu").size(17.0).color(Color::WHITE),
            text("System Monitor").size(17.0).weight(Weight::Semibold).color(Color::WHITE),
            spacer(),
            live_badge("LIVE 1s", 5.0, 0.85),
            text(clock).size(10.0).color(Color::GRAY),
        ],
    );

    let cpu = vstack(
        12.0,
        vec![
            hstack(
                8.0,
                vec![
                    text("CPU Usage").size(13.0).weight(Weight::Semibold).color(Color::WHITE),
                    spacer(),
                    text(format!("{}%", whole(s.cpu_load))).size(15.0).weight(Weight::Bold).color(cpu_color),
                ],
            ),
            chart_plate(&s.cpu_history, cpu_color),
            hstack(
                16.0,
                vec![
                    stat_column("User", s.user_load),
                    stat_column("System", s.system_load),
                    stat_column("Idle", s.idle_load),
                    spacer(),
                ],
            ),
        ],
    )
    .align(Align::Start);

    let ram = vstack(
        12.0,
        vec![
            hstack(
                8.0,
                vec![
                    text("Memory Usage").size(13.0).weight(Weight::Semibold).color(Color::WHITE),
                    spacer(),
                    vstack(
                        2.0,
                        vec![
                            text(format!("{}%", whole(s.ram_usage))).size(15.0).weight(Weight::Bold).color(ram_color),
                            text(format!("{:.1} GB", s.used_ram())).size(10.0).color(Color::GRAY),
                        ],
                    )
                    .align(Align::End),
                ],
            ),
            chart_plate(&s.ram_history, ram_color),
            vstack(
                6.0,
                vec![
                    memory_bar("Active", s.active_ram, s.total_ram, Color::BLUE),
                    memory_bar("Wired", s.wired_ram, s.total_ram, Color::ORANGE),
                    memory_bar("Compressed", s.compressed_ram, s.total_ram, Color::PURPLE),
                ],
            ),
        ],
    )
    .align(Align::Start);

    let net = vstack(
        12.0,
        vec![
            hstack(
                8.0,
                vec![
                    text("NET I/O").size(13.0).weight(Weight::Bold).mono().color(Color::WHITE),
                    spacer(),
                    live_badge("LIVE · 1s", 4.0, 0.8),
                ],
            ),
            io_channel("TX", "▲", s.upload, &s.upload_history, Color::GREEN),
            io_channel("RX", "▼", s.download, &s.download_history, Color::CYAN),
        ],
    )
    .align(Align::Start);

    vstack(
        20.0,
        vec![
            header,
            cpu,
            section_divider(),
            ram,
            section_divider(),
            net,
            section_divider(),
            top_process_section(&s.top_cpu, &s.top_ram, metric, kill_candidate),
        ],
    )
    .align(Align::Start)
    .width(POPUP_INNER_W)
    .scroll("system-monitor", POPUP_MAX_H)
    .pad(POPUP_PADDING)
}

/// Stand-in for the segmented `Picker`: two tappable segments, 96pt wide.
fn metric_picker(selected: Metric) -> Node {
    let segment = |m: Metric| {
        let on = m == selected;
        text(m.label())
            .size(11.0)
            .weight(if on { Weight::Semibold } else { Weight::Regular })
            .color(if on { Color::WHITE } else { SECONDARY })
            .frame(46.0, 18.0)
            .bg(if on { Color::WHITE.opacity(0.25) } else { Color::CLEAR }, Shape::Rounded(5.0))
            .msg("metric", Arg::Str(m.label().into()))
    };
    hstack(0.0, vec![segment(Metric::Cpu), segment(Metric::Ram)])
        .pad(2.0)
        .bg(Color::WHITE.opacity(0.1), Shape::Rounded(6.0))
}

fn process_row(p: &TopProcess, metric: Metric, kill_candidate: Option<i32>) -> Node {
    let armed = kill_candidate == Some(p.pid);
    let value = match metric {
        Metric::Cpu => format!("{:.1}%", p.cpu_percent),
        Metric::Ram => p.memory_text(),
    };
    hstack(
        7.0,
        vec![
            fixed_w(text(p.pid.to_string()).size(9.0).mono().color(TERTIARY), 34.0, Align::End),
            text(p.name.clone()).size(10.0).mono().color(Color::WHITE),
            Node::Spacer(4.0),
            fixed_w(
                text(value).size(10.0).weight(Weight::Semibold).mono().color(if metric == Metric::Cpu {
                    Color::GREEN
                } else {
                    Color::CYAN
                }),
                62.0,
                Align::End,
            ),
            text(if armed { "KILL?" } else { "✕" })
                .size(9.0)
                .weight(Weight::Bold)
                .mono()
                .color(if armed { Color::RED } else { Color::GRAY })
                .frame(36.0, 16.0)
                .msg("kill", Arg::Num(p.pid as f64))
                .tooltip(format!("Send SIGTERM to {} ({})", p.name, p.pid)),
        ],
    )
    .pad_edges(4.0, 8.0, 4.0, 8.0)
}

/// Swift `TopProcessSection`: top consumers with a two-step kill control.
fn top_process_section(cpu: &[TopProcess], ram: &[TopProcess], metric: Metric, kill_candidate: Option<i32>) -> Node {
    let shown = if metric == Metric::Cpu { cpu } else { ram };
    let list = if shown.is_empty() {
        text("Sampling processes...").size(10.0).mono().color(SECONDARY).fill_w(Align::Start).pad_v(8.0)
    } else {
        let mut rows = Vec::with_capacity(shown.len() * 2);
        for (i, p) in shown.iter().enumerate() {
            if i > 0 {
                rows.push(divider(Color::WHITE.opacity(0.06)));
            }
            rows.push(process_row(p, metric, kill_candidate));
        }
        vstack(0.0, rows).bg(Color::WHITE.opacity(0.04), Shape::Rounded(8.0)).clip()
    };
    vstack(
        10.0,
        vec![
            hstack(
                8.0,
                vec![
                    text("TOP CONSUMERS").size(13.0).weight(Weight::Bold).mono().color(Color::WHITE),
                    spacer(),
                    metric_picker(metric),
                ],
            ),
            list,
            text("Press ✕ twice to send SIGTERM. Unsaved work in that app may be lost.")
                .size(9.0)
                .color(TERTIARY)
                .lines(0),
        ],
    )
    .align(Align::Start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::FakeMeasure;

    fn render_at(node: &Node, w: f64) -> Scene {
        render(node, &FakeMeasure, Size::new(w, INF), &ScrollOffsets::new(), Color::WHITE)
    }

    fn texts(scene: &Scene) -> Vec<String> {
        scene
            .draws
            .iter()
            .filter_map(|d| match d {
                Draw::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn sample_processes() -> Vec<TopProcess> {
        vec![
            TopProcess {
                pid: 501,
                name: "Google Chrome Helper".into(),
                cpu_percent: 42.5,
                memory_bytes: 1_610_612_736,
            },
            TopProcess { pid: 733, name: "WindowServer".into(), cpu_percent: 12.0, memory_bytes: 402_653_184 },
            TopProcess { pid: 918, name: "opencode".into(), cpu_percent: 3.4, memory_bytes: 998_244_352 },
        ]
    }

    // Port of SystemMonitorRenderingTests.testTopProcessSectionRendersBothMetrics.
    #[test]
    fn top_process_section_renders_both_metrics() {
        let procs = sample_processes();
        let cpu = render_at(&top_process_section(&procs, &procs, Metric::Cpu, None).pad(12.0).width(320.0), 320.0);
        let t = texts(&cpu);
        for s in ["TOP CONSUMERS", "CPU", "RAM", "501", "Google Chrome Helper", "42.5%", "12.0%", "3.4%"] {
            assert!(t.contains(&s.to_string()), "missing {s}");
        }
        assert_eq!(t.iter().filter(|s| *s == "✕").count(), 3);
        assert_eq!(cpu.size.w, 320.0);
        assert!(cpu.size.h > 100.0);

        let ram = render_at(&top_process_section(&procs, &procs, Metric::Ram, Some(733)), 296.0);
        let t = texts(&ram);
        for s in ["1.5 GB", "384 MB", "952 MB", "KILL?"] {
            assert!(t.contains(&s.to_string()), "missing {s}");
        }
        assert!(!t.contains(&"42.5%".to_string()));
        let kills: Vec<_> = ram.hits.iter().filter(|h| matches!(h.action, Action::Msg("kill", _))).collect();
        assert_eq!(kills.len(), 3);
        assert_eq!(kills[1].action, Action::Msg("kill", Arg::Num(733.0)));
        assert_eq!(ram.tooltips[0].text, "Send SIGTERM to Google Chrome Helper (501)");
    }

    #[test]
    fn empty_process_list_shows_sampling_hint() {
        let s = render_at(&top_process_section(&[], &[], Metric::Cpu, None), 288.0);
        assert!(texts(&s).contains(&"Sampling processes...".to_string()));
    }

    #[test]
    fn two_taps_kill_and_metric_switches() {
        let mut c =
            Client { monitor: Arc::new(Monitor::start()), metric: Metric::Cpu, kill_candidate: None, live: false };
        c.on_action("metric", &Arg::Str("RAM".into()));
        assert_eq!(c.metric, Metric::Ram);
        // pid 1 is protected, so the second tap clears the candidate without signalling.
        c.on_action("kill", &Arg::Num(1.0));
        assert_eq!(c.pending_kill(), Some(1));
        c.on_action("kill", &Arg::Num(1.0));
        assert_eq!(c.pending_kill(), None);
        c.on_action("kill", &Arg::Num(1.0));
        c.kill_candidate = Some((1, Instant::now() - KILL_CONFIRM_WINDOW));
        assert_eq!(c.pending_kill(), None);
    }

    #[test]
    fn popup_visibility_balances_live_clients() {
        let mut c =
            Client { monitor: Arc::new(Monitor::start()), metric: Metric::Cpu, kill_candidate: None, live: false };
        c.popup_visibility(true);
        c.popup_visibility(true);
        assert_eq!(c.monitor.live_clients.load(Ordering::SeqCst), 1);
        c.popup_visibility(false);
        c.popup_visibility(false);
        assert_eq!(c.monitor.live_clients.load(Ordering::SeqCst), 0);
        c.popup_visibility(true);
        let m = c.monitor.clone();
        drop(c);
        assert_eq!(m.live_clients.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn widgets_share_one_monitor() {
        let a = Monitor::acquire();
        let b = Monitor::acquire();
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn sampler_seeds_cpu_history_then_rolls() {
        let mut s = Sampler::new(Instant::now());
        s.apply_cpu(Some(vec![[0, 0, 0, 0]]));
        assert_eq!(s.stats.cpu_load, 0.0);
        s.apply_cpu(Some(vec![[30, 10, 60, 0]]));
        assert_eq!(s.stats.cpu_load, 40.0);
        assert!(s.stats.cpu_history.iter().all(|v| *v == 40.0));
        s.apply_cpu(Some(vec![[40, 10, 150, 0]]));
        assert_eq!(s.stats.cpu_load, 10.0);
        assert_eq!(s.stats.cpu_history.len(), HISTORY_LEN);
        assert_eq!(s.stats.cpu_history[HISTORY_LEN - 1], 10.0);
        assert_eq!(s.stats.cpu_history[HISTORY_LEN - 2], 40.0);
        s.apply_cpu(None);
        assert_eq!((s.stats.cpu_load, s.stats.idle_load), (0.0, 100.0));
    }

    #[test]
    fn sampler_network_needs_a_previous_sample() {
        let t0 = Instant::now();
        let mut s = Sampler::new(t0);
        let mib = 1024 * 1024;
        s.apply_net(Some([("en0".to_string(), (0, 0))].into()), t0 + Duration::from_secs(1));
        assert_eq!(s.stats.download, 0.0);
        s.apply_net(Some([("en0".to_string(), (2 * mib, mib))].into()), t0 + Duration::from_secs(2));
        assert_eq!((s.stats.upload, s.stats.download), (1.0, 2.0));
        assert_eq!(s.stats.download_history.len(), HISTORY_LEN);
        assert_eq!(s.stats.download_history[HISTORY_LEN - 1], 2.0);
    }

    #[test]
    fn sampler_memory_seeds_history() {
        let mut s = Sampler::new(Instant::now());
        s.apply_memory(Some(Memory { usage: 62.5, total_gb: 16.0, active_gb: 6.0, wired_gb: 2.0, compressed_gb: 2.0 }));
        assert_eq!(s.stats.used_ram(), 10.0);
        assert!(s.stats.ram_history.iter().all(|v| *v == 62.5));
    }

    #[test]
    fn bar_colors_follow_thresholds() {
        let n = Color::WHITE;
        assert_eq!(threshold_color(69.9, 70.0, 90.0, n), n);
        assert_eq!(threshold_color(70.0, 70.0, 90.0, n), Color::YELLOW);
        assert_eq!(threshold_color(95.0, 70.0, 90.0, n), Color::RED);
        assert_eq!(level_color(69.9), Color::GREEN);
        assert_eq!(level_color(89.9), Color::YELLOW);
        assert_eq!(level_color(90.0), Color::RED);
    }

    #[test]
    fn bar_views_render_readouts() {
        let mut s = Stats { cpu_load: 42.7, ram_usage: 91.0, upload: 1.5, download: 0.25, ..Stats::default() };
        s.cpu_history[HISTORY_LEN - 1] = 42.7;
        let cfg = CpuRamSettings::from(&Table::new());
        let scene = render_at(&cpuram_bar(&s, &cfg, Color::WHITE), INF);
        assert_eq!(texts(&scene), ["CPU", "42%", "RAM", "91%"]);
        let charts: Vec<_> = scene
            .draws
            .iter()
            .filter_map(|d| match d {
                Draw::Chart { values, max, color, fill, .. } => Some((values.len(), *max, *color, *fill)),
                _ => None,
            })
            .collect();
        assert_eq!(charts, [(TRACE_LEN, 100.0, Color::WHITE, false), (TRACE_LEN, 100.0, Color::RED, false)]);

        let scene = render_at(&network_bar(&s), INF);
        assert_eq!(texts(&scene), ["▲", "1.5M/s", "▼", "256K/s"]);
    }

    #[test]
    fn popup_lays_out_every_section() {
        let s = Stats { top_cpu: sample_processes(), ..Stats::default() };
        let scene = render_at(&popup_view(&s, Metric::Cpu, None, "9:30 AM"), INF);
        assert_eq!(scene.size.w, 320.0);
        assert_eq!(scene.scrolls[0].id, "system-monitor");
        let t = texts(&scene);
        for s in [
            "System Monitor",
            "LIVE 1s",
            "9:30 AM",
            "CPU Usage",
            "Memory Usage",
            "Compressed",
            "NET I/O",
            "TX",
            "RX",
            "0 B/s",
            "TOP CONSUMERS",
        ] {
            assert!(t.contains(&s.to_string()), "missing {s}");
        }
    }
}
