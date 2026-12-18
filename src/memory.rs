//! Oxide's real memory use: this process plus every WebView2 process started for it
//! (the browser process, one renderer per site, the GPU process and helpers).
//! Windows Task Manager lists those under "Microsoft Edge WebView2", which is why it
//! shows only a few MB for Oxide itself.

use std::collections::HashMap;

use serde::Serialize;

/// What a WebView2 process does, and which tabs and extensions it runs (for renderers).
#[derive(Clone, Default)]
pub struct ProcessLabel {
    pub kind: String,
    pub pages: Vec<String>,
    pub tab_ids: Vec<u32>,
    pub extensions: Vec<String>,
}

/// One open tab, as the task manager shows it. Kept up to date by the app.
#[derive(Clone, Serialize)]
pub struct TabInfo {
    pub id: u32,
    pub title: String,
    pub url: String,
    pub active: bool,
    pub sleeping: bool,
    pub unloaded: bool,
    pub loading: bool,
    pub audio: bool,
    pub private: bool,
}

#[derive(Serialize)]
pub struct ProcessRow {
    pub pid: u32,
    pub kind: String,
    pub pages: Vec<String>,
    pub tab_ids: Vec<u32>,
    pub extensions: Vec<String>,
    /// Private working set in bytes: the "Memory" column in Windows Task Manager.
    pub bytes: u64,
    /// CPU use since the last report, as a percentage of the whole CPU.
    pub cpu: f32,
}

#[derive(Serialize)]
pub struct Report {
    pub total: u64,
    pub cpu: f32,
    pub limit: u64,
    pub rows: Vec<ProcessRow>,
    pub tabs: Vec<TabInfo>,
}

/// Measures Oxide and all processes started under it.
pub fn report(labels: &HashMap<u32, ProcessLabel>, tabs: Vec<TabInfo>, limit: u64) -> Report {
    let samples = processes();
    let cpu = cpu_percent(&samples);
    let mut rows: Vec<ProcessRow> = samples
        .into_iter()
        .map(|(pid, is_self, bytes, _)| {
            let label = labels.get(&pid).cloned().unwrap_or_default();
            let kind = if is_self {
                "Oxide Browser (window, tabs, ad blocker)".to_string()
            } else if label.kind.is_empty() {
                "WebView2 helper".to_string()
            } else {
                label.kind
            };
            let cpu = cpu.get(&pid).copied().unwrap_or(0.0);
            ProcessRow { pid, kind, pages: label.pages, tab_ids: label.tab_ids, extensions: label.extensions, bytes, cpu }
        })
        .collect();
    rows.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    Report {
        total: rows.iter().map(|r| r.bytes).sum(),
        cpu: rows.iter().map(|r| r.cpu).sum(),
        limit,
        rows,
        tabs,
    }
}

/// Total only, for the toolbar.
pub fn total() -> u64 {
    processes().iter().map(|p| p.2).sum()
}

/// CPU use per process since the previous call, from each process's CPU time.
fn cpu_percent(samples: &[(u32, bool, u64, u64)]) -> HashMap<u32, f32> {
    use std::sync::Mutex;
    use std::time::Instant;
    static LAST: Mutex<Option<(Instant, HashMap<u32, u64>)>> = Mutex::new(None);
    let now = Instant::now();
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
    let current: HashMap<u32, u64> = samples.iter().map(|s| (s.0, s.3)).collect();
    let mut last = LAST.lock().unwrap();
    let mut out = HashMap::new();
    if let Some((then, before)) = last.as_ref() {
        // CPU times are in 100-nanosecond units.
        let wall = now.duration_since(*then).as_secs_f64() * 10_000_000.0 * cores;
        if wall > 0.0 {
            for (pid, time) in &current {
                if let Some(prev) = before.get(pid) {
                    let pct = (time.saturating_sub(*prev) as f64 / wall * 100.0).clamp(0.0, 100.0);
                    out.insert(*pid, pct as f32);
                }
            }
        }
    }
    *last = Some((now, current));
    out
}

/// The PC's total RAM in bytes (0 if unknown).
pub fn system_total() -> u64 {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        if GlobalMemoryStatusEx(&mut status).is_ok() {
            return status.ullTotalPhys;
        }
    }
    0
}

pub fn format_bytes(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{mb:.0} MB") }
}

/// (pid, is this process, private working set, CPU time in 100 ns units) for this process and all its descendants.
#[cfg(windows)]
fn processes() -> Vec<(u32, bool, u64, u64)> {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2},
            Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ},
        },
    };

    let me = std::process::id();
    // Parent of every running process.
    let mut parents: Vec<(u32, u32)> = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return Vec::new() };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                parents.push((entry.th32ProcessID, entry.th32ParentProcessID));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }

    // Walk down from this process.
    let mut family = vec![me];
    let mut i = 0;
    while i < family.len() {
        let parent = family[i];
        for &(pid, ppid) in &parents {
            if ppid == parent && pid != parent && pid != 0 && !family.contains(&pid) {
                family.push(pid);
            }
        }
        i += 1;
    }

    family
        .into_iter()
        .map(|pid| {
            let (bytes, cpu) = unsafe {
                match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid) {
                    Ok(handle) => {
                        let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
                            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
                            ..Default::default()
                        };
                        let ok = K32GetProcessMemoryInfo(
                            handle,
                            &mut counters as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
                            counters.cb,
                        )
                        .as_bool();
                        let (mut created, mut exited, mut kernel, mut user) = Default::default();
                        let cpu = if GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user).is_ok() {
                            let t = |f: windows::Win32::Foundation::FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
                            t(kernel) + t(user)
                        } else {
                            0
                        };
                        let _ = CloseHandle(handle);
                        (if ok { counters.PrivateWorkingSetSize as u64 } else { 0 }, cpu)
                    }
                    Err(_) => (0, 0),
                }
            };
            (pid, pid == me, bytes, cpu)
        })
        .collect()
}

/// Elsewhere (development builds): this process only, from /proc.
#[cfg(not(windows))]
fn processes() -> Vec<(u32, bool, u64, u64)> {
    let rss = std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1).and_then(|p| p.parse::<u64>().ok()))
        .unwrap_or(0)
        * 4096;
    vec![(std::process::id(), true, rss, 0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes() {
        assert_eq!(format_bytes(18 * 1024 * 1024), "18 MB");
        assert_eq!(format_bytes(1536 * 1024 * 1024), "1.5 GB");
    }

    #[test]
    fn reports_this_process() {
        let r = report(&HashMap::new(), Vec::new(), 0);
        assert!(r.rows.iter().any(|row| row.pid == std::process::id()));
        assert_eq!(r.total, r.rows.iter().map(|r| r.bytes).sum::<u64>());
    }
}
