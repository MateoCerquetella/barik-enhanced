//! Portable sampling logic: tick/counter deltas, rolling histories, `ps`
//! parsing and the number formats the widgets and popup display.

use std::collections::HashMap;

/// Samples kept per history. The sampler runs at 1 Hz, so 30 seconds.
pub const HISTORY_LEN: usize = 30;
/// Samples drawn by the bar traces.
pub const TRACE_LEN: usize = 14;
/// Rows kept per top-process list.
pub const TOP_PROCESSES: usize = 8;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const MIB: f64 = 1024.0 * 1024.0;

#[derive(Clone, Debug, PartialEq)]
pub struct TopProcess {
    pub pid: i32,
    pub name: String,
    pub cpu_percent: f64,
    pub memory_bytes: i64,
}

impl TopProcess {
    /// `ByteCountFormatter` with `[.useMB, .useGB]` and `.memory` count style.
    pub fn memory_text(&self) -> String {
        format_memory(self.memory_bytes.max(0) as u64)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stats {
    pub cpu_load: f64,
    pub user_load: f64,
    pub system_load: f64,
    pub idle_load: f64,
    pub ram_usage: f64,
    pub total_ram: f64,
    pub active_ram: f64,
    pub wired_ram: f64,
    pub compressed_ram: f64,
    /// MB/s.
    pub upload: f64,
    pub download: f64,
    pub upload_history: Vec<f64>,
    pub download_history: Vec<f64>,
    pub cpu_history: Vec<f64>,
    pub ram_history: Vec<f64>,
    pub top_cpu: Vec<TopProcess>,
    pub top_ram: Vec<TopProcess>,
}

impl Default for Stats {
    fn default() -> Self {
        Stats {
            cpu_load: 0.0,
            user_load: 0.0,
            system_load: 0.0,
            idle_load: 0.0,
            ram_usage: 0.0,
            total_ram: 0.0,
            active_ram: 0.0,
            wired_ram: 0.0,
            compressed_ram: 0.0,
            upload: 0.0,
            download: 0.0,
            upload_history: vec![0.0; HISTORY_LEN],
            download_history: vec![0.0; HISTORY_LEN],
            cpu_history: vec![0.0; HISTORY_LEN],
            ram_history: vec![0.0; HISTORY_LEN],
            top_cpu: Vec::new(),
            top_ram: Vec::new(),
        }
    }
}

impl Stats {
    pub fn used_ram(&self) -> f64 {
        self.active_ram + self.wired_ram + self.compressed_ram
    }
}

/// Drops the oldest sample so the history never grows.
pub fn push_history(history: &mut Vec<f64>, value: f64) {
    if !history.is_empty() {
        history.remove(0);
    }
    history.push(value);
    history.truncate(HISTORY_LEN);
}

/// Last `n` samples, for the compact bar traces.
pub fn tail(history: &[f64], n: usize) -> Vec<f64> {
    history[history.len().saturating_sub(n)..].to_vec()
}

// MARK: CPU

/// Per-core `cpu_ticks`: user, system, idle, nice.
pub type CpuTicks = [u32; 4];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CpuSplit {
    pub user: f64,
    pub system: f64,
    pub idle: f64,
}

impl CpuSplit {
    pub fn total(&self) -> f64 {
        (self.user + self.system).clamp(0.0, 100.0)
    }
}

/// Percentages between two `host_processor_info` samples. Per-core deltas
/// are taken with wrapping arithmetic and summed in 64 bits: the Swift code
/// summed into `UInt32`, which traps on many-core machines after long uptimes.
pub fn cpu_split(prev: &[CpuTicks], cur: &[CpuTicks]) -> Option<CpuSplit> {
    if prev.len() != cur.len() || cur.is_empty() {
        return None;
    }
    let mut d = [0u64; 4];
    for (p, c) in prev.iter().zip(cur) {
        for i in 0..4 {
            d[i] += c[i].wrapping_sub(p[i]) as u64;
        }
    }
    let [user, system, idle, nice] = d;
    let total = user + system + idle + nice;
    if total == 0 {
        return None;
    }
    let pct = |v: u64| (v as f64 / total as f64 * 100.0).clamp(0.0, 100.0);
    Some(CpuSplit { user: pct(user + nice), system: pct(system), idle: pct(idle) })
}

// MARK: RAM

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Memory {
    pub usage: f64,
    pub total_gb: f64,
    pub active_gb: f64,
    pub wired_gb: f64,
    pub compressed_gb: f64,
}

/// Used memory is active + wired + compressed pages, like the Swift manager.
pub fn memory(total_bytes: u64, page_size: u64, active: u64, wired: u64, compressed: u64) -> Memory {
    let gb = |pages: u64| (pages * page_size) as f64 / GIB;
    let total_gb = total_bytes as f64 / GIB;
    let used_gb = gb(active + wired + compressed);
    let usage = if total_gb > 0.0 { (used_gb / total_gb * 100.0).clamp(0.0, 100.0) } else { 0.0 };
    Memory { usage, total_gb, active_gb: gb(active), wired_gb: gb(wired), compressed_gb: gb(compressed) }
}

// MARK: network

/// Wi-Fi and Ethernet interfaces, as in the Swift manager.
pub fn tracked_interface(name: &str) -> bool {
    name.starts_with("en") || name.starts_with("wi")
}

/// Byte counters from `if_data`, which are 32-bit and wrap every 4 GiB.
pub type NetCounters = HashMap<String, (u32, u32)>;

/// Bytes moved between two 32-bit counter reads. A wrap gives a small
/// forward delta; an interface reset (counter back near zero) gives a
/// huge one, which is dropped like the Swift code did for any decrease.
pub fn counter_delta(prev: u32, cur: u32) -> u64 {
    let d = cur.wrapping_sub(prev);
    if d < (1 << 31) {
        d as u64
    } else {
        0
    }
}

/// Upload and download in MB/s over `dt` seconds, for interfaces present in both samples.
pub fn net_speeds(prev: &NetCounters, cur: &NetCounters, dt: f64) -> Option<(f64, f64)> {
    if dt <= 0.0 || prev.is_empty() {
        return None;
    }
    let (mut up, mut down) = (0u64, 0u64);
    for (name, &(ib, ob)) in cur {
        if let Some(&(pib, pob)) = prev.get(name) {
            up = up.saturating_add(counter_delta(pob, ob));
            down = down.saturating_add(counter_delta(pib, ib));
        }
    }
    Some((up as f64 / dt / MIB, down as f64 / dt / MIB))
}

// MARK: processes

fn next_field(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    Some((&s[..end], &s[end..]))
}

/// Parses `ps -Aceo pid=,pcpu=,rss=,comm=`, skipping launchd, the kernel and `own_pid`.
pub fn parse_ps(output: &str, own_pid: i32) -> Vec<TopProcess> {
    output
        .lines()
        .filter_map(|line| {
            let (pid, rest) = next_field(line)?;
            let (cpu, rest) = next_field(rest)?;
            let (rss, rest) = next_field(rest)?;
            let command = rest.trim();
            let pid: i32 = pid.parse().ok()?;
            let cpu: f64 = cpu.parse().ok()?;
            let rss_kb: i64 = rss.parse().ok()?;
            if pid <= 1 || pid == own_pid || command.is_empty() {
                return None;
            }
            let name = if command.starts_with('/') {
                command.rsplit('/').find(|s| !s.is_empty()).unwrap_or(command)
            } else {
                command
            };
            Some(TopProcess { pid, name: name.to_owned(), cpu_percent: cpu, memory_bytes: rss_kb * 1024 })
        })
        .collect()
}

/// The eight heaviest processes by CPU and by resident memory.
pub fn top_processes(all: &[TopProcess]) -> (Vec<TopProcess>, Vec<TopProcess>) {
    let mut by_cpu = all.to_vec();
    by_cpu.sort_by(|a, b| b.cpu_percent.total_cmp(&a.cpu_percent));
    by_cpu.truncate(TOP_PROCESSES);
    let mut by_ram = all.to_vec();
    by_ram.sort_by(|a, b| b.memory_bytes.cmp(&a.memory_bytes));
    by_ram.truncate(TOP_PROCESSES);
    (by_cpu, by_ram)
}

// MARK: formatting

fn trim_fraction(s: String) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        s
    }
}

