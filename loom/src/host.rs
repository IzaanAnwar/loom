//! What the machine says: free memory, swap, disk, load, the processes listening on TCP ports, and
//! whether a pid is alive. Read from macOS's own tools (`memory_pressure`, `sysctl`, `df`, `lsof`, `ps`), with
//! `/proc` on Linux. Nothing here is stored. `LOOM_HOST_FACTS=<json file>` pins the facts, as `LOOM_NOW` pins the
//! clock, so the guard's tests don't depend on the laptop.

use std::collections::BTreeMap;
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::domain::health::Facts;

pub mod usage;

pub(crate) fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The machine's facts, `disk` being the directory whose volume counts.
pub fn facts(disk: &Path) -> Facts {
    if let Some(p) = std::env::var_os("LOOM_HOST_FACTS").filter(|p| !p.is_empty())
        && let Some(f) = std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<Facts>(&t).ok())
    {
        return f;
    }
    let (free, _) = df(disk).unzip();
    Facts {
        free_memory_pct: free_memory_pct(),
        swap_used_bytes: swap_used(),
        disk_free_bytes: free,
        disk_path: Some(disk.display().to_string()),
        load_1m: load_1m(),
        cpus: std::thread::available_parallelism().ok().map(|n| n.get() as u32),
        memory_total_bytes: memory_total(),
    }
}

fn memory_total() -> Option<u64> {
    if let Some(t) = run("sysctl", &["-n", "hw.memsize"]) {
        return t.trim().parse().ok();
    }
    let t = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb: u64 = t.lines().find(|l| l.starts_with("MemTotal:"))?.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

fn free_memory_pct() -> Option<f64> {
    if let Some(t) = run("memory_pressure", &["-Q"]).or_else(|| run("memory_pressure", &[])) {
        return parse_memory_pressure(&t);
    }
    let t = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = |k: &str| -> Option<f64> { t.lines().find(|l| l.starts_with(k))?.split_whitespace().nth(1)?.parse().ok() };
    Some(kb("MemAvailable:")? / kb("MemTotal:")? * 100.0)
}

fn parse_memory_pressure(t: &str) -> Option<f64> {
    let line = t.lines().find(|l| l.contains("memory free percentage"))?;
    line.rsplit(':').next()?.trim().trim_end_matches('%').trim().parse().ok()
}

fn swap_used() -> Option<u64> {
    if let Some(t) = run("sysctl", &["-n", "vm.swapusage"]) {
        return parse_swapusage(&t);
    }
    let t = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = |k: &str| -> Option<u64> { t.lines().find(|l| l.starts_with(k))?.split_whitespace().nth(1)?.parse().ok() };
    Some((kb("SwapTotal:")? - kb("SwapFree:")?) * 1024)
}

/// The swap files' total size on macOS (`vm.swapusage` total): what swap takes of the disk. None elsewhere, where
/// swap is usually a partition of its own.
pub(crate) fn swap_files() -> Option<u64> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    parse_swap_files(&run("sysctl", &["-n", "vm.swapusage"])?)
}

pub(crate) fn parse_swap_files(t: &str) -> Option<u64> {
    swapusage_field(t, "total =")
}

/// `total = 4096.00M  used = 3155.25M  free = 940.75M  (encrypted)`.
fn parse_swapusage(t: &str) -> Option<u64> {
    swapusage_field(t, "used =")
}

fn swapusage_field(t: &str, field: &str) -> Option<u64> {
    let v = t.split(field).nth(1)?.split_whitespace().next()?;
    let (num, unit) = v.split_at(v.find(|c: char| c.is_ascii_alphabetic())?);
    let n: f64 = num.parse().ok()?;
    let mult = match unit {
        "K" => 1024.0,
        "M" => 1024.0 * 1024.0,
        "G" => 1024.0 * 1024.0 * 1024.0,
        _ => 1.0,
    };
    Some((n * mult) as u64)
}

fn load_1m() -> Option<f64> {
    if let Some(t) = run("sysctl", &["-n", "vm.loadavg"]) {
        return t.trim().trim_start_matches('{').split_whitespace().next()?.parse().ok();
    }
    std::fs::read_to_string("/proc/loadavg").ok()?.split_whitespace().next()?.parse().ok()
}

/// (available, total) bytes from `df -Pk`.
pub fn df(path: &Path) -> Option<(u64, u64)> {
    let out = Command::new("df").arg("-Pk").arg(path).output().ok()?;
    parse_df(&String::from_utf8_lossy(&out.stdout))
}

