//! Oxide's real memory use: this process plus every WebView2 process started for it
//! (the browser process, one renderer per site, the GPU process and helpers).
//! Windows Task Manager lists those under "Microsoft Edge WebView2", which is why it
//! shows only a few MB for Oxide itself.

use std::collections::HashMap;

use serde::Serialize;

/// What a WebView2 process does, and which tabs it draws (for renderers).
#[derive(Clone, Default)]
pub struct ProcessLabel {
    pub kind: String,
    pub pages: Vec<String>,
}

#[derive(Serialize)]
pub struct ProcessRow {
    pub pid: u32,
    pub kind: String,
    pub pages: Vec<String>,
    /// Private working set in bytes: the "Memory" column in Windows Task Manager.
    pub bytes: u64,
}

#[derive(Serialize)]
pub struct Report {
    pub total: u64,
    pub rows: Vec<ProcessRow>,
}

/// Measures Oxide and all processes started under it.
pub fn report(labels: &HashMap<u32, ProcessLabel>) -> Report {
    let mut rows: Vec<ProcessRow> = processes()
        .into_iter()
        .map(|(pid, is_self, bytes)| {
            let label = labels.get(&pid).cloned().unwrap_or_default();
            let kind = if is_self {
                "Oxide Browser (window, tabs, ad blocker)".to_string()
            } else if label.kind.is_empty() {
                "WebView2 helper".to_string()
            } else {
                label.kind
            };
            ProcessRow { pid, kind, pages: label.pages, bytes }
        })
        .collect();
    rows.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    Report { total: rows.iter().map(|r| r.bytes).sum(), rows }
}

/// Total only, for the toolbar.
pub fn total() -> u64 {
    processes().iter().map(|p| p.2).sum()
}

pub fn format_bytes(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{mb:.0} MB") }
}

/// (pid, is this process, private working set) for this process and all its descendants.
#[cfg(windows)]
fn processes() -> Vec<(u32, bool, u64)> {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2},
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ},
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
            let bytes = unsafe {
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
                        let _ = CloseHandle(handle);
                        if ok { counters.PrivateWorkingSetSize as u64 } else { 0 }
                    }
                    Err(_) => 0,
                }
            };
            (pid, pid == me, bytes)
        })
        .collect()
}

/// Elsewhere (development builds): this process only, from /proc.
#[cfg(not(windows))]
fn processes() -> Vec<(u32, bool, u64)> {
    let rss = std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1).and_then(|p| p.parse::<u64>().ok()))
        .unwrap_or(0)
        * 4096;
    vec![(std::process::id(), true, rss)]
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
        let r = report(&HashMap::new());
        assert!(r.rows.iter().any(|row| row.pid == std::process::id()));
        assert_eq!(r.total, r.rows.iter().map(|r| r.bytes).sum::<u64>());
    }
}