/// Adaptive `ByteCountFormatter` output: MB with one decimal, GB with two,
/// trailing zeros dropped.
pub fn format_memory(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= GIB {
        format!("{} GB", trim_fraction(format!("{:.2}", b / GIB)))
    } else {
        format!("{} MB", trim_fraction(format!("{:.1}", b / MIB)))
    }
}

/// Bar readout: `1.2M/s`, `512K/s`, `0B/s`.
pub fn compact_speed(mbps: f64) -> String {
    if mbps >= 1.0 {
        format!("{mbps:.1}M/s")
    } else if mbps >= 0.001 {
        format!("{:.0}K/s", mbps * 1024.0)
    } else {
        "0B/s".into()
    }
}

/// Tooltip and popup readout: `1.25 MB/s`, `512 KB/s`, `0 B/s`.
pub fn full_speed(mbps: f64) -> String {
    if mbps >= 1.0 {
        format!("{mbps:.2} MB/s")
    } else if mbps >= 0.001 {
        format!("{:.0} KB/s", mbps * 1024.0)
    } else {
        "0 B/s".into()
    }
}

/// Swift `Int(value)`: truncation toward zero.
pub fn whole(v: f64) -> i64 {
    if v.is_finite() {
        v as i64
    } else {
        0
    }
}