fn parse_df(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    let total: u64 = cols.get(1)?.parse().ok()?;
    let avail: u64 = cols.get(3)?.parse().ok()?;
    Some((avail * 1024, total * 1024))
}

/// A process the machine shows.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct Proc {
    pub pid: u32,
    pub command: String,
    pub ports: Vec<u16>,
    pub cwd: Option<String>,
    pub rss_bytes: Option<u64>,
}

/// Processes listening on TCP, with their working directory and memory.
pub fn listeners() -> Vec<Proc> {
    let Some(t) = run("lsof", &["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpcn"]) else { return Vec::new() };
    let mut procs = parse_lsof(&t);
    let pids: Vec<u32> = procs.iter().map(|p| p.pid).collect();
    let cwds = cwds(&pids);
    let rss = rss(&pids);
    for p in &mut procs {
        p.cwd = cwds.get(&p.pid).cloned();
        p.rss_bytes = rss.get(&p.pid).copied();
    }
    procs
}

fn parse_lsof(t: &str) -> Vec<Proc> {
    let mut out: Vec<Proc> = Vec::new();
    for line in t.lines() {
        let (tag, rest) = line.split_at(line.len().min(1));
        match tag {
            "p" => out.push(Proc { pid: rest.parse().unwrap_or(0), ..Default::default() }),
            "c" => {
                if let Some(p) = out.last_mut() {
                    p.command = rest.to_string();
                }
            }
            "n" => {
                let port = rest.rsplit(':').next().and_then(|p| p.parse::<u16>().ok());
                if let (Some(p), Some(port)) = (out.last_mut(), port)
                    && !p.ports.contains(&port)
                {
                    p.ports.push(port);
                }
            }
            _ => {}
        }
    }
    out.retain(|p| p.pid != 0);
    out
}

fn cwds(pids: &[u32]) -> BTreeMap<u32, String> {
    if pids.is_empty() {
        return BTreeMap::new();
    }
    let list = pids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let Some(t) = run("lsof", &["-a", "-d", "cwd", "-p", &list, "-Fpn"]) else { return BTreeMap::new() };
    let mut out = BTreeMap::new();
    let mut pid = 0;
    for line in t.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.parse().unwrap_or(0);
        } else if let Some(n) = line.strip_prefix('n') {
            out.insert(pid, n.to_string());
        }
    }
    out
}

/// Resident memory per pid, from `ps`.
pub fn rss(pids: &[u32]) -> BTreeMap<u32, u64> {
    if pids.is_empty() {
        return BTreeMap::new();
    }
    let list = pids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let Some(t) = run("ps", &["-o", "pid=,rss=", "-p", &list]) else { return BTreeMap::new() };
    t.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            Some((w.next()?.parse().ok()?, w.next()?.parse::<u64>().ok()? * 1024))
        })
        .collect()
}

/// Pids of processes whose name is exactly `name`.
pub fn named(name: &str) -> Vec<u32> {
    run("pgrep", &["-x", name]).map(|t| t.lines().filter_map(|l| l.trim().parse().ok()).collect()).unwrap_or_default()
}

pub fn alive(pid: u32) -> bool {
    crate::sys::alive(pid)
}

/// Nothing listens on the loopback port.
pub fn port_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

pub fn hostname() -> String {
    run("hostname", &[]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "localhost".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_tools_output() {
        assert_eq!(parse_memory_pressure("Pageouts: 2\n\nSystem-wide memory free percentage: 66%\n"), Some(66.0));
        assert_eq!(parse_swapusage("total = 4096.00M  used = 3155.25M  free = 940.75M  (encrypted)"), Some(3308519424));
        assert_eq!(parse_swapusage("total = 0.00M  used = 0.00M  free = 0.00M"), Some(0));
        let t = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk3s1s1 239362496 13631744 14680064 49% /\n";
        assert_eq!(parse_df(t), Some((14680064 * 1024, 239362496 * 1024)));
        assert_eq!(parse_df("garbage"), None);
        let l = parse_lsof("p745\ncControlCe\nn*:7000\nn*:7000\nn*:5000\np59755\ncOrbStack\nn127.0.0.1:32222\n");
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].ports, vec![7000, 5000]);
        assert_eq!(l[1].command, "OrbStack");
    }
}
