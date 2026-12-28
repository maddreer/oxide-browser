//! Settings, bookmarks and history, saved as JSON in the browser's data folder.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

const MAX_HISTORY: usize = 5000;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub adblock_enabled: bool,
    /// Search URL, with %s where the search terms go.
    pub search_url: String,
    /// Sites where the ad blocker is switched off.
    pub adblock_allowlist: Vec<String>,
    /// The user pays for YouTube Premium, so the YouTube ad blocker stays off.
    pub youtube_premium: bool,
    /// The "import from another browser" page has been shown once.
    pub import_prompted: bool,
    /// Reopen the last session's tabs when Oxide starts.
    pub restore_session: bool,
    pub show_bookmarks_bar: bool,
    /// Folder name of the Chrome theme in use, or empty for Oxide's own look.
    pub theme: String,
    /// New Tab page clock: shown?, and "auto" / "12" / "24" hour format.
    pub show_clock: bool,
    pub clock_format: String,
    /// New Tab page weather: shown?, a city ("" = work it out from the internet connection),
    /// and "auto" / "f" / "c".
    pub show_weather: bool,
    pub weather_city: String,
    pub weather_unit: String,
    /// "off", "balanced" (background tabs sleep after 10 minutes) or "maximum" (after 2 minutes).
    pub memory_saver: String,
    /// "system" (Windows' proxy settings, the default), "direct", "manual" or "tor".
    pub proxy_mode: String,
    /// "http", "https" or "socks5".
    pub proxy_scheme: String,
    pub proxy_host: String,
    pub proxy_port: String,
    /// Sites that skip the proxy, separated by commas.
    pub proxy_bypass: String,
    /// 9150 for Tor Browser, 9050 for the Tor service.
    pub tor_port: String,
    /// Keep WebRTC from showing the real IP address while a proxy is on.
    pub webrtc_protect: bool,
    /// Microsoft Defender SmartScreen warnings for phishing and malware sites and downloads.
    pub smartscreen: bool,
    /// RAM limiter: Oxide's total memory target in MB (0 = off).
    pub ram_limit_mb: u32,
    /// When sleeping tabs isn't enough, unload them entirely.
    pub ram_hard_limit: bool,
    /// Check GitHub for new versions (Oxide always asks before installing one).
    pub auto_update: bool,
    /// A version the user chose to skip.
    pub skipped_version: String,
    /// The Opera GX-style side bar on the left (Proxy & VPN, Performance, Themes, Updates).
    pub show_sidebar: bool,
    /// Videos and sounds don't start playing with sound until you click or type on the page.
    pub block_autoplay: bool,
    /// Zoom remembered per site (host → factor), for sites not at 100%.
    pub site_zoom: std::collections::HashMap<String, f64>,
    /// Container tabs: each container keeps its own sign-ins, cookies and site data.
    pub containers: Vec<Container>,
    /// Sites that always open in a container (host → container id).
    pub container_rules: std::collections::HashMap<String, String>,
    /// SponsorBlock: skip marked segments in YouTube videos, and which kinds.
    pub sponsorblock: bool,
    pub sb_categories: Vec<String>,
    /// Netflix (ads plan): fast-forward ads muted and dimmed, and close the ad shown when paused.
    pub netflix_skip_ads: bool,
    /// Netflix: press "Skip intro" / "Skip recap" automatically.
    pub netflix_skip_intros: bool,
    /// Netflix: answer "Are you still watching?" automatically.
    pub netflix_still_watching: bool,
    /// GPU crash fix for copy-protected video (Netflix and others): keep PlayReady's decryption out of the
    /// graphics card, so sites use Widevine. Not set: on for GeForce RTX 50 cards.
    pub drm_gpu_fix: Option<bool>,
    /// Decode video on the processor instead of the graphics card (for graphics drivers that crash on video).
    pub cpu_video: bool,
    /// Glass: "off", "clear" (see the desktop through the white on pages) or "frosted" (blurred).
    pub glass_mode: String,
    /// Glass: text on glass is made "light" (with a dark shadow) or kept dark with a white "glow".
    pub glass_text: String,
    /// Glass: how clear the white becomes, 0 (stays white) to 100 (fully clear).
    pub glass_clear: u8,
    /// Glass: dark-mode backgrounds (near-black) turn into glass too, not just white ones.
    pub glass_dark: bool,
    /// Dark mode for every site: sites are told you prefer dark, and light sites without a dark theme get
    /// repainted dark.
    pub dark_all: bool,
    /// The built-in video enhancer, WideGlide (off disables the extension; it stays installed).
    pub wideglide: bool,
    /// Experimental: WideGlide's smooth motion draws its in-between frames with RIFE, an AI model, on the GPU.
    pub ai_motion: bool,
    /// The size the native AI motion works at: "auto", "full", "high", "medium" or "low".
    pub ai_res: String,
}