/// Short time like `Text(Date(), style: .time)` in an en_US locale.
pub fn clock_text(hour: u32, minute: u32) -> String {
    let h12 = match hour % 12 {
        0 => 12,
        h => h,
    };
    let suffix = if hour < 12 { "AM" } else { "PM" };
    format!("{h12}:{minute:02} {suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_split_uses_deltas_and_counts_nice_as_user() {
        let prev = [[100, 50, 800, 0], [100, 50, 800, 10]];
        let cur = [[150, 70, 920, 0], [140, 80, 930, 20]];
        // user 50+40, system 20+30, idle 120+130, nice 0+10: total 400
        let s = cpu_split(&prev, &cur).unwrap();
        assert_eq!(s.user, 25.0);
        assert_eq!(s.system, 12.5);
        assert_eq!(s.idle, 62.5);
        assert_eq!(s.total(), 37.5);
    }

    #[test]
    fn cpu_split_handles_wrap_and_core_change() {
        let prev = [[u32::MAX - 9, 0, 0, 0]];
        let cur = [[10, 0, 20, 0]];
        let s = cpu_split(&prev, &cur).unwrap();
        assert_eq!(s.user, 50.0);
        assert_eq!(s.idle, 50.0);
        assert_eq!(cpu_split(&prev, &[[1, 1, 1, 1], [1, 1, 1, 1]]), None);
        assert_eq!(cpu_split(&cur, &cur), None);
    }

    #[test]
    fn memory_counts_active_wired_compressed() {
        let gib = 1u64 << 30;
        let page = 16384;
        let pages = |g: u64| g * gib / page;
        let m = memory(16 * gib, page, pages(4), pages(2), pages(2));
        assert_eq!(m.total_gb, 16.0);
        assert_eq!(m.active_gb, 4.0);
        assert_eq!(m.wired_gb, 2.0);
        assert_eq!(m.compressed_gb, 2.0);
        assert_eq!(m.usage, 50.0);
        assert_eq!(memory(0, page, 1, 1, 1).usage, 0.0);
    }

    #[test]
    fn interface_filter_matches_swift() {
        assert!(tracked_interface("en0"));
        assert!(tracked_interface("wifi0"));
        assert!(!tracked_interface("lo0"));
        assert!(!tracked_interface("utun3"));
        assert!(!tracked_interface("bridge0"));
    }

    #[test]
    fn counter_delta_survives_32_bit_wrap_and_drops_resets() {
        assert_eq!(counter_delta(100, 600), 500);
        assert_eq!(counter_delta(u32::MAX - 99, 400), 500);
        assert_eq!(counter_delta(1_000_000_000, 1_000), 0);
    }

    #[test]
    fn net_speeds_sum_shared_interfaces() {
        let mib = 1024 * 1024;
        let prev: NetCounters = [("en0".into(), (0, 0)), ("en1".into(), (mib, 0))].into();
        let cur: NetCounters =
            [("en0".into(), (2 * mib, mib)), ("en1".into(), (3 * mib, 0)), ("en5".into(), (9 * mib, 9 * mib))].into();
        assert_eq!(net_speeds(&prev, &cur, 2.0), Some((0.5, 2.0)));
        assert_eq!(net_speeds(&NetCounters::new(), &cur, 1.0), None);
        assert_eq!(net_speeds(&prev, &cur, 0.0), None);
    }

    #[test]
    fn history_stays_bounded() {
        let mut h = vec![0.0; HISTORY_LEN];
        for i in 0..100 {
            push_history(&mut h, i as f64);
        }
        assert_eq!(h.len(), HISTORY_LEN);
        assert_eq!(h[0], 70.0);
        assert_eq!(h[HISTORY_LEN - 1], 99.0);
        assert_eq!(tail(&h, TRACE_LEN), (86..100).map(|i| i as f64).collect::<Vec<_>>());
        assert_eq!(tail(&[1.0, 2.0], TRACE_LEN), vec![1.0, 2.0]);
    }

    // Port of SystemMonitorRenderingTests.testProcessSamplerReturnsSaneRows,
    // against a captured `ps` reply instead of the live system.
    #[test]
    fn parse_ps_returns_sane_rows() {
        let out = "    1   0.3  15200 launchd\n\
                     0   0.0      0 kernel_task\n\
                   501  42.5 1572864 Google Chrome Helper\n\
                   733  12.0 393216 /System/Library/WindowServer\n\
                   918   3.4 974848 opencode\n\
                   4242  1.0   1024 barik-enhanced\n\
                   garbage line\n\
                   77   x   10 bad\n";
        let rows = parse_ps(out, 4242);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|p| p.pid > 1 && !p.name.is_empty()));
        assert_eq!(
            rows[0],
            TopProcess {
                pid: 501,
                name: "Google Chrome Helper".into(),
                cpu_percent: 42.5,
                memory_bytes: 1_610_612_736
            }
        );
        assert_eq!(rows[1].name, "WindowServer");
        assert_eq!(rows[1].memory_bytes, 402_653_184);
        assert_eq!(rows[2].cpu_percent, 3.4);
    }

    #[test]
    fn top_processes_sorts_and_caps() {
        let all: Vec<TopProcess> = (0..12)
            .map(|i| TopProcess {
                pid: 100 + i,
                name: format!("p{i}"),
                cpu_percent: i as f64,
                memory_bytes: (12 - i) as i64 * 1024,
            })
            .collect();
        let (cpu, ram) = top_processes(&all);
        assert_eq!(cpu.len(), TOP_PROCESSES);
        assert_eq!(cpu[0].pid, 111);
        assert_eq!(cpu[7].pid, 104);
        assert_eq!(ram.len(), TOP_PROCESSES);
        assert_eq!(ram[0].pid, 100);
    }

    #[test]
    fn memory_text_matches_byte_count_formatter() {
        assert_eq!(format_memory(1_610_612_736), "1.5 GB");
        assert_eq!(format_memory(402_653_184), "384 MB");
        assert_eq!(format_memory(998_244_352), "952 MB");
        assert_eq!(format_memory(2 * 1024 * 1024 * 1024), "2 GB");
        assert_eq!(format_memory(1_324_997_410), "1.23 GB");
        assert_eq!(format_memory(129_499_136), "123.5 MB");
    }

    #[test]
    fn speed_formats_match_swift() {
        assert_eq!(compact_speed(2.345), "2.3M/s");
        assert_eq!(compact_speed(0.5), "512K/s");
        assert_eq!(compact_speed(0.0005), "0B/s");
        assert_eq!(full_speed(2.345), "2.35 MB/s");
        assert_eq!(full_speed(0.25), "256 KB/s");
        assert_eq!(full_speed(0.0), "0 B/s");
    }

    #[test]
    fn whole_truncates_like_swift_int() {
        assert_eq!(whole(69.99), 69);
        assert_eq!(whole(0.4), 0);
        assert_eq!(whole(f64::NAN), 0);
    }

    #[test]
    fn clock_text_is_twelve_hour() {
        assert_eq!(clock_text(0, 5), "12:05 AM");
        assert_eq!(clock_text(9, 30), "9:30 AM");
        assert_eq!(clock_text(12, 0), "12:00 PM");
        assert_eq!(clock_text(23, 59), "11:59 PM");
    }
}