/// A container: tabs in it have their own cookies and sign-ins, separate from other tabs.
#[derive(Serialize, Deserialize, Clone)]
pub struct Container {
    /// Letters and digits only (it names the container's WebView2 profile).
    pub id: String,
    pub name: String,
    /// One of the tab group colors.
    pub color: String,
}

fn default_containers() -> Vec<Container> {
    [("personal", "Personal", "blue"), ("work", "Work", "orange"), ("banking", "Banking", "green"), ("shopping", "Shopping", "pink")]
        .iter()
        .map(|(id, name, color)| Container { id: id.to_string(), name: name.to_string(), color: color.to_string() })
        .collect()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            adblock_enabled: true,
            search_url: "https://www.google.com/search?q=%s".into(),
            adblock_allowlist: vec![],
            youtube_premium: false,
            import_prompted: false,
            restore_session: true,
            show_bookmarks_bar: false,
            theme: String::new(),
            show_clock: true,
            clock_format: "auto".into(),
            show_weather: true,
            weather_city: String::new(),
            weather_unit: "auto".into(),
            memory_saver: "balanced".into(),
            proxy_mode: "system".into(),
            proxy_scheme: "http".into(),
            proxy_host: String::new(),
            proxy_port: String::new(),
            proxy_bypass: String::new(),
            tor_port: "9150".into(),
            webrtc_protect: true,
            smartscreen: true,
            ram_limit_mb: 0,
            ram_hard_limit: false,
            auto_update: true,
            skipped_version: String::new(),
            show_sidebar: true,
            block_autoplay: true,
            site_zoom: Default::default(),
            containers: default_containers(),
            container_rules: Default::default(),
            sponsorblock: true,
            sb_categories: crate::sponsorblock::default_categories(),
            netflix_skip_ads: true,
            netflix_skip_intros: false,
            netflix_still_watching: true,
            drm_gpu_fix: None,
            cpu_video: false,
            glass_mode: "off".into(),
            glass_text: "light".into(),
            glass_clear: 100,
            glass_dark: true,
            dark_all: false,
            wideglide: true,
            ai_motion: false,
            ai_res: "auto".into(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    /// Seconds since 1970.
    pub time: u64,
}

pub struct Store {
    dir: PathBuf,
    pub settings: Settings,
    pub bookmarks: Vec<Bookmark>,
    pub history: Vec<HistoryEntry>,
}

fn load_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_json<T: Serialize>(path: &Path, value: &T) {
    if let Ok(text) = serde_json::to_string_pretty(value) {
        // Write to a temp file first so a crash can't leave a half-written file.
        let tmp = path.with_extension("tmp");
        if fs::write(&tmp, text).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
        .unwrap_or_default()
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<String>,
    pub active: usize,
    /// The tab group of each tab (same order as `tabs`), and the groups.
    pub tab_groups: Vec<Option<u32>>,
    pub groups: Vec<serde_json::Value>,
    /// Which tabs are pinned (same order as `tabs`).
    pub pinned: Vec<bool>,
    /// Each tab's title and container id (same order as `tabs`; empty in sessions saved by older versions).
    pub titles: Vec<String>,
    pub containers: Vec<Option<String>>,
}

/// How many saved sessions to keep: every one from the last few hours, then one an hour, then one a day.
const SNAPSHOT_ALL_SECS: u64 = 3 * 3600;
const SNAPSHOT_HOURLY_SECS: u64 = 3 * 86400;
const SNAPSHOT_DAILY_SECS: u64 = 60 * 86400;

#[derive(Serialize, Deserialize, Clone)]
pub struct Download {
    pub url: String,
    pub path: String,
    /// "Downloading", "Done" or "Failed"
    pub state: String,
    pub time: u64,
    /// This session's id for the download (0 for older ones).
    #[serde(default)]
    pub id: u64,
    /// Size in bytes (0 if the server didn't say) and how much has arrived.
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub received: u64,
}

impl Store {
    pub fn load_session(&self) -> Session {
        load_json(&self.dir.join("session.json"))
    }

    pub fn save_session(&self, session: &Session) {
        save_json(&self.dir.join("session.json"), session);
    }

    fn snapshots_dir(&self) -> PathBuf {
        self.dir.join("sessions")
    }

    /// The times (seconds since 1970) of the saved sessions in Tab history, newest first.
    pub fn snapshot_times(&self) -> Vec<u64> {
        let mut times: Vec<u64> = fs::read_dir(self.snapshots_dir())
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json")?.parse().ok())
                    .collect()
            })
            .unwrap_or_default();
        times.sort_unstable_by(|a, b| b.cmp(a));
        times
    }

    pub fn load_snapshot(&self, time: u64) -> Session {
        load_json(&self.snapshots_dir().join(format!("{time}.json")))
    }

    pub fn delete_snapshot(&self, time: u64) {
        let _ = fs::remove_file(self.snapshots_dir().join(format!("{time}.json")));
    }

    /// Puts the session saved by the last run into Tab history, dated when it was saved.
    pub fn snapshot_last_session(&self) {
        let path = self.dir.join("session.json");
        let saved = fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        self.snapshot_session_at(&self.load_session(), saved);
    }

    /// Saves a copy of the session in Tab history, unless it's empty or the same tabs as the last copy.
    pub fn snapshot_session(&self, session: &Session) {
        self.snapshot_session_at(session, None);
    }

    fn snapshot_session_at(&self, session: &Session, at: Option<u64>) {
        if session.tabs.is_empty() || session.tabs.iter().all(|u| u.starts_with("oxide://") || u.starts_with("http://oxide.")) {
            return;
        }
        let times = self.snapshot_times();
        if let Some(&last) = times.first() {
            let prev = self.load_snapshot(last);
            if prev.tabs == session.tabs && prev.containers == session.containers {
                return;
            }
        }
        let dir = self.snapshots_dir();
        let _ = fs::create_dir_all(&dir);
        // Never earlier than the newest copy, so the newest copy is always the latest tabs.
        let time = at.unwrap_or_else(now).max(times.first().map_or(0, |t| t + 1));
        save_json(&dir.join(format!("{time}.json")), session);
        self.prune_snapshots();
    }

    /// Thins out old copies: all from the last 3 hours, the last one of each hour for 3 days,
    /// the last one of each day for 60 days.
    fn prune_snapshots(&self) {
        let now = now();
        let mut kept_slots = std::collections::HashSet::new();
        for time in self.snapshot_times() {
            let age = now.saturating_sub(time);
            let slot = if age <= SNAPSHOT_ALL_SECS {
                continue;
            } else if age <= SNAPSHOT_HOURLY_SECS {
                (1, time / 3600)
            } else if age <= SNAPSHOT_DAILY_SECS {
                (2, time / 86400)
            } else {
                self.delete_snapshot(time);
                continue;
            };
            // Times come newest first, so the first one in each slot is the one kept.
            if !kept_slots.insert(slot) {
                self.delete_snapshot(time);
            }
        }
    }

    pub fn load_downloads(&self) -> Vec<Download> {
        load_json(&self.dir.join("downloads.json"))
    }

    pub fn save_downloads(&self, downloads: &[Download]) {
        save_json(&self.dir.join("downloads.json"), &downloads);
    }

    pub fn load(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
            settings: load_json(&dir.join("settings.json")),
            bookmarks: load_json(&dir.join("bookmarks.json")),
            history: load_json(&dir.join("history.json")),
        }
    }

    pub fn save_settings(&self) {
        save_json(&self.dir.join("settings.json"), &self.settings);
    }
    pub fn save_bookmarks(&self) {
        save_json(&self.dir.join("bookmarks.json"), &self.bookmarks);
    }
    pub fn save_history(&self) {
        save_json(&self.dir.join("history.json"), &self.history);
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|b| b.url == url)
    }

    /// Adds the page if it isn't bookmarked, removes it if it is. Returns the new state.
    pub fn toggle_bookmark(&mut self, url: &str, title: &str) -> bool {
        let now_bookmarked = if self.is_bookmarked(url) {
            self.bookmarks.retain(|b| b.url != url);
            false
        } else {
            self.bookmarks.push(Bookmark { url: url.into(), title: title.into() });
            true
        };
        self.save_bookmarks();
        now_bookmarked
    }

    pub fn remove_bookmark(&mut self, url: &str) {
        self.bookmarks.retain(|b| b.url != url);
        self.save_bookmarks();
    }

    pub fn add_history(&mut self, url: &str, title: &str) {
        // Reloading the same page doesn't add a duplicate entry.
        if let Some(last) = self.history.last_mut() {
            if last.url == url {
                last.time = now();
                if !title.is_empty() {
                    last.title = title.into();
                }
                return;
            }
        }
        self.history.push(HistoryEntry { url: url.into(), title: title.into(), time: now() });
        if self.history.len() > MAX_HISTORY {
            let excess = self.history.len() - MAX_HISTORY;
            self.history.drain(..excess);
        }
    }

    pub fn update_history_title(&mut self, url: &str, title: &str) {
        if let Some(entry) = self.history.iter_mut().rev().take(20).find(|e| e.url == url) {
            entry.title = title.into();
        }
    }

    /// Adds imported bookmarks and history, skipping ones already here. Returns (bookmarks, history) added.
    pub fn merge_import(&mut self, bookmarks: Vec<Bookmark>, history: Vec<HistoryEntry>) -> (usize, usize) {
        let mut added_b = 0;
        for b in bookmarks {
            if !self.is_bookmarked(&b.url) {
                self.bookmarks.push(b);
                added_b += 1;
            }
        }
        let existing: std::collections::HashSet<(String, u64)> =
            self.history.iter().map(|h| (h.url.clone(), h.time)).collect();
        let before = self.history.len();
        self.history.extend(history.into_iter().filter(|h| !existing.contains(&(h.url.clone(), h.time))));
        let added_h = self.history.len() - before;
        self.history.sort_by_key(|h| h.time);
        if self.history.len() > MAX_HISTORY {
            let excess = self.history.len() - MAX_HISTORY;
            self.history.drain(..excess);
        }
        self.save_bookmarks();
        self.save_history();
        (added_b, added_h)
    }

    /// Whether the YouTube ad blocker should be off.
    pub fn youtube_blocking_off(&self) -> bool {
        self.settings.youtube_premium || !self.adblock_active_for("https://www.youtube.com/")
    }

    pub fn adblock_active_for(&self, page_url: &str) -> bool {
        if !self.settings.adblock_enabled {
            return false;
        }
        let host = host_of(page_url);
        !self.settings.adblock_allowlist.iter().any(|h| *h == host)
    }

    /// Switches the ad blocker off or on for one site. Returns true if it's now on.
    pub fn toggle_site_allow(&mut self, page_url: &str) -> bool {
        let host = host_of(page_url);
        if host.is_empty() {
            return true;
        }
        let on = if self.settings.adblock_allowlist.contains(&host) {
            self.settings.adblock_allowlist.retain(|h| *h != host);
            true
        } else {
            self.settings.adblock_allowlist.push(host);
            false
        };
        self.save_settings();
        on
    }
}
