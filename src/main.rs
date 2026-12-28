// Release builds don't open a console window next to the browser.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apps;
mod autofill;
mod ai_host;
mod ai_native;
mod builtin;
mod filters;
mod memory;
mod network;
mod updater;
mod importer;
mod instance;
mod pages;
mod passwords;
mod profiles;
mod sponsorblock;
mod storage;
mod themes;
mod webstore;
#[cfg(windows)]
mod win;
#[cfg_attr(not(windows), allow(dead_code))]
mod workers;

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::HashSet,
    fs,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
};

use serde_json::{json, Value};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{Window, WindowBuilder},
};
use wry::{
    dpi::{LogicalPosition, LogicalSize},
    http::{Request, Response},
    NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder,
};
#[cfg(windows)]
use wry::WebViewBuilderExtWindows;

use filters::SharedEngine;
use pages::{ExtensionInfo, FilterStatus, ImportStatus, HOME, INTERNAL_PREFIX};
use storage::Store;

const APP_NAME: &str = "Oxide Browser";
const TOOLBAR_HEIGHT: f64 = 79.0;
/// An installed site app's window has a slim title bar instead of tabs and an address bar.
const APP_BAR_HEIGHT: f64 = 38.0;
/// The gap between the two pages of a split screen (the divider you drag).
const SPLIT_GAP: f64 = 6.0;
const TOOLBAR_HTML: &str = include_str!("toolbar.html");
const CONTENT_JS: &str = include_str!("content.js");
const YOUTUBE_JS: &str = include_str!("youtube.js");
const SPONSORBLOCK_JS: &str = include_str!("sponsorblock.js");
const NETFLIX_JS: &str = include_str!("netflix.js");
const CRUNCHYROLL_JS: &str = include_str!("crunchyroll.js");
/// The page side of the experimental native AI motion (in each page's top frame).
const AI_BRIDGE_JS: &str = include_str!("ai_bridge.js");
const GLASS_JS: &str = include_str!("glass.js");
const PASSWORDS_JS: &str = include_str!("passwords.js");
const AUTOFILL_JS: &str = include_str!("autofill.js");
const READER_JS: &str = include_str!("reader.js");
const POPUP_HTML: &str = include_str!("popup.html");
/// Height of the "Save password?" bar under the address bar.
const PASSWORD_BAR_HEIGHT: f64 = 44.0;
const BOOKMARKS_BAR_HEIGHT: f64 = 33.0;
const FIND_BAR_HEIGHT: f64 = 41.0;
const UPDATE_BAR_HEIGHT: f64 = 44.0;
/// The side bar's icon rail, and the drawer that slides out of it.
const SIDEBAR_WIDTH: f64 = 52.0;
const DRAWER_WIDTH: f64 = 392.0;

/// Well-known sites the address bar can complete to before you've visited them (most visited first).
const POPULAR_SITES: &[&str] = &[
    "youtube.com", "google.com", "facebook.com", "amazon.com", "reddit.com", "wikipedia.org", "instagram.com",
    "x.com", "twitter.com", "netflix.com", "twitch.tv", "chatgpt.com", "claude.ai", "discord.com", "github.com",
    "gmail.com", "mail.google.com", "drive.google.com", "maps.google.com", "outlook.com", "linkedin.com", "ebay.com",
    "walmart.com", "tiktok.com", "pinterest.com", "spotify.com", "microsoft.com", "yahoo.com", "bing.com",
    "duckduckgo.com", "store.steampowered.com", "steamcommunity.com", "roblox.com", "epicgames.com", "nexusmods.com",
    "espn.com", "cnn.com", "foxnews.com", "nytimes.com", "weather.com", "imdb.com", "paypal.com", "apple.com",
    "hulu.com", "disneyplus.com", "max.com", "primevideo.com", "target.com", "bestbuy.com", "homedepot.com",
    "lowes.com", "etsy.com", "craigslist.org", "zillow.com", "indeed.com", "stackoverflow.com", "quora.com",
    "office.com", "icloud.com", "fandom.com", "imgur.com", "nvidia.com", "amd.com", "newegg.com",
];
const SUGGESTION_ROW_HEIGHT: f64 = 34.0;
const LOGO_PNG: &[u8] = include_bytes!("../assets/logo-128.png");
const ICON_RGBA: &[u8] = include_bytes!("../assets/icon-64.rgba");

/// A random one-time token (hex), so only Oxide's own account picker can ask for a password.
fn random_token() -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A login the user just submitted, waiting for "Save" / "Never" / "Not now".
struct PendingLogin {
    origin: String,
    username: String,
    password: String,
    update: bool,
    /// The bar shows only once the login has gone through (the page moved on, the password box went away,
    /// or a few seconds passed), so it never resizes the page while the site is signing in.
    ready: bool,
    since: std::time::Instant,
}

/// Script that tells youtube.js whether to stay out of the way.
fn youtube_flag_js(off: bool) -> String {
    format!("window.__oxideYtOff = {off};")
}

/// Tells WideGlide (in every frame of a page) whether the experimental AI motion is on. WideGlide's content
/// script reads `data-oxide-ai-motion` on the page's root element.
fn ai_motion_js(on: bool) -> String {
    format!(
        "(function f(){{var d=document.documentElement;if(!d){{return setTimeout(f,0);}}if({on})d.dataset.oxideAiMotion='1';else delete d.dataset.oxideAiMotion;}})();"
    )
}

enum UserEvent {
    /// From the native AI motion engine.
    Ai(ai_native::Reply),
    /// The TensorRT for RTX download finished (true: it worked).
    AiPackDone(bool),
    /// A message from an iframe's AI bridge (only AI messages are taken from iframes).
    FrameMessage { tab: u32, frame: u32, body: String },
    /// The AI motion set-up moved on (download progress): the toolbars' pill is updated.
    AiProgress,
    /// The graphics card was looked at (None: no NVIDIA card or driver).
    AiDetected(Option<ai_native::Gpu>),
    /// A message from a window's toolbar (tabs, address bar, buttons).
    Toolbar(tao::window::WindowId, String),
    /// A message from a web page in a tab. `source` is the page that sent it.
    Page { tab: u32, source: String, body: String },
    Title(u32, String),
    Load { tab: u32, started: bool, url: String },
    OpenTab(String),
    Blocked(u32),
    FiltersReady,
    /// A Web Store download finished (folder name, unpacked folder or error).
    ExtensionDownloaded { folder: String, result: Result<PathBuf, String> },
    /// The installed extensions or their status changed.
    ExtensionsChanged,
    /// A Chrome theme was downloaded into the themes folder.
    ThemeInstalled(String),
    /// An import from another browser finished.
    ImportDone(importer::ImportResult),
    /// A page entered or left fullscreen (a video's fullscreen button).
    Fullscreen(u32, bool),
    /// Links from another app (or a second start of Oxide).
    External(Vec<String>),
    /// A download started, moved on or finished.
    Download(DownloadEvent),
    FindCount(String, u64),
    /// Every 5 seconds: update the memory figure; every 30: check which background tabs should sleep.
    Tick(u64),
    /// While a tab is being dragged between windows: the mouse position (physical pixels), polled by Oxide.
    TearMove(i32, i32),
    /// The mouse button came up: the drag is over.
    TearEnd(i32, i32),
    /// An update check finished (`manual`: the user clicked "Check for updates").
    UpdateChecked { result: Result<Option<updater::Release>, String>, manual: bool },
    /// Update download progress, in percent.
    UpdateProgress(u8),
    /// The update's installer was downloaded and checked (or failed).
    UpdateDownloaded(Result<PathBuf, String>),
    /// A screenshot of a page was taken (PNG bytes) or failed. `title` names the file.
    Screenshot { title: String, result: Result<Vec<u8>, String> },
    /// A tab started or stopped playing sound, or was muted / unmuted.
    Audio { tab: u32, playing: bool, muted: bool },
    /// A service worker began starting a few seconds ago: is it still at it?
    WorkerCheck { tab: u32, worker: String, start: u64 },
    /// A tab's zoom changed.
    Zoom { tab: u32, factor: f64 },
    /// SponsorBlock's segments for a YouTube video, for the tab that asked.
    Sponsor { tab: u32, video: String, segments: Vec<Value> },
    /// The address changed without a page load (a site changing it from script).
    UrlChanged { tab: u32, url: String },
    /// The user clicked into a tab's page (used by split screen to know which side is in use).
    TabFocused(u32),
    /// Site permissions, read for a tab's site info or the permissions page (`tab`: who asked).
    Permissions { tab: u32, list: Vec<(i32, String, i32)> },
    /// A small picture of a tab, for its hover preview.
    Thumb { tab: u32, data: String },
    /// A site app's icon was fetched (or not): finish installing it.
    AppIcon { app: apps::SiteApp, png: Option<Vec<u8>>, tab: Option<u32> },
}

/// State that the built-in pages need. Shared with the custom-protocol handler, so it must be thread-safe.
struct Shared {
    store: Arc<Mutex<Store>>,
    extensions: Arc<Mutex<Vec<ExtensionInfo>>>,
    filters: Arc<Mutex<FilterStatus>>,
    import: Arc<Mutex<ImportStatus>>,
    vault: Arc<Mutex<passwords::Vault>>,
    downloads: Arc<Mutex<Vec<storage::Download>>>,
    /// Oxide was set up by the installer (Windows knows it as a browser).
    installed: bool,
    data_dir: PathBuf,
    ext_dir: PathBuf,
    filters_dir: PathBuf,
    themes_dir: PathBuf,
    /// What each WebView2 process is (for the task manager), refreshed by the app.
    procs: Arc<Mutex<std::collections::HashMap<u32, memory::ProcessLabel>>>,
    /// The open tabs, for the task manager.
    tab_info: Mutex<Vec<memory::TabInfo>>,
    /// Update check / download state, for the update bar and Settings.
    update: Mutex<updater::Status>,
    /// The WebView2 start-up arguments Oxide is running with (proxy, SmartScreen…).
    started_args: String,
    /// Saved addresses and payment cards.
    autofill: Arc<Mutex<autofill::Autofill>>,
    /// The main Oxide data folder (the default profile's), and the profile this copy runs ("" = default).
    root_dir: PathBuf,
    profile: String,    /// The last pop-up menu shown, sent again when the menu's page finishes loading.
    popup_payload: Mutex<String>,
    /// The experimental native AI motion engine (TensorRT for RTX).
    ai: Mutex<ai_host::AiState>,
}

impl Shared {
    /// The folder of the theme in use, if any.
    fn theme_dir(&self) -> Option<PathBuf> {
        let id = self.store.lock().unwrap().settings.theme.clone();
        if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
            return None;
        }
        let dir = self.themes_dir.join(&id);
        themes::is_theme(&dir).then_some(dir)
    }

    fn theme_version(&self) -> String {
        self.store.lock().unwrap().settings.theme.clone()
    }
}

struct Tab {
    id: u32,
    webview: WebView,
    title: String,
    url: String,
    loading: bool,
    blocked: Rc<Cell<u32>>,
    cosmetic_exceptions: HashSet<String>,
    generichide: bool,
    /// Private tab: nothing is saved to history or the session, cookies go when it closes.
    private: bool,
    /// Token given to this page's password picker; required to fill a password.
    pw_token: Option<String>,
    pending_login: Option<PendingLogin>,
    /// When the tab was last on screen, and whether memory saver has put it to sleep.
    last_active: std::time::Instant,
    sleeping: bool,
    /// Unloaded by the RAM limiter: its page was closed to free memory and reloads when the tab is clicked.
    discarded: bool,
    /// The tab group it's in, if any.
    group: Option<u32>,
    /// Token given to this page's address/card picker; required to fill a card.
    af_token: Option<String>,
    /// Pinned: a small icon-only tab kept at the left of the strip.
    pinned: bool,
    /// Playing sound right now, and muted.
    audio: bool,
    muted: bool,
    /// The page's zoom (1.0 = 100%).
    zoom: f64,
    /// A small picture of the page for the tab hover preview (data: URL).
    thumb: Option<String>,
    /// The container it's in (its own cookies and sign-ins), if any.
    container: Option<String>,
    /// Native AI motion: the page frames (0: top) that asked for the engine, and the memory shared with each.
    ai_waiting: HashSet<u32>,
    /// When the engine last sent this tab a motion map (and the average time a frame takes), for the
    /// toolbar's live pill.
    /// AI motion on this tab: when the page last sent a frame, the average ms a map, when the last map came.
    ai_live: Option<(std::time::Instant, f32, Option<std::time::Instant>)>,
    ai_pushed: Option<std::time::Instant>,
    #[cfg(windows)]
    ai_bufs: std::collections::HashMap<u32, (win::SharedBuffer, (usize, usize))>,
}

/// A colored, named group of tabs that can be folded up.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct TabGroup {
    id: u32,
    name: String,
    color: String,
    collapsed: bool,
}

const GROUP_COLORS: &[&str] = &["grey", "blue", "red", "yellow", "green", "pink", "purple", "cyan", "orange"];

struct App {
    window: Window,
    toolbar: WebView,
    context: WebContext,
    tabs: Vec<Tab>,
    active: usize,
    next_id: u32,
    proxy: EventLoopProxy<UserEvent>,
    shared: Arc<Shared>,
    engine: SharedEngine,
    quit: bool,
    /// Start Oxide again after quitting (to apply network settings).
    restart: bool,
    /// Recently closed tabs, for Ctrl+Shift+T.
    closed_tabs: Vec<String>,
    find_open: bool,
    /// Address-bar suggestions showing (the toolbar grows over the page by this many rows).
    suggest_rows: usize,
    /// A page is fullscreen (video) / F11 fullscreen.
    page_fullscreen: bool,
    f11: bool,
    /// The download panel (made the first time it's shown), and whether it's showing.
    dl_panel: Option<WebView>,
    dl_panel_shown: bool,
    /// The side bar (icon rail + drawer), and whether its drawer is open.
    sidebar: Option<WebView>,
    drawer_open: bool,
    /// When a download panel last closed (clicking the button that closed it shouldn't reopen it).
    dl_panel_closed: Option<std::time::Instant>,
    /// Glass: each window's wallpaper layer, drawn behind its pages (only while Glass is on).
    glass_backdrops: std::collections::HashMap<tao::window::WindowId, WebView>,
    /// Oxide's other windows. The fields above (window, toolbar, tabs…) belong to the window being worked on;
    /// `make_current_*` swaps another window's state in.
    others: Vec<WinState>,
    /// The window the user is using; it is made current again after every event.
    focused: tao::window::WindowId,
    /// A new window to open once the event loop can (a torn-off tab, or Ctrl+N).
    pending_window: Option<PendingWindow>,
    /// A tab being dragged out of / between windows.
    tear: Option<Tear>,
    /// When Oxide started, and whether the user has clicked or typed anything since (see `UserEvent::OpenTab`).
    started_at: std::time::Instant,
    user_acted: bool,
    /// A hidden, ready-made window, so a tab pulled off the strip gets a window instantly (made when a tab drag starts).
    spare: Option<WinState>,
    want_spare: bool,
    /// The update bar was closed with "Later" (it comes back at the next check).
    update_bar_hidden: bool,
    /// Each tab's iframes (by tab id), for AI motion in embedded video players.
    #[cfg(windows)]
    tab_frames: std::collections::HashMap<u32, win::Frames>,
    /// Service workers that are starting, per tab (see workers.rs).
    #[cfg(windows)]
    tab_workers: std::collections::HashMap<u32, Rc<RefCell<workers::Watch>>>,
    /// Tab groups (in any window; a tab keeps its group when it moves to another window).
    groups: Vec<TabGroup>,
    next_group: u32,
    /// The pop-up menu (tab and group menus, tab search, screenshot, profiles) and whether it's showing.
    popup: Option<WebView>,
    popup_shown: bool,
    popup_rect: (f64, f64, f64, f64),
    /// Split screen: the two tabs shown side by side (left, right) and where the divider is (0..1).
    split: Option<(u32, u32)>,
    split_ratio: f64,
    /// An installed site app's window (its app id): slim title bar, no tabs.
    app_mode: Option<String>,
    /// Which pop-up menu is showing (e.g. "siteinfo", "preview").
    popup_kind: String,
    /// The mouse in the window (logical pixels), and a split-screen divider being dragged.
    cursor: (f64, f64),
    split_drag: bool,
    /// Oxide was started for a site app only: the last session's tabs come back in the first normal window.
    restore_pending: bool,
}

/// A tab dragged off its tab strip. While the mouse button is down it's either in its own window that follows
/// the mouse (`floating`), or docked in some window's tab strip, moving along it (`docked`).
struct Tear {
    tab: u32,
    /// Where the mouse holds the tab, from the window's top-left corner (physical pixels).
    grab: (i32, i32),
    floating: Option<tao::window::WindowId>,
    docked: Option<tao::window::WindowId>,
    /// A window for it is being created.
    opening: bool,
}

/// Download events, from WebView2 (with progress) or, elsewhere, from wry.
pub enum DownloadEvent {
    Started { id: u64, url: String, path: String, total: u64 },
    Progress { id: u64, received: u64, total: u64 },
    Done { id: u64, path: String, ok: bool },
}

/// One browser window's own state (see `App::others`).
struct WinState {
    window: Window,
    toolbar: WebView,
    tabs: Vec<Tab>,
    active: usize,
    find_open: bool,
    suggest_rows: usize,
    page_fullscreen: bool,
    f11: bool,
    dl_panel: Option<WebView>,
    dl_panel_shown: bool,
    sidebar: Option<WebView>,
    drawer_open: bool,
    popup: Option<WebView>,
    popup_shown: bool,
    popup_rect: (f64, f64, f64, f64),
    split: Option<(u32, u32)>,
    split_ratio: f64,
    app_mode: Option<String>,
}

struct PendingWindow {
    /// Tab to move into the new window (None: a new window with a new tab).
    tab: Option<u32>,
    /// Where to put the window (screen position, physical pixels).
    at: Option<(i32, i32)>,
    /// The mouse button is still down: the new window follows the mouse until it's let go.
    drag: bool,
    /// Open it as an installed site app's window (app id).
    app: Option<String>,
    /// Open it with this page instead of the New Tab page.
    url: Option<String>,
}

/// Is the left mouse button held down right now?
fn left_button_down() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
        (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0
    }
    #[cfg(not(windows))]
    false
}

/// The mouse position on the screen (physical pixels).
fn cursor_position() -> Option<(i32, i32)> {
    #[cfg(windows)]
    unsafe {
        let mut p = windows::Win32::Foundation::POINT::default();
        windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p).ok()?;
        Some((p.x, p.y))
    }
    #[cfg(not(windows))]
    None
}

/// Creates a browser window (no title bar: the tab strip is the title bar).
fn build_window(
    target: &tao::event_loop::EventLoopWindowTarget<UserEvent>,
    at: Option<(i32, i32)>,
    size: Option<tao::dpi::PhysicalSize<u32>>,
    focused: bool,
) -> Window {
    let builder = WindowBuilder::new().with_decorations(false).with_focused(focused);
    #[cfg(windows)]
    let builder = {
        use tao::platform::windows::WindowBuilderExtWindows;
        builder.with_undecorated_shadow(true)
    };
    let builder = builder
        .with_title(APP_NAME)
        .with_min_inner_size(tao::dpi::LogicalSize::new(520.0, 320.0));
    let builder = match size {
        Some(sz) => builder.with_inner_size(sz),
        None => builder.with_inner_size(tao::dpi::LogicalSize::new(1280.0, 820.0)),
    };
    let builder = match at {
        Some((x, y)) => builder.with_position(tao::dpi::PhysicalPosition::new(x, y)),
        None => builder,
    };
    let window = builder.build(target).expect("could not create the window");
    if let Ok(icon) = tao::window::Icon::from_rgba(ICON_RGBA.to_vec(), 64, 64) {
        window.set_window_icon(Some(icon));
    }
    window
}

/// Creates a window's tab strip and toolbar.
fn build_toolbar(
    context: &mut WebContext,
    window: &Window,
    shared: &Arc<Shared>,
    proxy: &EventLoopProxy<UserEvent>,
    app: bool,
) -> wry::Result<WebView> {
    let p = proxy.clone();
    let wid = window.id();
    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
    let skip_protocol = cfg!(target_os = "linux") && context.is_custom_protocol_registered("oxide");
    let builder = WebViewBuilder::new_with_web_context(context)
        .with_url(format!("{INTERNAL_PREFIX}toolbar{}", if app { "?app" } else { "" }))
        .with_bounds(Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(size.width, TOOLBAR_HEIGHT).into(),
        })
        .with_background_color((27, 28, 33, 255))
        .with_ipc_handler(move |request: Request<String>| {
            let _ = p.send_event(UserEvent::Toolbar(wid, request.body().clone()));
        });
    // Theme images for the tab strip and toolbar come from http://oxide.localhost/theme-image/.
    let builder = if skip_protocol {
        builder
    } else {
        let shared = shared.clone();
        builder.with_custom_protocol("oxide".into(), move |_id, request| serve_internal(&shared, request))
    };
    #[cfg(windows)]
    let builder = builder
        .with_browser_extensions_enabled(true)
        .with_additional_browser_args(shared.started_args.clone());
    builder.build_as_child(window)
}

fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let dir = base.join("OxideBrowser");
    // Keep bookmarks, history, logins and extensions from when the browser was called Rust Browser.
    let old = base.join("RustBrowser");
    if !dir.exists() && old.is_dir() && fs::rename(&old, &dir).is_ok() {
        let map = dir.join("extensions.json");
        if let Ok(text) = fs::read_to_string(&map) {
            let _ = fs::write(&map, text.replace("RustBrowser", "OxideBrowser"));
        }
    }
    dir
}

/// The built-in video enhancer, WideGlide: written to its version's folder if needed, loaded (or switched on
/// or off) in the browser's profile, with older copies removed. Errors go to oxide.log; never stops startup.
#[cfg(windows)]
fn sync_wideglide(webview: &WebView, data_dir: &std::path::Path, enabled: bool) {
    let log_dir = data_dir.to_path_buf();
    let log: std::rc::Rc<dyn Fn(String)> = std::rc::Rc::new(move |m: String| builtin::log(&log_dir, &m));
    let folder = match builtin::ensure_wideglide(data_dir) {
        Ok(f) => f,
        Err(e) => return (*log)(format!("WideGlide: could not write its files: {e}")),
    };
    let on_removed: std::rc::Rc<dyn Fn(PathBuf)> = std::rc::Rc::new(|f: PathBuf| {
        let _ = fs::remove_dir_all(f);
    });
    win::sync_builtin(
        webview,
        builtin::WIDEGLIDE_NAME,
        folder,
        enabled,
        data_dir.join("builtin.json"),
        data_dir.join("extensions.json"),
        log,
        on_removed,
    );
}

/// The WebView2 profile a container's tabs use.
/// youtube.com and its subdomains (www, m, music).
fn is_youtube(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h == "youtube.com" || h.ends_with(".youtube.com")))
        .unwrap_or(false)
}

/// The Glass settings: (mode, text, clear, dark, dark mode for every site).
type GlassCfg = (String, String, u8, bool, bool);

fn glass_cfg(s: &storage::Settings) -> GlassCfg {
    (s.glass_mode.clone(), s.glass_text.clone(), s.glass_clear, s.glass_dark, s.dark_all)
}

fn glass_json(g: &GlassCfg) -> Value {
    json!({"mode": g.0, "text": g.1, "clear": g.2, "dark": g.3, "darkAll": g.4})
}

/// Dark mode for every site: web pages are told you prefer dark, so sites with a dark theme use it.
fn apply_page_theme(view: &WebView, dark: bool) {
    #[cfg(windows)]
    {
        use wry::WebViewExtWindows;
        let _ = view.set_theme(if dark { wry::Theme::Dark } else { wry::Theme::Auto });
    }
    #[cfg(not(windows))]
    let _ = (view, dark);
}

/// Sets the Glass settings before a page's own scripts run.
fn glass_cfg_js(g: &GlassCfg) -> String {
    format!("window.__oxideGlassCfg = {};", glass_json(g))
}

/// A page's default background: see-through with Glass on, white otherwise.
fn glass_page_background(mode: &str) -> (u8, u8, u8, u8) {
    if mode == "off" { (255, 255, 255, 255) } else { (0, 0, 0, 0) }
}

/// netflix.com and its subdomains.
fn is_netflix(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h == "netflix.com" || h.ends_with(".netflix.com")))
        .unwrap_or(false)
}

/// The Netflix settings, as netflix.js reads them.
fn netflix_settings_js(s: &storage::Settings) -> String {
    format!(
        "window.__oxideNfSettings && __oxideNfSettings({})",
        json!({"ads": s.netflix_skip_ads, "intros": s.netflix_skip_intros, "still": s.netflix_still_watching})
    )
}

#[cfg_attr(not(windows), allow(dead_code))]
fn container_profile(id: &str) -> String {
    format!("Container-{id}")
}

fn favicon_for(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" || url.starts_with(INTERNAL_PREFIX) {
        return None;
    }
    Some(format!("{}/favicon.ico", parsed.origin().ascii_serialization()))
}

fn is_web_page(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://")) && !url.starts_with(INTERNAL_PREFIX)
}

fn serve_internal(shared: &Shared, request: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let path = request.uri().path().to_string();
    if let Some(rel) = path.strip_prefix("/theme-image/") {
        let rel = url::form_urlencoded::parse(rel.as_bytes()).map(|(k, _)| k.into_owned()).next().unwrap_or_default();
        let file = shared.theme_dir().and_then(|dir| themes::safe_path(&dir, &rel));
        return match file.and_then(|f| fs::read(&f).ok().map(|bytes| (themes::content_type(&f), bytes))) {
            Some((mime, bytes)) => Response::builder()
                .header("Content-Type", mime)
                .header("Cache-Control", "max-age=86400")
                .body(Cow::Owned(bytes))
                .unwrap(),
            None => Response::builder().status(404).body(Cow::Borrowed(&b""[..])).unwrap(),
        };
    }
    // The tab strip and toolbar. Loaded from here (not as a bare HTML string) so its theme images load:
    // WebView2 doesn't pass a string-loaded page's image requests to this handler.
    // Where the native AI motion engine stands, for Settings.
    if path == "/ai-status" {
        let on = shared.store.lock().unwrap().settings.ai_motion;
        let (state, text) = shared.ai.lock().unwrap().status.describe();
        let body = serde_json::json!({"on": on, "state": state, "text": text}).to_string();
        return Response::builder()
            .header("Content-Type", "application/json")
            .header("Cache-Control", "no-store")
            .body(Cow::Owned(body.into_bytes()))
            .unwrap();
    }
    if path == "/toolbar" {
        return Response::builder()
            .header("Content-Type", "text/html; charset=utf-8")
            .header("Cache-Control", "no-store")
            .body(Cow::Borrowed(TOOLBAR_HTML.as_bytes()))
            .unwrap();
    }
    // Glass: the wallpaper layer behind the pages, and the wallpaper pictures it shows.
    if path == "/glass-backdrop" {
        return Response::builder()
            .header("Content-Type", "text/html; charset=utf-8")
            .body(Cow::Borrowed(pages::GLASS_BACKDROP_HTML.as_bytes()))
            .unwrap();
    }
    #[cfg(windows)]
    if path == "/wallpaper" {
        let i: usize = request.uri().query().unwrap_or("").split('&')
            .find_map(|kv| kv.strip_prefix("i=")).and_then(|v| v.parse().ok()).unwrap_or(0);
        if let Some(w) = win::wallpapers().get(i) {
            if let Ok(bytes) = std::fs::read(&w.path) {
                let ext = std::path::Path::new(&w.path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                let ct = match ext.as_str() {
                    "png" => "image/png", "bmp" => "image/bmp", "webp" => "image/webp", "gif" => "image/gif",
                    "mp4" | "m4v" => "video/mp4", "webm" => "video/webm", "mov" => "video/quicktime",
                    _ => "image/jpeg",
                };
                return Response::builder()
                    .header("Content-Type", ct)
                    .header("Cache-Control", "max-age=31536000")
                    .body(Cow::Owned(bytes))
                    .unwrap();
            }
        }
    }
    // The side bar and the numbers and settings it shows.
    if path == "/sidebar" {
        return Response::builder()
            .header("Content-Type", "text/html; charset=utf-8")
            .body(Cow::Borrowed(pages::SIDEBAR_HTML.as_bytes()))
            .unwrap();
    }
    if path == "/sidebar.json" {
        let (settings, version) = {
            let st = shared.store.lock().unwrap();
            (st.settings.clone(), updater::CURRENT)
        };
        let update = match &*shared.update.lock().unwrap() {
            updater::Status::Idle => json!({"phase": "idle"}),
            updater::Status::Checking => json!({"phase": "checking"}),
            updater::Status::UpToDate => json!({"phase": "uptodate"}),
            updater::Status::Available(r) => json!({"phase": "available", "version": r.version}),
            updater::Status::Downloading(r, pct) => json!({"phase": "downloading", "version": r.version, "progress": pct}),
            updater::Status::Installing => json!({"phase": "installing"}),
            updater::Status::Failed(e) => json!({"phase": "failed", "error": e}),
        };
        let tabs = shared.tab_info.lock().unwrap().clone();
        let themes: Vec<Value> = themes::list(&shared.themes_dir)
            .into_iter()
            .map(|t| json!({"id": t.id, "name": t.name, "frame": t.frame, "toolbar": t.toolbar}))
            .collect();
        let s = &settings;
        let body = json!({
            "version": version,
            "update": update,
            "autoUpdate": s.auto_update,
            "network": {
                "mode": s.proxy_mode, "scheme": s.proxy_scheme, "host": s.proxy_host, "port": s.proxy_port,
                "bypass": s.proxy_bypass, "torPort": s.tor_port, "webrtc": s.webrtc_protect, "smartscreen": s.smartscreen,
                "restartNeeded": network::browser_args(s) != shared.started_args,
            },
            "perf": {
                "saver": s.memory_saver, "limitMb": s.ram_limit_mb, "hard": s.ram_hard_limit,
                "total": memory::total(), "system": memory::system_total(),
                "tabs": tabs.len(), "sleeping": tabs.iter().filter(|t| t.sleeping).count(),
                "unloaded": tabs.iter().filter(|t| t.unloaded).count(),
            },
            "theme": s.theme,
            "themes": themes,
            "glass": {"mode": s.glass_mode, "text": s.glass_text, "clear": s.glass_clear, "dark": s.glass_dark, "darkAll": s.dark_all, "bookmarksBar": s.show_bookmarks_bar},
        });
        return Response::builder()
            .header("Content-Type", "application/json")
            .header("Cache-Control", "no-store")
            .body(Cow::Owned(serde_json::to_vec(&body).unwrap_or_default()))
            .unwrap();
    }
    // An installed site app's icon (for its title bar).
    if let Some(id) = path.strip_prefix("/app-icon/") {
        let id: String = url::form_urlencoded::parse(id.as_bytes()).map(|(k, _)| k.into_owned()).next().unwrap_or_default();
        let safe = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        return match safe.then(|| fs::read(apps::icon_png_path(&shared.data_dir, &id)).ok()).flatten() {
            Some(png) => Response::builder().header("Content-Type", "image/png").body(Cow::Owned(png)).unwrap(),
            None => Response::builder().header("Content-Type", "image/png").body(Cow::Borrowed(LOGO_PNG)).unwrap(),
        };
    }
    // Oxide's pop-up menus (tab and group menus, tab search, screenshot, profiles).
    if path == "/popup" {
        return Response::builder()
            .header("Content-Type", "text/html; charset=utf-8")
            .body(Cow::Borrowed(POPUP_HTML.as_bytes()))
            .unwrap();
    }
    // The download panel and its list (most recent first, with live progress).
    if path == "/downloads-panel" {
        return Response::builder()
            .header("Content-Type", "text/html; charset=utf-8")
            .body(Cow::Borrowed(pages::DOWNLOAD_PANEL_HTML.as_bytes()))
            .unwrap();
    }
    if path == "/downloads.json" {
        let list = shared.downloads.lock().unwrap();
        let recent: Vec<Value> = list
            .iter()
            .rev()
            .take(5)
            .map(|d| {
                let name = std::path::Path::new(&d.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let host = url::Url::parse(&d.url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
                json!({"id": d.id, "time": d.time, "name": name, "path": d.path, "state": d.state, "received": d.received, "total": d.total,
                       "host": host, "exists": d.state != "Done" || std::path::Path::new(&d.path).exists()})
            })
            .collect();
        let json = serde_json::to_vec(&recent).unwrap_or_default();
        return Response::builder()
            .header("Content-Type", "application/json")
            .header("Cache-Control", "no-store")
            .body(Cow::Owned(json))
            .unwrap();
    }
    // Live numbers for the task manager page.
    if path == "/memory.json" {
        let labels = shared.procs.lock().unwrap().clone();
        let tabs = shared.tab_info.lock().unwrap().clone();
        let limit = shared.store.lock().unwrap().settings.ram_limit_mb as u64 * 1024 * 1024;
        let json = serde_json::to_vec(&memory::report(&labels, tabs, limit)).unwrap_or_default();
        return Response::builder()
            .header("Content-Type", "application/json")
            .header("Cache-Control", "no-store")
            .body(Cow::Owned(json))
            .unwrap();
    }
    if path == "/logo.png" {
        return Response::builder()
            .header("Content-Type", "image/png")
            .body(Cow::Borrowed(LOGO_PNG))
            .unwrap();
    }
    let theme_list = themes::list(&shared.themes_dir);
    let ntp_css = themes::ntp_css(shared.theme_dir().as_deref(), &shared.theme_version());
    let ext_dir = shared.ext_dir.to_string_lossy().into_owned();
    let filters_dir = shared.filters_dir.to_string_lossy().into_owned();
    let (status, html) = {
        let store = shared.store.lock().unwrap();
        let extensions = shared.extensions.lock().unwrap();
        let filters = shared.filters.lock().unwrap();
        let import = shared.import.lock().unwrap();
        let vault = shared.vault.lock().unwrap();
        let downloads = shared.downloads.lock().unwrap();
        let update_status = shared.update.lock().unwrap().clone();
        let autofill = shared.autofill.lock().unwrap();
        let app_list = apps::load(&shared.data_dir);
        let ctx = pages::PageContext {
            store: &store,
            extensions: &extensions,
            extensions_dir: &ext_dir,
            filters: &filters,
            filters_dir: &filters_dir,
            import: &import,
            vault: &vault,
            downloads: &downloads,
            themes: &theme_list,
            ntp_css: &ntp_css,
            installed: shared.installed,
            restart_needed: network::browser_args(&store.settings) != shared.started_args,
            update: &update_status,
            autofill: &autofill,
            apps: &app_list,
        };
        pages::render(&path, &ctx)
    };
    Response::builder()
        .status(status)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Cache-Control", "no-store")
        // Web pages must not be able to embed these pages (they can change settings).
        .header("X-Frame-Options", "DENY")
        .body(Cow::Owned(html.into_bytes()))
        .unwrap()
}

fn start_filters(shared: &Arc<Shared>, engine: &SharedEngine, proxy: &EventLoopProxy<UserEvent>, force: bool) {
    if let Ok(mut status) = shared.filters.lock() {
        status.loading = true;
    }
    let status = shared.filters.clone();
    let proxy = proxy.clone();
    filters::load_engine(shared.filters_dir.clone(), engine.clone(), force, move |report| {
        if let Ok(mut s) = status.lock() {
            s.loading = false;
            s.lists = report.lists;
            s.errors = report.errors;
        }
        let _ = proxy.send_event(UserEvent::FiltersReady);
    });
}

impl App {
    fn logical_size(&self) -> (f64, f64) {
        let size = self.window.inner_size().to_logical::<f64>(self.window.scale_factor());
        (size.width, size.height)
    }

    /// The toolbar grows when the active tab is showing the "Save password?" bar.
    fn is_fullscreen(&self) -> bool {
        self.page_fullscreen || self.f11
    }

    /// The toolbar's height: tab strip and address bar, plus the bars that are showing.
    fn toolbar_height(&self) -> f64 {
        if self.is_fullscreen() {
            return 0.0;
        }
        if self.app_mode.is_some() {
            return APP_BAR_HEIGHT + if self.find_open { FIND_BAR_HEIGHT } else { 0.0 };
        }
        let mut h = TOOLBAR_HEIGHT;
        if self.shared.store.lock().unwrap().settings.show_bookmarks_bar {
            h += BOOKMARKS_BAR_HEIGHT;
        }
        if self.active_tab().map(|t| t.pending_login.as_ref().map_or(false, |l| l.ready)).unwrap_or(false) {
            h += PASSWORD_BAR_HEIGHT;
        }
        if self.find_open {
            h += FIND_BAR_HEIGHT;
        }
        if self.update_bar_state().is_some() {
            h += UPDATE_BAR_HEIGHT;
        }
        h
    }

    /// What the update bar shows, or None when it's hidden.
    fn update_bar_state(&self) -> Option<Value> {
        if self.update_bar_hidden {
            return None;
        }
        match &*self.shared.update.lock().unwrap() {
            updater::Status::Available(r) => Some(json!({"phase": "available", "version": r.version})),
            updater::Status::Downloading(r, pct) => Some(json!({"phase": "downloading", "version": r.version, "progress": pct})),
            updater::Status::Installing => Some(json!({"phase": "installing"})),
            _ => None,
        }
    }

    // ---- Downloads ---------------------------------------------------------------------------

    fn on_download(&mut self, event: DownloadEvent) {
        match event {
            DownloadEvent::Started { id, url, path, total } => {
                {
                    let mut list = self.shared.downloads.lock().unwrap();
                    list.push(storage::Download { url, path, state: "Downloading".into(), time: storage::now(), id, total, received: 0 });
                    if list.len() > 300 {
                        list.remove(0);
                    }
                    self.shared.store.lock().unwrap().save_downloads(&list);
                }
                self.reload_internal_pages("downloads");
                self.dl_indicator("start");
                // Like Chrome: the panel drops down by itself for a few seconds.
                self.show_dl_panel(true);
            }
            DownloadEvent::Progress { id, received, total } => {
                if let Some(d) = self.shared.downloads.lock().unwrap().iter_mut().rev().find(|d| d.id == id) {
                    d.received = received;
                    if total > 0 {
                        d.total = total;
                    }
                }
                self.dl_indicator("");
            }
            DownloadEvent::Done { id, path, ok } => {
                {
                    let mut list = self.shared.downloads.lock().unwrap();
                    if let Some(d) = list.iter_mut().rev().find(|d| d.id == id && d.state == "Downloading") {
                        d.state = if ok { "Done".into() } else { "Failed".into() };
                        d.time = storage::now();
                        if !path.is_empty() {
                            d.path = path;
                        }
                        if ok {
                            if d.total == 0 {
                                d.total = std::fs::metadata(&d.path).map(|m| m.len()).unwrap_or(0);
                            }
                            d.received = d.total;
                        }
                    }
                    self.shared.store.lock().unwrap().save_downloads(&list);
                }
                self.reload_internal_pages("downloads");
                self.dl_indicator(if ok { "done" } else { "failed" });
            }
        }
    }

    /// Safety net: a download still shown as running whose complete file is already on disk is finished.
    /// (WebView2 writes to a temporary ".crdownload" file and only creates the real file when done.)
    fn finish_stuck_downloads(&mut self) {
        let finished = {
            let mut list = self.shared.downloads.lock().unwrap();
            let now = storage::now();
            let mut any = false;
            for d in list.iter_mut().filter(|d| d.state == "Downloading" && now.saturating_sub(d.time) >= 3 && !d.path.is_empty()) {
                let Ok(meta) = std::fs::metadata(&d.path) else { continue };
                let size = meta.len();
                let partial = std::path::Path::new(&format!("{}.crdownload", d.path)).exists();
                if meta.is_file() && !partial && (d.total == 0 || size >= d.total) && (d.total > 0 || size > 0) {
                    d.state = "Done".into();
                    d.time = now;
                    d.total = d.total.max(size);
                    d.received = d.total;
                    any = true;
                }
            }
            if any {
                self.shared.store.lock().unwrap().save_downloads(&list);
            }
            any
        };
        if finished {
            self.reload_internal_pages("downloads");
            self.for_all_windows(|app| app.dl_indicator("done"));
        }
    }

    /// Overall progress of downloads still running: (how many, percent or -1 when sizes aren't known).
    fn dl_progress(&self) -> (usize, i64) {
        let list = self.shared.downloads.lock().unwrap();
        let active: Vec<_> = list.iter().filter(|d| d.state == "Downloading").collect();
        let (got, total) = active.iter().fold((0u64, 0u64), |(g, t), d| (g + d.received, t + d.total));
        let pct = if active.is_empty() || total == 0 || active.iter().any(|d| d.total == 0) { -1 } else { (got * 100 / total) as i64 };
        (active.len(), pct)
    }

    /// Updates the download button in every window: progress ring, and a bounce / flash for `event`.
    fn dl_indicator(&mut self, event: &str) {
        let (active, pct) = self.dl_progress();
        let js = format!("window.rbDl && rbDl({active}, {pct}, {})", json!(event));
        self.for_all_windows(|app| {
            let _ = app.toolbar.evaluate_script(&js);
        });
    }

    /// Where the download panel goes: under the download button, at the right.
    fn dl_panel_rect(&self) -> Rect {
        let (w, h) = self.logical_size();
        let rows = self.shared.downloads.lock().unwrap().len().clamp(1, 5) as f64;
        let height = (rows * 64.0 + 96.0).min(h - TOOLBAR_HEIGHT - 10.0).max(120.0);
        let width = 380.0f64.min(w - 20.0);
        Rect {
            position: LogicalPosition::new((w - width - 10.0).max(0.0), TOOLBAR_HEIGHT - 4.0).into(),
            size: LogicalSize::new(width, height).into(),
        }
    }

    /// Shows the download panel in the current window. `auto`: dropped down because a download started, so it
    /// hides again by itself unless the mouse is on it.
    fn show_dl_panel(&mut self, auto: bool) {
        if self.dl_panel.is_none() {
            let wid = self.window.id();
            let p = self.proxy.clone();
            let shared = self.shared.clone();
            let skip_protocol = cfg!(target_os = "linux") && self.context.is_custom_protocol_registered("oxide");
            let rect = self.dl_panel_rect();
            let builder = WebViewBuilder::new_with_web_context(&mut self.context)
                .with_url(format!("{INTERNAL_PREFIX}downloads-panel{}", if auto { "?auto" } else { "" }))
                .with_bounds(rect)
                .with_background_color((32, 34, 40, 255))
                .with_ipc_handler(move |request: Request<String>| {
                    let _ = p.send_event(UserEvent::Toolbar(wid, request.body().clone()));
                });
            let builder = if skip_protocol {
                builder
            } else {
                builder.with_custom_protocol("oxide".into(), move |_id, request| serve_internal(&shared, request))
            };
            // Every web view in Oxide must be made with the same engine options, or WebView2 refuses to make it.
            #[cfg(windows)]
            let builder = builder
                .with_browser_extensions_enabled(true)
                .with_additional_browser_args(self.shared.started_args.clone());
            match builder.build_as_child(&self.window) {
                Ok(panel) => self.dl_panel = Some(panel),
                Err(e) => {
                    eprintln!("could not show the download panel: {e}");
                    return;
                }
            }
        }
        let rect = self.dl_panel_rect();
        if let Some(panel) = &self.dl_panel {
            let _ = panel.set_bounds(rect);
            let _ = panel.set_visible(true);
            #[cfg(windows)]
            win::bring_to_front(panel);
            self.dl_panel_shown = true;
            let _ = panel.evaluate_script(&format!("window.rbPanelOpen && rbPanelOpen({auto})"));
            if !auto {
                let _ = panel.focus();
            }
        }
    }

    fn hide_dl_panel(&mut self) {
        if let Some(panel) = &self.dl_panel {
            let _ = panel.set_visible(false);
        }
        if self.dl_panel_shown {
            self.dl_panel_closed = Some(std::time::Instant::now());
        }
        self.dl_panel_shown = false;
    }

    /// Opens a downloaded file, or shows it in its folder. Only files Oxide downloaded.
    fn open_download(&self, path: &str, show_in_folder: bool) {
        let known = self.shared.downloads.lock().unwrap().iter().any(|d| d.path == path && d.state == "Done");
        if known && std::path::Path::new(path).exists() {
            let mut cmd = std::process::Command::new("explorer");
            if show_in_folder {
                cmd.arg(format!("/select,{path}"));
            } else {
                cmd.arg(path);
            }
            let _ = cmd.spawn();
        }
    }

    /// Asks GitHub for a newer version, in the background.
    fn check_for_updates(&self, manual: bool) {
        {
            let mut status = self.shared.update.lock().unwrap();
            if matches!(*status, updater::Status::Checking | updater::Status::Downloading(..) | updater::Status::Installing) {
                return;
            }
            *status = updater::Status::Checking;
        }
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let result = updater::check();
            let _ = proxy.send_event(UserEvent::UpdateChecked { result, manual });
        });
    }

    /// Downloads the available update and checks it; then `UpdateDownloaded` runs it.
    fn start_update(&mut self) {
        let release = match &*self.shared.update.lock().unwrap() {
            updater::Status::Available(r) => r.clone(),
            _ => return,
        };
        *self.shared.update.lock().unwrap() = updater::Status::Downloading(release.clone(), 0);
        self.update_bar_hidden = false;
        self.refresh_update_ui();
        let p1 = self.proxy.clone();
        let p2 = self.proxy.clone();
        std::thread::spawn(move || {
            let result = updater::download(&release, move |pct| {
                let _ = p1.send_event(UserEvent::UpdateProgress(pct));
            });
            let _ = p2.send_event(UserEvent::UpdateDownloaded(result));
        });
    }

    /// Redraws every window's toolbar (and its height) and the Settings page after an update state change.
    fn refresh_update_ui(&mut self) {
        self.for_all_windows(|app| {
            app.layout();
            app.sync_toolbar();
        });
        self.reload_internal_pages("settings");
    }

    fn toolbar_rect(&self) -> Rect {
        let (w, _) = self.logical_size();
        // While address-bar suggestions show, the toolbar reaches down over the page to hold them.
        let overlay = if self.suggest_rows > 0 { self.suggest_rows as f64 * SUGGESTION_ROW_HEIGHT + 16.0 } else { 0.0 };
        let extra = if self.suggest_rows > 0 { (TOOLBAR_HEIGHT + overlay - self.toolbar_height()).max(0.0) } else { 0.0 };
        Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(w, self.toolbar_height() + extra).into(),
        }
    }

    fn content_rect(&self) -> Rect {
        let (w, h) = self.logical_size();
        let top = self.toolbar_height();
        let left = if self.sidebar_shown() { SIDEBAR_WIDTH } else { 0.0 };
        Rect {
            position: LogicalPosition::new(left, top).into(),
            size: LogicalSize::new((w - left).max(1.0), (h - top).max(1.0)).into(),
        }
    }

    fn sidebar_shown(&self) -> bool {
        !self.is_fullscreen() && self.app_mode.is_none() && self.shared.store.lock().unwrap().settings.show_sidebar
    }

    /// Is this tab on screen (the current tab, or the other half of a split screen)?
    fn on_screen(&self, i: usize) -> bool {
        i == self.active
            || (self.split_visible() && self.split.map_or(false, |(a, b)| self.tabs.get(i).map_or(false, |t| t.id == a || t.id == b)))
    }

    /// Split screen is showing: the tab on screen is one of the split pair, and both are in this window.
    /// (Not while a video is fullscreen: then it fills the window on its own.)
    fn split_visible(&self) -> bool {
        if self.page_fullscreen {
            return false;
        }
        match (self.split, self.tabs.get(self.active)) {
            (Some((a, b)), Some(t)) => (t.id == a || t.id == b) && self.tab_index(a).is_some() && self.tab_index(b).is_some(),
            _ => false,
        }
    }

    /// Where a tab's page goes: the whole page area, or its half of a split screen.
    fn rect_for_tab(&self, id: u32) -> Rect {
        let full = self.content_rect();
        let Some((a, b)) = self.split.filter(|_| self.split_visible()) else { return full };
        if id != a && id != b {
            return full;
        }
        let (x, y) = { let p = full.position.to_logical::<f64>(self.window.scale_factor()); (p.x, p.y) };
        let (w, h) = { let z = full.size.to_logical::<f64>(self.window.scale_factor()); (z.width, z.height) };
        let left_w = ((w - SPLIT_GAP) * self.split_ratio).round().max(120.0);
        let right_w = (w - SPLIT_GAP - left_w).max(120.0);
        if id == a {
            Rect { position: LogicalPosition::new(x, y).into(), size: LogicalSize::new(left_w, h).into() }
        } else {
            Rect { position: LogicalPosition::new(x + left_w + SPLIT_GAP, y).into(), size: LogicalSize::new(right_w, h).into() }
        }
    }

    /// The split-screen divider, if the mouse (logical pixels) is on it.
    fn on_split_divider(&self, x: f64, y: f64) -> bool {
        if !self.split_visible() {
            return false;
        }
        let full = self.content_rect();
        let sf = self.window.scale_factor();
        let p = full.position.to_logical::<f64>(sf);
        let z = full.size.to_logical::<f64>(sf);
        let left_w = ((z.width - SPLIT_GAP) * self.split_ratio).round().max(120.0);
        let dx = p.x + left_w;
        x >= dx - 2.0 && x <= dx + SPLIT_GAP + 2.0 && y >= p.y && y <= p.y + z.height
    }

    /// Shows the tab (or the split pair) that's on screen, at the right place, and hides the rest.
    fn show_tabs(&self) {
        let pair = self.split.filter(|_| self.split_visible());
        for (i, tab) in self.tabs.iter().enumerate() {
            let on = i == self.active || pair.map_or(false, |(a, b)| tab.id == a || tab.id == b);
            if on {
                let _ = tab.webview.set_bounds(self.rect_for_tab(tab.id));
                let _ = tab.webview.set_visible(true);
            } else {
                let _ = tab.webview.set_visible(false);
            }
        }
    }

    /// The side bar: the icon rail down the left, widened over the page while its drawer is open.
    fn sidebar_rect(&self) -> Rect {
        let (w, h) = self.logical_size();
        let top = self.toolbar_height();
        let width = if self.drawer_open { (SIDEBAR_WIDTH + DRAWER_WIDTH).min(w) } else { SIDEBAR_WIDTH };
        Rect {
            position: LogicalPosition::new(0.0, top).into(),
            size: LogicalSize::new(width, (h - top).max(1.0)).into(),
        }
    }

    /// Makes the current window's side bar if it hasn't got one.
    fn ensure_sidebar(&mut self) {
        if self.sidebar.is_some() {
            return;
        }
        let wid = self.window.id();
        let p = self.proxy.clone();
        let shared = self.shared.clone();
        let rect = self.sidebar_rect();
        let skip_protocol = cfg!(target_os = "linux") && self.context.is_custom_protocol_registered("oxide");
        let builder = WebViewBuilder::new_with_web_context(&mut self.context)
            .with_url(format!("{INTERNAL_PREFIX}sidebar"))
            .with_bounds(rect)
            .with_background_color((22, 23, 28, 255))
            .with_ipc_handler(move |request: Request<String>| {
                let _ = p.send_event(UserEvent::Toolbar(wid, request.body().clone()));
            });
        let builder = if skip_protocol {
            builder
        } else {
            builder.with_custom_protocol("oxide".into(), move |_id, request| serve_internal(&shared, request))
        };
        // Same engine options as every other web view in Oxide (WebView2 refuses a view whose options differ).
        #[cfg(windows)]
        let builder = builder
            .with_browser_extensions_enabled(true)
            .with_additional_browser_args(self.shared.started_args.clone());
        match builder.build_as_child(&self.window) {
            Ok(sidebar) => self.sidebar = Some(sidebar),
            Err(e) => eprintln!("could not make the side bar: {e}"),
        }
    }

    /// Puts every background tab in every window to sleep now (from the Performance drawer).
    fn sleep_all_background_tabs(&mut self) {
        self.for_all_windows(|app| {
            let visible: Vec<bool> = (0..app.tabs.len()).map(|i| app.on_screen(i)).collect();
            for (i, tab) in app.tabs.iter_mut().enumerate() {
                if visible[i] || tab.sleeping || tab.discarded || tab.loading {
                    continue;
                }
                #[cfg(windows)]
                {
                    if win::is_playing_audio(&tab.webview) {
                        continue;
                    }
                    win::set_low_memory(&tab.webview, true);
                    win::sleep_tab(&tab.webview);
                }
                tab.sleeping = true;
            }
            app.sync_toolbar();
        });
    }

    fn layout(&self) {
        let _ = self.toolbar.set_visible(!self.is_fullscreen());
        let _ = self.toolbar.set_bounds(self.toolbar_rect());
        if let Some(panel) = &self.dl_panel {
            let _ = panel.set_bounds(self.dl_panel_rect());
        }
        if self.popup_shown {
            if let Some(popup) = &self.popup {
                let _ = popup.set_bounds(self.popup_bounds());
            }
        }
        if let Some(sidebar) = &self.sidebar {
            let shown = self.sidebar_shown();
            let _ = sidebar.set_visible(shown);
            if shown {
                let _ = sidebar.set_bounds(self.sidebar_rect());
            }
        }
        self.show_tabs();
        self.position_glass_backdrop();
    }

    // ---- Windows -------------------------------------------------------------------------------

    /// Swaps the current window's state with `others[k]`, making that window current.
    fn swap_with(&mut self, k: usize) {
        let w = &mut self.others[k];
        std::mem::swap(&mut self.window, &mut w.window);
        std::mem::swap(&mut self.toolbar, &mut w.toolbar);
        std::mem::swap(&mut self.tabs, &mut w.tabs);
        std::mem::swap(&mut self.active, &mut w.active);
        std::mem::swap(&mut self.find_open, &mut w.find_open);
        std::mem::swap(&mut self.suggest_rows, &mut w.suggest_rows);
        std::mem::swap(&mut self.page_fullscreen, &mut w.page_fullscreen);
        std::mem::swap(&mut self.f11, &mut w.f11);
        std::mem::swap(&mut self.dl_panel, &mut w.dl_panel);
        std::mem::swap(&mut self.dl_panel_shown, &mut w.dl_panel_shown);
        std::mem::swap(&mut self.sidebar, &mut w.sidebar);
        std::mem::swap(&mut self.drawer_open, &mut w.drawer_open);
        std::mem::swap(&mut self.popup, &mut w.popup);
        std::mem::swap(&mut self.popup_shown, &mut w.popup_shown);
        std::mem::swap(&mut self.popup_rect, &mut w.popup_rect);
        std::mem::swap(&mut self.split, &mut w.split);
        std::mem::swap(&mut self.split_ratio, &mut w.split_ratio);
        std::mem::swap(&mut self.app_mode, &mut w.app_mode);
    }

    /// Makes the window with this id current. False if there is no such window.
    fn make_current_window(&mut self, wid: tao::window::WindowId) -> bool {
        if self.window.id() == wid {
            return true;
        }
        match self.others.iter().position(|w| w.window.id() == wid) {
            Some(k) => {
                self.swap_with(k);
                true
            }
            None => false,
        }
    }

    /// Makes the window holding this tab current. False if no window has it.
    fn make_current_for_tab(&mut self, tab: u32) -> bool {
        if self.tab_index(tab).is_some() {
            return true;
        }
        match self.others.iter().position(|w| w.tabs.iter().any(|t| t.id == tab)) {
            Some(k) => {
                self.swap_with(k);
                true
            }
            None => false,
        }
    }

    /// Runs `f` with each window current in turn, then makes the starting window current again.
    fn for_all_windows(&mut self, f: impl Fn(&mut App)) {
        f(self);
        for k in 0..self.others.len() {
            self.swap_with(k);
            f(self);
            self.swap_with(k);
        }
    }

    /// The window whose tab strip is under this screen point (physical pixels), other than the current one.
    fn window_strip_at(&self, x: i32, y: i32) -> Option<tao::window::WindowId> {
        self.others.iter().find_map(|w| {
            let pos = w.window.inner_position().ok()?;
            let size = w.window.inner_size();
            let strip = (44.0 * w.window.scale_factor()) as i32;
            let inside = x >= pos.x && x < pos.x + size.width as i32 && y >= pos.y - 8 && y < pos.y + strip;
            (inside && !w.window.is_minimized()).then(|| w.window.id())
        })
    }

    /// Takes a tab out of the current window (its page keeps running) and shows the next tab there.
    fn detach_tab(&mut self, id: u32) -> Option<Tab> {
        let index = self.tab_index(id)?;
        if self.split.map_or(false, |(a, b)| a == id || b == id) {
            self.split = None;
        }
        let tab = self.tabs.remove(index);
        let _ = tab.webview.set_visible(false);
        if !self.tabs.is_empty() {
            let next = if index < self.active || self.active >= self.tabs.len() { self.active.saturating_sub(1) } else { self.active };
            self.active = next.min(self.tabs.len() - 1);
            self.activate(self.active);
        }
        Some(tab)
    }

    /// Puts a tab (taken from another window) into the current window and shows it.
    fn attach_tab(&mut self, tab: Tab) {
        let at = self.tabs.len();
        self.attach_tab_at(tab, at);
    }

    fn attach_tab_at(&mut self, tab: Tab, index: usize) {
        #[cfg(windows)]
        {
            use tao::platform::windows::WindowExtWindows;
            use wry::WebViewExtWindows;
            let _ = tab.webview.reparent(self.window.hwnd());
        }
        let index = index.min(self.tabs.len());
        self.tabs.insert(index, tab);
        self.active = index;
        self.activate(index);
    }

    /// A tab was dragged off the tab strip and let go at (x, y) on the screen.
    fn tear_off(&mut self, id: u32, x: i32, y: i32) {
        // Dropped on another window's tab strip: move it there.
        if let Some(target) = self.window_strip_at(x, y) {
            if let Some(tab) = self.detach_tab(id) {
                let source_empty = self.tabs.is_empty();
                let source = self.window.id();
                self.make_current_window(target);
                self.attach_tab(tab);
                self.window.set_focus();
                self.focused = target;
                if source_empty {
                    self.close_window(source);
                    self.make_current_window(target);
                    self.focused = target;
                    self.window.set_focus();
                }
                self.save_session();
            }
            return;
        }
        if self.tabs.len() == 1 {
            // Its only tab: just move the window there, like Chrome.
            let scale = self.window.scale_factor();
            self.window.set_outer_position(tao::dpi::PhysicalPosition::new(x - (120.0 * scale) as i32, y - (18.0 * scale) as i32));
            return;
        }
        let scale = self.window.scale_factor();
        self.pending_window = Some(PendingWindow {
            tab: Some(id),
            at: Some((x - (120.0 * scale) as i32, y - (18.0 * scale) as i32)),
            drag: false,
            app: None,
            url: None,
        });
    }

    /// Opens the window asked for in `pending_window` (needs the event loop, so it runs after the event).
    fn open_pending_window(&mut self, target: &tao::event_loop::EventLoopWindowTarget<UserEvent>) {
        let Some(pending) = self.pending_window.take() else { return };
        let moved = match pending.tab {
            Some(id) => {
                if !self.make_current_for_tab(id) {
                    return;
                }
                let Some(tab) = self.detach_tab(id) else { return };
                Some(tab)
            }
            None => None,
        };
        // Same size as the window it came from.
        let size = Some(self.window.inner_size()).filter(|_| !self.window.is_maximized());
        let window = build_window(target, pending.at, size, !pending.drag);
        let toolbar = match build_toolbar(&mut self.context, &window, &self.shared, &self.proxy, pending.app.is_some()) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("could not open a window: {e}");
                if let Some(tab) = moved {
                    self.attach_tab(tab);
                }
                return;
            }
        };
        let wid = window.id();
        self.others.push(WinState {
            window,
            toolbar,
            tabs: Vec::new(),
            active: 0,
            find_open: false,
            suggest_rows: 0,
            page_fullscreen: false,
            f11: false,
            dl_panel: None,
            dl_panel_shown: false,
            popup: None,
            popup_shown: false,
            popup_rect: (0.0, 0.0, 0.0, 0.0),
            split: None,
            split_ratio: 0.5,
            app_mode: None,
            sidebar: None,
            drawer_open: false,
        });
        let k = self.others.len() - 1;
        self.swap_with(k);
        if let Some(app_id) = &pending.app {
            self.setup_app_window(app_id);
        }
        self.ensure_sidebar();
        // Oxide was started for a site app only: the first normal window brings back the last session.
        let mut restored = false;
        if self.restore_pending && pending.app.is_none() {
            self.restore_pending = false;
            let session = {
                let store = self.shared.store.lock().unwrap();
                if store.settings.restore_session { store.load_session() } else { storage::Session::default() }
            };
            self.restore_session_tabs(&session);
            restored = !self.tabs.is_empty();
        }
        match (moved, &pending.url) {
            (Some(tab), _) => self.attach_tab(tab),
            (None, Some(url)) => self.new_tab(url),
            (None, None) if restored => {}
            (None, None) => self.new_tab(HOME),
        }
        self.layout();
        if pending.drag {
            // Still being dragged: it follows the mouse (see `tear_move`) and gets focus when it's let go.
            if let Some(t) = self.tear.as_mut() {
                t.floating = Some(wid);
                t.docked = None;
                t.opening = false;
            }
        } else {
            self.window.set_focus();
            self.focused = wid;
        }
        self.save_session();
    }

    /// Notes each step of a tab drag in tear.log (in Oxide's data folder), to find out what went wrong if it misbehaves.
    fn tear_log(&self, msg: &str) {
        use std::io::Write;
        let path = self.shared.data_dir.join("tear.log");
        if msg.starts_with("start") {
            let _ = fs::write(&path, b"");
        }
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{msg}");
        }
    }

    /// Builds the hidden spare window (see `spare`).
    fn make_spare(&mut self, target: &tao::event_loop::EventLoopWindowTarget<UserEvent>) {
        self.want_spare = false;
        if self.spare.is_some() {
            return;
        }
        let size = Some(self.window.inner_size()).filter(|_| !self.window.is_maximized());
        let window = build_window(target, Some((-32000, -32000)), size, false);
        window.set_visible(false);
        match build_toolbar(&mut self.context, &window, &self.shared, &self.proxy, false) {
            Ok(toolbar) => {
                self.spare = Some(WinState {
                    window,
                    toolbar,
                    tabs: Vec::new(),
                    active: 0,
                    find_open: false,
                    suggest_rows: 0,
                    page_fullscreen: false,
                    f11: false,
                    dl_panel: None,
                    dl_panel_shown: false,
                    popup: None,
                    popup_shown: false,
                    popup_rect: (0.0, 0.0, 0.0, 0.0),
                    split: None,
                    split_ratio: 0.5,
                    app_mode: None,
                    sidebar: None,
                    drawer_open: false,
                })
            }
            Err(e) => eprintln!("could not prepare a window: {e}"),
        }
    }

    /// Puts tab `id` (from the current window) into the spare window at (x, y) and shows it. False if there's no spare.
    fn float_in_spare(&mut self, id: u32, at: (i32, i32)) -> bool {
        let Some(spare) = self.spare.take() else { return false };
        let Some(tab) = self.detach_tab(id) else {
            self.spare = Some(spare);
            return false;
        };
        let wid = spare.window.id();
        spare.window.set_outer_position(tao::dpi::PhysicalPosition::new(at.0, at.1));
        spare.window.set_visible(true);
        self.others.push(spare);
        let k = self.others.len() - 1;
        self.swap_with(k);
        self.ensure_sidebar();
        self.attach_tab(tab);
        self.layout();
        self.sync_toolbar();
        if let Some(t) = self.tear.as_mut() {
            t.floating = Some(wid);
            t.docked = None;
            t.opening = false;
        }
        true
    }

    /// A window by id, current or not.
    fn window_by_id(&self, wid: tao::window::WindowId) -> Option<&Window> {
        if self.window.id() == wid {
            return Some(&self.window);
        }
        self.others.iter().find(|w| w.window.id() == wid).map(|w| &w.window)
    }

    /// The window whose tab strip is at this screen point, ignoring `except`. `slack` widens the strip
    /// up and down (physical pixels scale with the window).
    fn strip_window_at(&self, x: i32, y: i32, except: Option<tao::window::WindowId>, slack: f64) -> Option<tao::window::WindowId> {
        std::iter::once(&self.window)
            .chain(self.others.iter().map(|w| &w.window))
            .filter(|w| Some(w.id()) != except && !w.is_minimized() && w.is_visible())
            .find(|w| {
                let Ok(pos) = w.inner_position() else { return false };
                let size = w.inner_size();
                let s = w.scale_factor();
                let (top, bottom) = (pos.y - (slack * s) as i32, pos.y + ((36.0 + slack) * s) as i32);
                x >= pos.x && x < pos.x + size.width as i32 && y >= top && y < bottom
            })
            .map(|w| w.id())
    }

    /// Where a tab dropped at screen x would go in the current window's tab strip (matches the strip's CSS:
    /// 8 px padding, tabs up to 220 px wide with 2 px gaps, then the + button).
    fn strip_index_at(&self, x: i32) -> usize {
        let s = self.window.scale_factor();
        let left = self.window.inner_position().map(|p| p.x).unwrap_or(0);
        let width = self.window.inner_size().width as f64 / s;
        let n = self.tabs.len().max(1) as f64;
        let tab = ((width - 8.0 - 44.0 - 150.0) / n - 2.0).clamp(48.0, 220.0) + 2.0;
        let local = (x - left) as f64 / s - 8.0;
        ((local / tab).floor().max(0.0) as usize).min(self.tabs.len())
    }

    /// Moves the current window with the mouse (called while the button is down on empty tab-strip space).
    /// A maximized window first goes back to its normal size, placed so the same spot of the tab strip stays
    /// under the mouse, the way Chrome and Edge do it. (Windows doesn't do that by itself for a window without
    /// a title bar, so the drag used to do nothing at all while maximized.)
    fn drag_window(&mut self) {
        if self.window.is_maximized() {
            if let (Some((cx, cy)), Ok(pos)) = (cursor_position(), self.window.outer_position()) {
                let max_w = self.window.outer_size().width.max(1) as f64;
                let frac = ((cx - pos.x) as f64 / max_w).clamp(0.0, 1.0);
                let grab_y = (cy - pos.y).clamp(0, 30);
                self.window.set_maximized(false);
                let w = self.window.outer_size().width as f64;
                // Keep the mouse on the tab strip, away from the window buttons at the right end.
                let x_in = (frac * w).clamp(40.0, (w - 160.0).max(40.0));
                self.window.set_outer_position(tao::dpi::PhysicalPosition::new(cx - x_in as i32, cy - grab_y));
                self.layout();
                self.sync_toolbar();
            }
        }
        let _ = self.window.drag_window();
    }

    /// Starts dragging a tab out of the current window's tab strip.
    fn tear_start(&mut self, id: u32, x: i32, y: i32, grab: (i32, i32)) {
        if self.tear.is_some() || self.tab_index(id).is_none() {
            return;
        }
        // The new window opens with its (first and only) tab right under the mouse: the strip starts 8 px in and
        // the middle of a tab is about 70 px from there; the strip is 36 px tall. (What the page measured is ignored:
        // it can be off when the tab has moved, which put the window away from the mouse.)
        let _ = grab;
        if self.tabs.len() == 1 && self.window.is_maximized() {
            // Maximized: restore it under the mouse and drag it, like dragging a maximized Chrome window.
            self.drag_window();
            return;
        }
        if self.tabs.len() == 1 {
            // The window's only tab: the whole window follows the mouse (keeping where it was grabbed), and snaps
            // into another window's tab strip if the tab is brought over one, like Chrome.
            let pos = self.window.outer_position().map(|p| (p.x, p.y)).unwrap_or((0, 0));
            let grab = (x - pos.0, y - pos.1);
            self.tear = Some(Tear { tab: id, grab, floating: Some(self.window.id()), docked: None, opening: false });
        } else {
            let s = self.window.scale_factor();
            let grab = ((78.0 * s) as i32, (18.0 * s) as i32);
            self.tear = Some(Tear { tab: id, grab, floating: None, docked: Some(self.window.id()), opening: false });
        }
        self.tear_log(&format!("start tab {id} at {x},{y} grab {grab:?}, {} windows", self.others.len() + 1));
        // Follow the mouse until its button comes up.
        let proxy = self.proxy.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(12));
            let (x, y) = cursor_position().unwrap_or((0, 0));
            let event = if left_button_down() { UserEvent::TearMove(x, y) } else { UserEvent::TearEnd(x, y) };
            let done = matches!(event, UserEvent::TearEnd(..));
            if proxy.send_event(event).is_err() || done {
                break;
            }
        });
        self.tear_move(x, y);
    }

    fn tear_move(&mut self, x: i32, y: i32) {
        let Some(t) = self.tear.as_ref() else { return };
        if t.opening {
            return;
        }
        let (id, grab) = (t.tab, t.grab);
        let state = format!("move {x},{y} floating={} docked={}", t.floating.is_some(), t.docked.is_some());
        if let Some(floating) = t.floating {
            // In its own window: move the window with the mouse.
            if let Some(w) = self.window_by_id(floating) {
                w.set_outer_position(tao::dpi::PhysicalPosition::new(x - grab.0, y - grab.1));
            }
            // Over a tab strip (including the one it came from): snap into it.
            let over = self.strip_window_at(x, y, Some(floating), 14.0);
            if over.is_some() {
                self.tear_log(&format!("{state} -> over a tab strip, snapping in"));
            }
            if let Some(target) = over {
                if self.make_current_window(floating) {
                    if let Some(tab) = self.detach_tab(id) {
                        let alone = self.tabs.is_empty();
                        self.make_current_window(target);
                        let index = self.strip_index_at(x);
                        self.attach_tab_at(tab, index);
                        if alone {
                            self.close_window(floating);
                            self.make_current_window(target);
                        }
                        if let Some(t) = self.tear.as_mut() {
                            t.floating = None;
                            t.docked = Some(target);
                        }
                        self.sync_toolbar();
                        self.tear_log("snapped in");
                    } else {
                        self.tear_log("snap failed: tab not in its window");
                    }
                } else {
                    self.tear_log("snap failed: its window is gone");
                }
            }
            return;
        }
        let Some(docked) = t.docked else { return };
        if !self.make_current_window(docked) {
            return;
        }
        if self.strip_window_at(x, y, None, 30.0) == Some(docked) {
            // Along the strip: slide it into place.
            let Some(from) = self.tab_index(id) else { return };
            let to = self.strip_index_at(x).min(self.tabs.len() - 1);
            if to != from {
                let tab = self.tabs.remove(from);
                self.tabs.insert(to, tab);
                self.active = to;
                self.sync_toolbar();
            }
            return;
        }
        // Pulled off the strip.
        self.tear_log(&format!("{state} -> pulled off"));
        if self.tabs.len() == 1 {
            // Its window's only tab: the whole window follows the mouse.
            if let Some(t) = self.tear.as_mut() {
                t.floating = Some(docked);
                t.docked = None;
            }
            return;
        }
        if self.float_in_spare(id, (x - grab.0, y - grab.1)) {
            self.tear_log("floating in the ready window");
            return;
        }
        if let Some(t) = self.tear.as_mut() {
            t.opening = true;
            t.docked = None;
        }
        self.tear_log("no ready window: making one");
        self.pending_window = Some(PendingWindow { tab: Some(id), at: Some((x - grab.0, y - grab.1)), drag: true, app: None, url: None });
    }

    fn tear_end(&mut self, x: i32, y: i32) {
        self.tear_move(x, y);
        self.tear_log(&format!("end {x},{y}"));
        let Some(t) = self.tear.take() else { return };
        let wid = t.floating.or(t.docked);
        if let Some(wid) = wid {
            if self.make_current_window(wid) {
                self.window.set_focus();
                self.focused = wid;
                self.sync_toolbar();
            }
        }
        self.save_session();
    }

    /// Closes a window and its tabs. Closing the last window quits Oxide.
    fn close_window(&mut self, wid: tao::window::WindowId) {
        // Keep a copy of everything open first, so a closed window's tabs can be found in Tab history.
        self.snapshot_session();
        if self.others.is_empty() {
            self.quit = true;
            return;
        }
        if !self.make_current_window(wid) {
            return;
        }
        self.glass_backdrops.remove(&wid);
        for tab in &self.tabs {
            if !tab.private && tab.url != HOME {
                self.closed_tabs.push(tab.url.clone());
            }
        }
        let excess = self.closed_tabs.len().saturating_sub(25);
        self.closed_tabs.drain(..excess);
        // Swap another window in; the closed one ends up in others[0] and is dropped (closing it).
        self.swap_with(0);
        drop(self.others.remove(0));
        self.focused = self.window.id();
        self.window.set_focus();
        self.save_session();
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn tab_index(&self, id: u32) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn new_tab(&mut self, url: &str) {
        self.open_tab(url, false);
    }

    fn open_tab(&mut self, url: &str, private: bool) {
        self.open_tab_in(url, private, None);
    }

    /// The container a site always opens in (Settings → Containers, or the site info menu).
    fn container_rule_for(&self, url: &str) -> Option<String> {
        let host = storage::host_of(url);
        if host.is_empty() {
            return None;
        }
        let store = self.shared.store.lock().unwrap();
        let rules = &store.settings.container_rules;
        // The site or any site it's part of (a rule for google.com covers mail.google.com).
        let mut h = host.as_str();
        loop {
            if let Some(id) = rules.get(h) {
                return store.settings.containers.iter().any(|c| &c.id == id).then(|| id.clone());
            }
            match h.split_once('.') {
                Some((_, rest)) if rest.contains('.') => h = rest,
                _ => return None,
            }
        }
    }

    /// Opens a tab, in a container if one is given (or if the site always opens in one).
    fn open_tab_in(&mut self, url: &str, private: bool, container: Option<String>) {
        let container = if private {
            None
        } else {
            container
                .filter(|c| self.shared.store.lock().unwrap().settings.containers.iter().any(|x| &x.id == c))
                .or_else(|| self.container_rule_for(url))
        };
        let id = self.next_id;
        self.next_id += 1;
        let blocked = Rc::new(Cell::new(0u32));
        let Some(webview) = self.build_tab_webview(id, url, private, container.as_deref(), blocked.clone()) else { return };
        self.tabs.push(Tab {
            id,
            webview,
            title: String::new(),
            url: url.to_string(),
            loading: true,
            blocked,
            cosmetic_exceptions: HashSet::new(),
            generichide: false,
            private,
            pw_token: None,
            pending_login: None,
            last_active: std::time::Instant::now(),
            sleeping: false,
            discarded: false,
            group: None,
            af_token: None,
            pinned: false,
            audio: false,
            muted: false,
            zoom: 1.0,
            thumb: None,
            container,
            ai_waiting: HashSet::new(),
            ai_live: None,
            ai_pushed: None,
            #[cfg(windows)]
            ai_bufs: std::collections::HashMap::new(),
        });
        self.activate(self.tabs.len() - 1);
    }

    /// Creates the web view for a tab (a new tab, or an unloaded tab being loaded again).
    fn build_tab_webview(&mut self, id: u32, url: &str, private: bool, container: Option<&str>, blocked: Rc<Cell<u32>>) -> Option<WebView> {
        let rect = self.content_rect();
        let pending_main_url = Rc::new(RefCell::new(String::new()));

        let youtube_off = self.shared.store.lock().unwrap().youtube_blocking_off();
        let glass = glass_cfg(&self.shared.store.lock().unwrap().settings);
        let ai_motion = self.shared.store.lock().unwrap().settings.ai_motion;
        let skip_protocol = cfg!(target_os = "linux") && self.context.is_custom_protocol_registered("oxide");
        let builder = {
            let p_ipc = self.proxy.clone();
            let p_title = self.proxy.clone();
            let p_load = self.proxy.clone();
            let p_new = self.proxy.clone();
            let p_dl = self.proxy.clone();
            let p_dl_done = self.proxy.clone();
            let shared = self.shared.clone();
            let pending = pending_main_url.clone();
            let builder = WebViewBuilder::new_with_web_context(&mut self.context)
                .with_url(url)
                .with_bounds(rect)
                .with_devtools(true)
                .with_hotkeys_zoom(true)
                .with_incognito(private)
                .with_initialization_script_for_main_only(CONTENT_JS, true)
                .with_initialization_script_for_main_only(youtube_flag_js(youtube_off), true)
                .with_initialization_script_for_main_only(YOUTUBE_JS, true)
                .with_initialization_script_for_main_only(SPONSORBLOCK_JS, true)
                .with_initialization_script_for_main_only(NETFLIX_JS, true)
                .with_initialization_script_for_main_only(CRUNCHYROLL_JS, true)
                .with_initialization_script_for_main_only(glass_cfg_js(&glass), true)
                .with_initialization_script_for_main_only(GLASS_JS, true)
                .with_initialization_script_for_main_only(ai_motion_js(ai_motion), false)
                .with_initialization_script_for_main_only(AI_BRIDGE_JS, false)
                .with_background_color(glass_page_background(&glass.0))
                .with_initialization_script_for_main_only(PASSWORDS_JS, true)
                .with_initialization_script_for_main_only(AUTOFILL_JS, true)

                .with_ipc_handler(move |request: Request<String>| {
                    let _ = p_ipc.send_event(UserEvent::Page {
                        tab: id,
                        source: request.uri().to_string(),
                        body: request.body().clone(),
                    });
                })
                .with_document_title_changed_handler(move |title| {
                    let _ = p_title.send_event(UserEvent::Title(id, title));
                })
                .with_navigation_handler(move |url| {
                    *pending.borrow_mut() = url;
                    true
                })
                .with_on_page_load_handler(move |event, url| {
                    let started = matches!(event, PageLoadEvent::Started);
                    let _ = p_load.send_event(UserEvent::Load { tab: id, started, url });
                })
                .with_new_window_req_handler(move |url, features| {
                    // A pop-up that asks for a size or place (window.open with width/height, "popup") is a
                    // sign-in or payment window, like "Sign in with Google", GitHub app authorisation, PayPal.
                    // Those must stay real pop-ups: the page that opened one waits for it to report back and
                    // close itself, which can't happen if it opens as an ordinary tab. Chrome does the same.
                    if features.size.is_some() || features.position.is_some() {
                        return NewWindowResponse::Allow;
                    }
                    // Other links that open a new window (target=_blank, plain window.open) open as a new tab.
                    let _ = p_new.send_event(UserEvent::OpenTab(url));
                    NewWindowResponse::Deny
                });
            // On Linux the oxide:// handler belongs to the shared context, so only the first view adds it.
            let builder = if skip_protocol {
                builder
            } else {
                builder.with_custom_protocol("oxide".into(), move |_id, request| serve_internal(&shared, request))
            };
            #[cfg(windows)]
            let builder = builder
                .with_browser_extensions_enabled(true)
                .with_additional_browser_args(self.shared.started_args.clone());
            // A container tab gets its own WebView2 profile: its own cookies, storage and sign-ins.
            #[cfg(windows)]
            let builder = match container {
                Some(c) => builder.with_profile_name(container_profile(c)),
                None => builder,
            };
            #[cfg(not(windows))]
            let _ = container;
            // On Windows downloads are tracked with live progress after the view is made (win::watch_downloads).
            #[cfg(not(windows))]
            let builder = {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                let ids: Rc<RefCell<std::collections::HashMap<String, u64>>> = Rc::default();
                let ids2 = ids.clone();
                builder
                    .with_download_started_handler(move |url, path| {
                        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        ids.borrow_mut().insert(url.clone(), id);
                        let path = path.to_string_lossy().into_owned();
                        let _ = p_dl.send_event(UserEvent::Download(DownloadEvent::Started { id, url, path, total: 0 }));
                        true
                    })
                    .with_download_completed_handler(move |url, path, ok| {
                        let id = ids2.borrow_mut().remove(&url).unwrap_or(0);
                        let path = path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                        let _ = p_dl_done.send_event(UserEvent::Download(DownloadEvent::Done { id, path, ok }));
                    })
            };
            #[cfg(windows)]
            let _ = (&p_dl, &p_dl_done);
            builder
        };

        let webview = match builder.build_as_child(&self.window) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("could not create tab: {e}");
                return None;
            }
        };
        if glass.4 {
            apply_page_theme(&webview, true);
        }

        // With autoplay blocking on, video sites still play their next video by themselves (YouTube Shorts).
        #[cfg(windows)]
        if self.shared.store.lock().unwrap().settings.block_autoplay {
            let key = match (private, container) {
                (true, _) => "private".to_string(),
                (false, Some(c)) => container_profile(c),
                (false, None) => String::new(),
            };
            win::allow_video_site_autoplay(&webview, &key);
        }

        // Extensions are installed per profile: give a container's profile the same extensions.
        #[cfg(windows)]
        if let Some(c) = container {
            let folders: Vec<PathBuf> = self
                .shared
                .extensions
                .lock()
                .unwrap()
                .iter()
                .filter(|e| e.enabled && e.status == "Loaded")
                .map(|e| self.shared.ext_dir.join(&e.folder))
                .chain(
                    // The built-in video enhancer, when it's on.
                    self.shared.store.lock().unwrap().settings.wideglide.then(|| builtin::wideglide_folder(&self.shared.data_dir)),
                )
                .collect();
            win::mirror_extensions(&webview, &container_profile(c), folders);
        }

        #[cfg(windows)]
        {
            let proxy = self.proxy.clone();
            let p_full = self.proxy.clone();
            win::on_fullscreen_change(&webview, move |on| {
                let _ = p_full.send_event(UserEvent::Fullscreen(id, on));
            });
            let p_audio = self.proxy.clone();
            let _ = win::watch_audio(&webview, move |playing, muted| {
                let _ = p_audio.send_event(UserEvent::Audio { tab: id, playing, muted });
            });
            let p_src = self.proxy.clone();
            win::watch_source(&webview, move |url| {
                let _ = p_src.send_event(UserEvent::UrlChanged { tab: id, url });
            });
            let p_zoom = self.proxy.clone();
            win::watch_zoom(&webview, move |factor| {
                let _ = p_zoom.send_event(UserEvent::Zoom { tab: id, factor });
            });
            // Iframes, for AI motion in embedded video players.
            let frames = win::Frames::default();
            let p_frame = self.proxy.clone();
            win::watch_frames(&webview, frames.clone(), move |frame, body| {
                let _ = p_frame.send_event(UserEvent::FrameMessage { tab: id, frame, body });
            });
            self.tab_frames.insert(id, frames);
            // Service workers that WebView2 leaves starting for ever (Gmail's "Not connected").
            let watch = Rc::new(RefCell::new(workers::Watch::default()));
            let p_worker = self.proxy.clone();
            if let Err(e) = win::watch_service_workers(&webview, watch.clone(), move |worker, start| {
                let p = p_worker.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(workers::PATIENCE);
                    let _ = p.send_event(UserEvent::WorkerCheck { tab: id, worker, start });
                });
            }) {
                eprintln!("service workers could not be watched: {e}");
            }
            self.tab_workers.insert(id, watch);
            let p_focus = self.proxy.clone();
            win::on_got_focus(&webview, move || {
                let _ = p_focus.send_event(UserEvent::TabFocused(id));
            });
            let p_dl = self.proxy.clone();
            if let Err(e) = win::watch_downloads(&webview, move |e| {
                let _ = p_dl.send_event(UserEvent::Download(e));
            }) {
                eprintln!("downloads could not be tracked: {e}");
            }
            if let Err(e) = win::install_adblock(
                &webview,
                self.engine.clone(),
                self.shared.store.clone(),
                pending_main_url,
                blocked.clone(),
                move || {
                    let _ = proxy.send_event(UserEvent::Blocked(id));
                },
            ) {
                eprintln!("ad blocker could not attach: {e}");
            }
        }
        #[cfg(not(windows))]
        let _ = (&pending_main_url, &self.engine, &blocked);
        Some(webview)
    }

    fn activate(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        // A tab in a folded-up group unfolds the group.
        if let Some(gid) = self.tabs[index].group {
            if let Some(g) = self.groups.iter_mut().find(|g| g.id == gid && g.collapsed) {
                g.collapsed = false;
            }
        }
        let saver_on = self.memory_saver_minutes().is_some();
        let previous = self.active;
        for (i, tab) in self.tabs.iter().enumerate() {
            if i != index {
                let _ = tab.webview.set_visible(false);
            }
        }
        if previous != index {
            if let Some(old) = self.tabs.get_mut(previous) {
                old.last_active = std::time::Instant::now();
                #[cfg(windows)]
                if saver_on {
                    win::set_low_memory(&old.webview, true);
                }
            }
        }
        if self.tabs[index].discarded {
            // Unloaded by the RAM limiter: build its page again.
            let (id, url, private, container, blocked) = {
                let t = &self.tabs[index];
                (t.id, t.url.clone(), t.private, t.container.clone(), t.blocked.clone())
            };
            if let Some(webview) = self.build_tab_webview(id, &url, private, container.as_deref(), blocked) {
                let t = &mut self.tabs[index];
                t.webview = webview; // the empty stand-in closes here
                t.discarded = false;
                t.sleeping = false;
                t.loading = true;
            }
        }
        {
            let tab = &mut self.tabs[index];
            tab.last_active = std::time::Instant::now();
            #[cfg(windows)]
            {
                if tab.sleeping {
                    win::wake_tab(&tab.webview);
                }
                win::set_low_memory(&tab.webview, false);
            }
            tab.sleeping = false;
        }
        let _ = saver_on;
        self.active = index;
        let _ = self.toolbar.set_bounds(self.toolbar_rect());
        self.show_tabs();
        let tab = &self.tabs[index];
        let _ = tab.webview.focus();
        self.sync_toolbar();
        self.save_session();
    }

    /// Asks WebView2 which process is which, and notes each tab's state, for the task manager.
    fn refresh_process_labels(&self) {
        let windows = std::iter::once((&self.tabs, self.active)).chain(self.others.iter().map(|w| (&w.tabs, w.active)));
        let info = windows
            .flat_map(|(tabs, active)| tabs.iter().enumerate().map(move |(i, t)| (i == active, t)))
            .map(|(is_active, t)| memory::TabInfo {
                id: t.id,
                title: t.title.clone(),
                url: t.url.clone(),
                active: is_active,
                sleeping: t.sleeping && !t.discarded,
                unloaded: t.discarded,
                loading: t.loading,
                #[cfg(windows)]
                audio: !t.discarded && win::is_playing_audio(&t.webview),
                #[cfg(not(windows))]
                audio: false,
                private: t.private,
            })
            .collect();
        *self.shared.tab_info.lock().unwrap() = info;
        #[cfg(windows)]
        {
            let tabs = self
                .tabs
                .iter()
                .chain(self.others.iter().flat_map(|w| w.tabs.iter()))
                .filter(|t| !t.discarded)
                .map(|t| (t.id, t.url.clone(), t.title.clone()))
                .collect();
            let extensions = self
                .shared
                .extensions
                .lock()
                .unwrap()
                .iter()
                .filter(|e| !e.id.is_empty())
                .map(|e| (e.id.clone(), e.name.clone()))
                .collect();
            win::refresh_process_labels(&self.toolbar, tabs, extensions, self.shared.procs.clone());
        }
    }

    /// Shows Oxide's real total memory (all its processes) in the toolbar, with the RAM limit if one is set.
    fn update_memory_chip(&self) {
        let total = memory::total();
        let limit_mb = self.shared.store.lock().unwrap().settings.ram_limit_mb as u64;
        let (text, warn) = if limit_mb > 0 {
            let limit = limit_mb * 1024 * 1024;
            (format!("{} / {}", memory::format_bytes(total), memory::format_bytes(limit)), total * 10 >= limit * 9)
        } else {
            (memory::format_bytes(total), false)
        };
        let _ = self
            .toolbar
            .evaluate_script(&format!("window.rbMemory && rbMemory({}, {warn})", Value::from(text)));
    }

    /// RAM limiter (like Opera GX): while Oxide is over its limit, put the least recently used background
    /// tab to sleep; with the hard limit on, unload tabs when sleeping them all isn't enough.
    /// One tab per check, so the memory figure can settle in between.
    fn enforce_ram_limit(&mut self) {
        let (limit_mb, hard) = {
            let st = self.shared.store.lock().unwrap();
            (st.settings.ram_limit_mb as u64, st.settings.ram_hard_limit)
        };
        if limit_mb == 0 || memory::total() <= limit_mb * 1024 * 1024 {
            return;
        }
        let mut candidates: Vec<usize> = (0..self.tabs.len())
            .filter(|&i| !self.on_screen(i) && !self.tabs[i].loading && !self.tabs[i].discarded)
            .collect();
        #[cfg(windows)]
        candidates.retain(|&i| !win::is_playing_audio(&self.tabs[i].webview));
        candidates.sort_by_key(|&i| self.tabs[i].last_active);

        if let Some(&i) = candidates.iter().find(|&&i| !self.tabs[i].sleeping) {
            #[cfg(windows)]
            {
                win::set_low_memory(&self.tabs[i].webview, true);
                win::sleep_tab(&self.tabs[i].webview);
            }
            self.tabs[i].sleeping = true;
            self.sync_toolbar();
            return;
        }
        if hard {
            if let Some(&i) = candidates.first() {
                let (id, private, blocked) = (self.tabs[i].id, self.tabs[i].private, self.tabs[i].blocked.clone());
                let container = self.tabs[i].container.clone();
                // Swap the page for an empty stand-in; the page's process closes. It reloads when clicked.
                self.tabs[i].discarded = true;
                if let Some(blank) = self.build_tab_webview(id, "about:blank", private, container.as_deref(), blocked) {
                    let _ = blank.set_visible(false);
                    self.tabs[i].webview = blank;
                } else {
                    self.tabs[i].discarded = false;
                }
                // Building a web view shows it; keep the tabs on screen in front.
                self.show_tabs();
                self.sync_toolbar();
            }
        }
    }

    /// How long a background tab waits before it sleeps, or None when memory saver is off.
    fn memory_saver_minutes(&self) -> Option<u64> {
        match self.shared.store.lock().unwrap().settings.memory_saver.as_str() {
            "off" => None,
            "maximum" => Some(2),
            _ => Some(10),
        }
    }

    /// Memory saver: puts background tabs that have been unused long enough to sleep.
    fn sleep_idle_tabs(&mut self) {
        let Some(minutes) = self.memory_saver_minutes() else { return };
        let limit = std::time::Duration::from_secs(minutes * 60);
        let mut changed = false;
        let visible: Vec<bool> = (0..self.tabs.len()).map(|i| self.on_screen(i)).collect();
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if visible[i] || tab.sleeping || tab.loading || tab.last_active.elapsed() < limit {
                continue;
            }
            #[cfg(windows)]
            {
                if win::is_playing_audio(&tab.webview) {
                    continue;
                }
                win::sleep_tab(&tab.webview);
            }
            tab.sleeping = true;
            changed = true;
        }
        if changed {
            self.sync_toolbar();
        }
    }

    /// Remembers the open tabs (not private ones) so they come back next time.
    fn save_session(&self) {
        if let Some(session) = self.build_session() {
            self.shared.store.lock().unwrap().save_session(&session);
        }
    }

    /// Saves a copy of the open tabs in Tab history (skipped if nothing changed since the last copy).
    fn snapshot_session(&self) {
        if let Some(session) = self.build_session() {
            self.shared.store.lock().unwrap().snapshot_session(&session);
        }
    }

    fn build_session(&self) -> Option<storage::Session> {
        // All normal windows' tabs (not site app windows); they come back together in one window. The focused
        // window's active tab stays active. With only site app windows open, the saved session is kept as it is.
        if self.app_mode.is_some() && self.others.iter().all(|w| w.app_mode.is_some()) {
            return None;
        }
        if self.restore_pending {
            return None; // started for a site app; the last session hasn't been reopened yet
        }
        let mut session = storage::Session::default();
        let focused_is_current = self.window.id() == self.focused;
        let mut add = |tabs: &[Tab], active: usize, is_focused: bool| {
            for (i, tab) in tabs.iter().enumerate() {
                if tab.private {
                    continue;
                }
                if i == active && is_focused {
                    session.active = session.tabs.len();
                }
                session.tabs.push(tab.url.clone());
                session.tab_groups.push(tab.group);
                session.pinned.push(tab.pinned);
                session.titles.push(tab.title.clone());
                session.containers.push(tab.container.clone());
            }
        };
        if self.app_mode.is_none() {
            add(&self.tabs, self.active, focused_is_current);
        }
        for w in self.others.iter().filter(|w| w.app_mode.is_none()) {
            add(&w.tabs, w.active, w.window.id() == self.focused);
        }
        session.groups = self.groups.iter().filter_map(|g| serde_json::to_value(g).ok()).collect();
        Some(session)
    }

    fn close_tab(&mut self, id: u32) {
        let Some(index) = self.tab_index(id) else { return };
        if self.split.map_or(false, |(a, b)| a == id || b == id) {
            self.split = None;
        }
        let closed = self.tabs.remove(index); // dropping the WebView destroys it
        #[cfg(windows)]
        self.tab_frames.remove(&id);
        #[cfg(windows)]
        self.tab_workers.remove(&id);
        if !closed.private && closed.url != HOME {
            self.closed_tabs.push(closed.url.clone());
            if self.closed_tabs.len() > 25 {
                self.closed_tabs.remove(0);
            }
        }
        drop(closed);
        if self.page_fullscreen {
            self.page_fullscreen = false;
            self.apply_fullscreen();
        }
        if self.tabs.is_empty() {
            if self.others.is_empty() {
                self.new_tab(HOME);
            } else {
                let wid = self.window.id();
                self.close_window(wid);
            }
            return;
        }
        let next = if index < self.active || self.active >= self.tabs.len() {
            self.active.saturating_sub(1)
        } else {
            self.active
        };
        self.activate(next.min(self.tabs.len() - 1));
    }

    fn apply_fullscreen(&self) {
        use tao::window::Fullscreen;
        let full = self.is_fullscreen();
        self.window.set_fullscreen(if full { Some(Fullscreen::Borderless(None)) } else { None });
        self.layout();
    }

    /// Address-bar suggestions: what was typed, then matching bookmarks and history.
    /// Sites for completing the address bar as you type ("yo" → youtube.com), best first: sites you visit
    /// (more visits and more recent rank higher), then bookmarks, then well-known sites. Hosts without "www.".
    fn top_sites(&self) -> Vec<String> {
        let store = self.shared.store.lock().unwrap();
        let host_of = |u: &str| -> Option<String> {
            let parsed = url::Url::parse(u).ok()?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return None;
            }
            let h = parsed.host_str()?.trim_start_matches("www.").to_lowercase();
            (!h.is_empty() && h.contains('.') && !h.starts_with("oxide.")).then_some(h)
        };
        let now = storage::now();
        let mut score: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
        for h in store.history.iter().rev().take(20000) {
            if let Some(host) = host_of(&h.url) {
                // Each visit counts; recent ones count more (halves every 30 days).
                let age_days = now.saturating_sub(h.time) as f64 / 86400.0;
                *score.entry(host).or_insert(0.0) += 1.0 + 4.0 * 0.5f64.powf(age_days / 30.0);
            }
        }
        let mut ranked: Vec<(String, f64)> = score.into_iter().collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let mut out: Vec<String> = ranked.into_iter().take(400).map(|(h, _)| h).collect();
        for b in &store.bookmarks {
            if let Some(h) = host_of(&b.url) {
                if !out.contains(&h) {
                    out.push(h);
                }
            }
        }
        for h in POPULAR_SITES {
            if !out.iter().any(|o| o == h) {
                out.push(h.to_string());
            }
        }
        out
    }

    /// The site the address bar completes `text` to, if any.
    fn inline_completion(&self, text: &str) -> Option<String> {
        let needle = text.trim().to_lowercase();
        let needle = needle.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.");
        if needle.is_empty() || needle.contains(char::is_whitespace) || needle.contains('/') {
            return None;
        }
        self.top_sites().into_iter().find(|h| h.starts_with(needle) && h.len() > needle.len())
    }

    fn suggestions(&self, text: &str) -> Vec<Value> {
        let text = text.trim();
        let completion = self.inline_completion(text);
        let store = self.shared.store.lock().unwrap();
        let mut out = vec![];
        // The site the address bar is completing to comes first, so the list and the address bar agree.
        if let Some(host) = &completion {
            out.push(json!({"kind": "history", "title": host, "url": format!("https://{host}")}));
        }
        let search_url = store.settings.search_url.clone();
        let target = pages::resolve_input(text, &search_url);
        let looks_like_url = !target.starts_with(&search_url.replace("%s", ""));
        if looks_like_url {
            out.push(json!({"kind": "history", "title": text, "url": target}));
        } else {
            out.push(json!({"kind": "search", "title": format!("{text} — Search"), "url": target}));
        }
        let needle = text.to_lowercase();
        let strip = |u: &str| {
            u.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.").to_lowercase()
        };
        let mut seen = std::collections::HashSet::new();
        let mut scored: Vec<(i64, Value)> = vec![];
        for b in &store.bookmarks {
            let (u, t) = (strip(&b.url), b.title.to_lowercase());
            if (u.contains(&needle) || t.contains(&needle)) && seen.insert(b.url.clone()) {
                let score = if u.starts_with(&needle) { 3_000_000 } else { 2_000_000 };
                scored.push((score, json!({"kind": "bookmark", "title": if b.title.is_empty() { b.url.clone() } else { b.title.clone() }, "url": b.url})));
            }
        }
        // History: matching pages, favouring addresses that start with what was typed, then recent ones.
        let mut visits: std::collections::HashMap<&str, (u64, u32, &str)> = std::collections::HashMap::new();
        for h in store.history.iter().rev().take(5000) {
            let e = visits.entry(h.url.as_str()).or_insert((h.time, 0, h.title.as_str()));
            e.1 += 1;
        }
        for (url, (time, count, title)) in visits {
            let (u, t) = (strip(url), title.to_lowercase());
            if (u.contains(&needle) || t.contains(&needle)) && seen.insert(url.to_string()) {
                let score = if u.starts_with(&needle) { 1_000_000 } else { 0 } + (count as i64).min(50) * 1000 + (time / 3600) as i64 % 1000;
                scored.push((score, json!({"kind": "history", "title": if title.is_empty() { url } else { title }, "url": url})));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0));
        let completed = completion.map(|h| format!("https://{h}"));
        out.extend(
            scored
                .into_iter()
                .filter(|(_, v)| {
                    // Don't list the completed site twice.
                    let u = v["url"].as_str().unwrap_or("").trim_end_matches('/').replace("://www.", "://");
                    Some(u) != completed
                })
                .take(6)
                .map(|(_, v)| v),
        );
        out
    }

    /// Runs find-in-page in the active tab and reports the number of matches to the toolbar.
    fn find_in_page(&self, query: &str, backwards: bool, fresh: bool) {
        let Some(tab) = self.active_tab() else { return };
        let js = format!(
            r#"(function(q, back, fresh) {{
  var sel = window.getSelection();
  if (!q) {{ sel.removeAllRanges(); return 0; }}
  if (fresh) {{ sel.removeAllRanges(); }}
  window.find(q, false, back, true, false, false, false);
  var re = new RegExp(q.replace(/[.*+?^${{}}()|[\]\\]/g, '\\$&'), 'gi'), n = 0;
  var w = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT);
  while (w.nextNode()) {{ var m = w.currentNode.nodeValue.match(re); if (m) n += m.length; }}
  return n;
}})({}, {}, {})"#,
            json!(query),
            backwards,
            fresh
        );
        let proxy = self.proxy.clone();
        let q = query.to_string();
        let _ = tab.webview.evaluate_script_with_callback(&js, move |result| {
            let n = result.trim().parse::<u64>().unwrap_or(0);
            let _ = proxy.send_event(UserEvent::FindCount(q.clone(), n));
        });
    }

    fn navigate_active(&mut self, url: &str) {
        // A site that always opens in a container: open it there (in place of an empty new tab).
        if let Some(tab) = self.tabs.get(self.active) {
            if !tab.private && self.app_mode.is_none() {
                if let Some(c) = self.container_rule_for(url).filter(|c| tab.container.as_ref() != Some(c)) {
                    let (old, blank) = (tab.id, tab.url == HOME || tab.url == "about:blank");
                    let index = self.active;
                    self.open_tab_in(url, false, Some(c));
                    let new_id = self.tabs.last().map(|t| t.id);
                    if let Some(new_id) = new_id {
                        self.move_tab_to(new_id, index + 1);
                    }
                    if blank {
                        self.close_tab(old);
                    }
                    if let Some(i) = new_id.and_then(|id| self.tab_index(id)) {
                        self.activate(i);
                    }
                    self.sync_toolbar();
                    self.save_session();
                    return;
                }
            }
        }
        match self.tabs.get(self.active) {
            Some(tab) => {
                let _ = tab.webview.load_url(url);
                let _ = tab.webview.focus();
            }
            None => self.new_tab(url),
        }
    }

    /// Opens an internal page: reuses the current tab if it's a new-tab page.
    fn open_page(&mut self, url: &str) {
        if self.active_tab().map(|t| t.url == HOME).unwrap_or(false) {
            self.navigate_active(url);
        } else {
            self.new_tab(url);
        }
    }

    fn reload_tab(&self, id: u32) {
        if let Some(tab) = self.tab_index(id).map(|i| &self.tabs[i]) {
            let _ = tab.webview.reload();
        }
    }

    fn eval_in_tab(&self, id: u32, js: &str) {
        if let Some(tab) = self.tab_index(id).map(|i| &self.tabs[i]) {
            let _ = tab.webview.evaluate_script(js);
        }
    }

    fn sync_toolbar(&self) {
        let Some(active) = self.active_tab() else { return };

        #[cfg(windows)]
        let (can_back, can_forward) = win::history_state(&active.webview);
        #[cfg(not(windows))]
        let (can_back, can_forward) = (true, true);

        let (bookmarked, shield) = {
            let store = self.shared.store.lock().unwrap();
            let shield = if !store.settings.adblock_enabled {
                "off"
            } else if is_web_page(&active.url) && !store.adblock_active_for(&active.url) {
                "site"
            } else {
                "on"
            };
            (store.is_bookmarked(&active.url), shield)
        };

        let containers = self.shared.store.lock().unwrap().settings.containers.clone();
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                json!({
                    "id": t.id,
                    "title": if t.title.is_empty() { pages::display_url(&t.url) } else { t.title.clone() },
                    "url": pages::display_url(&t.url),
                    "loading": t.loading,
                    "active": i == self.active,
                    "fav": favicon_for(&t.url),
                    "private": t.private,
                    "sleeping": t.sleeping || t.discarded,
                    "held": self.tear.as_ref().map_or(false, |d| d.tab == t.id && d.docked.is_some()),
                    "group": t.group,
                    "pinned": t.pinned,
                    "audio": t.audio,
                    "muted": t.muted,
                    "split": self.split.map_or(false, |(a, b)| a == t.id || b == t.id),
                    "container": t.container.as_ref().and_then(|c| containers.iter().find(|x| &x.id == c))
                        .map(|c| json!({"name": c.name, "color": c.color})),
                })
            })
            .collect();
        let store_state = match webstore::store_page_id(&active.url) {
            None => "none",
            Some(id) if themes::is_theme(&self.shared.themes_dir.join(&id)) => "installed",
            Some(id) => {
                let list = self.shared.extensions.lock().unwrap();
                match list.iter().find(|e| e.folder == id) {
                    Some(e) if e.status == "Loaded" => "installed",
                    Some(e) if e.status.ends_with('…') => "installing",
                    _ => "available",
                }
            }
        };
        let login = active.pending_login.as_ref().filter(|l| l.ready).map(|l| {
            json!({"host": passwords::display_host(&l.origin), "username": l.username, "update": l.update})
        });
        let bookmarks_bar: Option<Vec<Value>> = {
            let store = self.shared.store.lock().unwrap();
            store.settings.show_bookmarks_bar.then(|| {
                store
                    .bookmarks
                    .iter()
                    .take(60)
                    .map(|b| json!({"title": b.title, "url": b.url, "fav": favicon_for(&b.url)}))
                    .collect()
            })
        };
        let state = json!({
            "tabs": tabs,
            "bookmarksBar": bookmarks_bar,
            "find": self.find_open,
            "maximized": self.window.is_maximized(),
            "sidebar": self.shared.store.lock().unwrap().settings.show_sidebar,
            "login": login,
            "store": store_state,
            "update": self.update_bar_state(),
            "ai": self.ai_pill(),
            "url": pages::display_url(&active.url),
            "canBack": can_back,
            "canForward": can_forward,
            "bookmarked": bookmarked,
            "canBookmark": is_web_page(&active.url),
            "shield": shield,
            "blocked": active.blocked.get(),
            "groups": self.groups.iter().map(|g| json!({"id": g.id, "name": g.name, "color": g.color, "collapsed": g.collapsed})).collect::<Vec<_>>(),
            "profile": {
                "name": profiles::info(&self.shared.root_dir, &self.shared.profile).name,
                "color": profiles::info(&self.shared.root_dir, &self.shared.profile).color,
                "isDefault": self.shared.profile.is_empty(),
            },
            "translated": url::Url::parse(&active.url).ok().and_then(|u| u.host_str().map(|h| h.ends_with(".translate.goog"))).unwrap_or(false),
            "webPage": is_web_page(&active.url),
            "secure": if active.url.starts_with(INTERNAL_PREFIX) { "internal" } else if active.url.starts_with("https://") { "secure" }
                      else if active.url.starts_with("http://") { "insecure" } else { "other" },
            "zoom": active.zoom,
            "youtube": is_youtube(&active.url).then(|| {
                let store = self.shared.store.lock().unwrap();
                json!({"premium": store.settings.youtube_premium, "blocking": !store.youtube_blocking_off(),
                       "sb": store.settings.sponsorblock})
            }),
            "netflix": is_netflix(&active.url).then(|| {
                let st = &self.shared.store.lock().unwrap().settings;
                json!({"ads": st.netflix_skip_ads, "intros": st.netflix_skip_intros, "still": st.netflix_still_watching})
            }),
            "splitOn": self.split_visible(),
            "app": self.app_mode.as_ref().map(|id| {
                let a = apps::find(&self.shared.data_dir, id);
                json!({"id": id, "name": a.as_ref().map(|a| a.name.clone()).unwrap_or_default(), "title": active.title})
            }),
        });
        let _ = self
            .toolbar
            .evaluate_script(&format!("window.rbUpdate && window.rbUpdate({state})"));

        let app_name = if self.shared.profile.is_empty() {
            APP_NAME.to_string()
        } else {
            format!("{APP_NAME} ({})", self.shared.profile)
        };
        let title = if self.app_mode.is_some() {
            if active.title.is_empty() { pages::display_url(&active.url) } else { active.title.clone() }
        } else if active.title.is_empty() {
            app_name
        } else {
            format!("{} - {app_name}", active.title)
        };
        self.window.set_title(&title);
    }

    /// Runs a command chosen in the command bar (Ctrl+K).
    fn run_command(&mut self, c: &str) {
        let tab = self.active_tab().map(|t| t.id);
        let page = |name: &str| format!("{INTERNAL_PREFIX}{name}");
        let pm = |a: &str| json!({"t": "pm", "a": a, "id": tab});
        match c {
            "newtab" | "newwindow" | "private" | "reopen" | "close" | "tabsearch" | "bookmark" | "find" | "fullscreen"
            | "devtools" | "bbar" | "history" | "downloads" | "taskmgr" | "clear" => self.shortcut(c),
            c if c.starts_with("ctr:") => {
                let id = c[4..].to_string();
                if self.app_mode.is_some() {
                    self.open_in_normal_window(HOME);
                } else {
                    self.open_tab_in(HOME, false, Some(id));
                }
            }
            "duplicate" => self.handle_toolbar(pm("tab_dup")),
            "pin" => {
                let pinned = self.active_tab().map_or(false, |t| t.pinned);
                self.handle_toolbar(pm(if pinned { "tab_unpin" } else { "tab_pin" }));
            }
            "mute" => self.handle_toolbar(pm("tab_mute")),
            "split" => {
                let a = if self.split.is_some() { "split_end" } else { "tab_split" };
                self.handle_toolbar(pm(a));
            }
            "reload" => self.handle_toolbar(json!({"t": "reload"})),
            "reader" => self.handle_toolbar(json!({"t": "reader"})),
            "translate" => self.handle_toolbar(json!({"t": "translate", "lang": "en"})),
            "shot_visible" => self.screenshot_active(false),
            "shot_full" => self.screenshot_active(true),
            "copylink" => {
                if let Some(url) = self.active_tab().map(|t| t.url.clone()) {
                    let _ = self.toolbar.evaluate_script(&format!(
                        "(() => {{ const t = document.createElement('textarea'); t.value = {}; document.body.appendChild(t); t.select(); document.execCommand('copy'); t.remove(); }})()",
                        json!(url)
                    ));
                }
            }
            "install_app" => self.handle_toolbar(pm("app_install")),
            "zoom_in" | "zoom_out" | "zoom_reset" => self.handle_toolbar(pm(c)),
            "sidebar" => self.handle_toolbar(json!({"t": "sb", "a": "toggle"})),
            "sessions" => self.open_page(&page("sessions")),
            "bookmarks" => self.open_page(&page("bookmarks")),
            "passwords" => self.open_page(&page("passwords")),
            "autofill" => self.open_page(&page("autofill")),
            "extensions" => self.open_page(&page("extensions")),
            "containers" => self.open_page(&page("settings#containers")),
            "permissions" => self.open_page(&page("permissions")),
            "apps" => self.open_page(&page("apps")),
            "import" => self.open_page(&page("import")),
            "settings" => self.open_page(&page("settings")),
            "updates" => {
                self.check_for_updates(true);
                self.handle_toolbar(json!({"t": "sb", "a": "open"}));
            }
            _ => {}
        }
    }

    fn shortcut(&mut self, key: &str) {
        match key {
            "tabsearch" => {
                let _ = self.toolbar.evaluate_script("window.rbOpenTabSearch && rbOpenTabSearch()");
            }
            "cmdbar" => {
                let _ = self.toolbar.focus();
                let _ = self.toolbar.evaluate_script("window.rbOpenCmd && rbOpenCmd()");
            }
            "newtab" if self.app_mode.is_some() => self.open_in_normal_window(HOME),
            "newtab" => self.new_tab(HOME),
            "newwindow" => self.pending_window = Some(PendingWindow { tab: None, at: None, drag: false, app: None, url: None }),
            "close" => {
                if let Some(id) = self.active_tab().map(|t| t.id) {
                    self.close_tab(id);
                }
            }
            "focus" => {
                let _ = self.toolbar.focus();
                let _ = self.toolbar.evaluate_script("window.rbFocusAddress && window.rbFocusAddress()");
            }
            "next" | "prev" if !self.tabs.is_empty() => {
                let n = self.tabs.len();
                let next = if key == "next" { (self.active + 1) % n } else { (self.active + n - 1) % n };
                self.activate(next);
            }
            "bookmark" => self.toggle_bookmark(),
            "reopen" => {
                if let Some(url) = self.closed_tabs.pop() {
                    self.new_tab(&url);
                }
            }
            "private" => self.open_tab(&pages::private_home(), true),
            "find" => {
                self.find_open = true;
                self.layout();
                self.sync_toolbar();
                let _ = self.toolbar.focus();
            }
            "history" => self.open_page(&format!("{INTERNAL_PREFIX}history")),
            "downloads" => self.open_page(&format!("{INTERNAL_PREFIX}downloads")),
            "taskmgr" => {
                self.refresh_process_labels();
                self.open_page(&format!("{INTERNAL_PREFIX}taskmgr"));
            }
            "clear" => self.open_page(&format!("{INTERNAL_PREFIX}settings")),
            "bbar" => {
                {
                    let mut store = self.shared.store.lock().unwrap();
                    store.settings.show_bookmarks_bar = !store.settings.show_bookmarks_bar;
                    store.save_settings();
                }
                self.layout();
                self.sync_toolbar();
            }
            "fullscreen" => {
                self.f11 = !self.f11;
                self.apply_fullscreen();
            }
            k if k.starts_with("tab") && !self.tabs.is_empty() => {
                // Ctrl+1..8 go to that tab, Ctrl+9 to the last one, like Chrome.
                if let Ok(n) = k[3..].parse::<usize>() {
                    let index = if n == 9 { self.tabs.len() - 1 } else { (n - 1).min(self.tabs.len() - 1) };
                    self.activate(index);
                }
            }
            "devtools" => {
                if let Some(tab) = self.active_tab() {
                    tab.webview.open_devtools();
                }
            }
            _ => {}
        }
    }

    fn toggle_bookmark(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        if !is_web_page(&tab.url) {
            return;
        }
        let (url, title) = (tab.url.clone(), tab.title.clone());
        self.shared.store.lock().unwrap().toggle_bookmark(&url, &title);
        self.sync_toolbar();
    }

    /// Opens the tabs of a saved session in the current window (with their groups and pins).
    fn restore_session_tabs(&mut self, session: &storage::Session) {
        let first = self.tabs.len();
        let groups: Vec<TabGroup> = session.groups.iter().filter_map(|g| serde_json::from_value::<TabGroup>(g.clone()).ok()).collect();
        for g in groups {
            if !self.groups.iter().any(|x| x.id == g.id) {
                self.groups.push(g);
            }
        }
        self.next_group = self.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
        for (i, url) in session.tabs.iter().enumerate() {
            self.open_tab_in(url, false, session.containers.get(i).cloned().flatten());
            let group = session.tab_groups.get(i).copied().flatten().filter(|g| self.groups.iter().any(|x| x.id == *g));
            let pinned = session.pinned.get(i).copied().unwrap_or(false);
            if let Some(tab) = self.tabs.last_mut() {
                tab.group = if pinned { None } else { group };
                tab.pinned = pinned;
            }
        }
        self.normalize_groups();
        if self.tabs.len() > first {
            let active = (first + session.active).min(self.tabs.len() - 1);
            self.activate(active);
        }
    }

    /// Turns the current window into an installed site app's window: its name, icon and own taskbar button.
    fn setup_app_window(&mut self, app_id: &str) {
        self.app_mode = Some(app_id.to_string());
        let app = apps::find(&self.shared.data_dir, app_id);
        if let Some(app) = &app {
            self.window.set_title(&app.name);
        }
        if let Ok(png) = fs::read(apps::icon_png_path(&self.shared.data_dir, app_id)) {
            if let Some((rgba, w, h)) = apps::png_to_rgba(&png) {
                if let Ok(icon) = tao::window::Icon::from_rgba(rgba, w, h) {
                    self.window.set_window_icon(Some(icon));
                }
            }
        }
        #[cfg(windows)]
        {
            use tao::platform::windows::WindowExtWindows;
            win::set_app_user_model_id(self.window.hwnd() as isize, &format!("OxideBrowser.App.{app_id}"));
        }
        if let Some(sidebar) = &self.sidebar {
            let _ = sidebar.set_visible(false);
        }
    }

    // ---- Windows for site apps ------------------------------------------------------------------

    /// Opens a page in a normal browser window (from a site app's window, or a link from another app).
    fn open_in_normal_window(&mut self, url: &str) {
        if self.app_mode.is_none() {
            self.new_tab(url);
            return;
        }
        if let Some(k) = self.others.iter().position(|w| w.app_mode.is_none()) {
            self.swap_with(k);
            self.new_tab(url);
            self.window.set_minimized(false);
            self.window.set_focus();
            self.focused = self.window.id();
        } else {
            self.pending_window = Some(PendingWindow { tab: None, at: None, drag: false, app: None, url: Some(url.to_string()) });
        }
    }

    /// Opens (or brings forward) an installed site app's window. With `tab`, that tab moves into it.
    fn open_app(&mut self, id: &str, tab: Option<u32>) {
        let Some(app) = apps::find(&self.shared.data_dir, id) else { return };
        if self.app_mode.as_deref() == Some(id) {
            self.window.set_minimized(false);
            self.window.set_focus();
            return;
        }
        if let Some(k) = self.others.iter().position(|w| w.app_mode.as_deref() == Some(id)) {
            self.swap_with(k);
            self.window.set_minimized(false);
            self.window.set_focus();
            self.focused = self.window.id();
            return;
        }
        self.pending_window = Some(PendingWindow {
            tab,
            at: None,
            drag: false,
            app: Some(app.id.clone()),
            url: if tab.is_none() { Some(app.url.clone()) } else { None },
        });
    }

    /// "Install this site as an app": fetches its icon in the background, then `finish_app_install`.
    fn start_app_install(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        if !is_web_page(&tab.url) {
            return;
        }
        let Some(id) = apps::id_for(&tab.url) else { return };
        let app = apps::SiteApp { id, name: apps::name_for(&tab.title, &tab.url), url: tab.url.clone() };
        let tab_id = tab.id;
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let png = apps::fetch_icon(&app.url);
            let _ = p.send_event(UserEvent::AppIcon { app, png, tab: Some(tab_id) });
        });
    }

    fn finish_app_install(&mut self, app: apps::SiteApp, png: Option<Vec<u8>>, tab: Option<u32>) {
        let dir = self.shared.data_dir.clone();
        let _ = fs::create_dir_all(dir.join("apps"));
        let png = png.unwrap_or_else(|| LOGO_PNG.to_vec());
        let _ = fs::write(apps::icon_png_path(&dir, &app.id), &png);
        let ico = apps::icon_ico_path(&dir, &app.id);
        let _ = fs::write(&ico, apps::ico_from_png(&png, 128));
        let mut list = apps::load(&dir);
        list.retain(|a| a.id != app.id);
        list.push(app.clone());
        apps::save(&dir, &list);
        // The Start menu shortcut (it can then be pinned to the taskbar).
        #[cfg(windows)]
        if let (Some(lnk), Ok(exe)) = (apps::shortcut_path(&app.name), std::env::current_exe()) {
            let mut args = format!("--app={}", app.id);
            for a in profiles::relaunch_args() {
                args.push(' ');
                args.push_str(&a);
            }
            if let Err(e) = win::create_shortcut(&lnk, &exe, &args, &ico, &format!("OxideBrowser.App.{}", app.id), &app.name) {
                eprintln!("couldn't make the app's shortcut: {e}");
            }
        }
        let _ = ico;
        self.reload_internal_pages("apps");
        // Like Chrome: the tab moves into the new app window.
        if let Some(t) = tab {
            if self.make_current_for_tab(t) {
                self.open_app(&app.id, Some(t));
                return;
            }
        }
        self.open_app(&app.id, None);
    }

    fn uninstall_app(&mut self, id: &str) {
        let dir = self.shared.data_dir.clone();
        let mut list = apps::load(&dir);
        if let Some(app) = list.iter().find(|a| a.id == id) {
            if let Some(lnk) = apps::shortcut_path(&app.name) {
                let _ = fs::remove_file(lnk);
            }
        }
        list.retain(|a| a.id != id);
        apps::save(&dir, &list);
        let _ = fs::remove_file(apps::icon_png_path(&dir, id));
        let _ = fs::remove_file(apps::icon_ico_path(&dir, id));
        self.reload_internal_pages("apps");
    }

    // ---- Tab previews, permissions ------------------------------------------------------------------

    /// A tab's zoom changed (by Ctrl+wheel, keys or the zoom menu): remember it for the site and
    /// update the badge and menu. WebView2 doesn't report zoom set from code, so that calls this too.
    fn record_zoom(&mut self, tab: u32, factor: f64) {
        if let Some(i) = self.tab_index(tab) {
            self.tabs[i].zoom = factor;
            // Remember it for the site (Chrome does too).
            let host = storage::host_of(&self.tabs[i].url);
            if !host.is_empty() && is_web_page(&self.tabs[i].url) {
                let mut st = self.shared.store.lock().unwrap();
                let changed = if (factor - 1.0).abs() < 0.001 {
                    st.settings.site_zoom.remove(&host).is_some()
                } else {
                    st.settings.site_zoom.insert(host, factor) != Some(factor)
                };
                if changed {
                    st.save_settings();
                }
            }
            if i == self.active {
                self.sync_toolbar();
                if self.popup_shown && self.popup_kind == "zoom" {
                    if let Some(view) = &self.popup {
                        let _ = view.evaluate_script(&format!("window.rbPopupData && rbPopupData({})", json!({"zoom": factor})));
                    }
                }
            }
        }
    }

    fn capture_active_thumb(&self) {
        self.capture_thumb(self.active);
    }

    /// Takes the picture of a tab used by tab hover previews (a copy of what's already on screen).
    fn capture_thumb(&self, i: usize) {
        let Some(tab) = self.tabs.get(i) else { return };
        if tab.sleeping || tab.discarded || self.page_fullscreen || !is_web_page(&tab.url) {
            return;
        }
        #[cfg(windows)]
        {
            let sf = self.window.scale_factor();
            let size = self.rect_for_tab(tab.id).size.to_logical::<f64>(sf);
            let (id, p) = (tab.id, self.proxy.clone());
            win::capture_thumbnail(&tab.webview, size.width, size.height, move |shot| {
                if let Some(data) = shot {
                    let _ = p.send_event(UserEvent::Thumb { tab: id, data });
                }
            });
        }
    }

    /// Asks WebView2 for the site permissions, for the site info menu or the permissions page (tab `id`).
    fn request_permissions(&self, id: u32) {
        let Some(i) = self.tab_index(id) else { return };
        #[cfg(windows)]
        {
            let p = self.proxy.clone();
            win::get_permissions(&self.tabs[i].webview, move |list| {
                let _ = p.send_event(UserEvent::Permissions { tab: id, list });
            });
        }
        #[cfg(not(windows))]
        let _ = i;
    }

    fn show_permissions(&self, tab: u32, list: Vec<(i32, String, i32)>) {
        let Some(i) = self.tab_index(tab) else { return };
        let all: Vec<Value> = list.iter().map(|(k, o, st)| json!({"kind": k, "origin": o, "state": st})).collect();
        let url = self.tabs[i].url.clone();
        if url.starts_with(&format!("{INTERNAL_PREFIX}permissions")) {
            self.eval_in_tab(tab, &format!("window.__perms && __perms({})", Value::Array(all)));
            return;
        }
        if self.popup_shown && self.popup_kind == "siteinfo" {
            let origin = passwords::origin_of(&url).unwrap_or_default();
            let mine: Vec<Value> = all.into_iter().filter(|p| p["origin"].as_str().map_or(false, |o| o.trim_end_matches('/') == origin)).collect();
            if let Some(view) = &self.popup {
                let _ = view.evaluate_script(&format!("window.rbPopupPerms && rbPopupPerms({})", Value::Array(mine)));
            }
        }
    }

    // ---- Pop-up menus ---------------------------------------------------------------------------

    fn popup_bounds(&self) -> Rect {
        let (x, y, w, h) = self.popup_rect;
        Rect { position: LogicalPosition::new(x, y).into(), size: LogicalSize::new(w, h).into() }
    }

    /// Shows a pop-up menu (`kind`) in the current window below (x, y), `w` wide. It sizes itself to fit.
    fn show_popup(&mut self, kind: &str, x: f64, y: f64, w: f64, data: Value) {
        if self.popup.is_none() {
            let wid = self.window.id();
            let p = self.proxy.clone();
            let shared = self.shared.clone();
            let skip_protocol = cfg!(target_os = "linux") && self.context.is_custom_protocol_registered("oxide");
            let builder = WebViewBuilder::new_with_web_context(&mut self.context)
                .with_url(format!("{INTERNAL_PREFIX}popup"))
                .with_bounds(Rect { position: LogicalPosition::new(x, y).into(), size: LogicalSize::new(w, 40.0).into() })
                .with_background_color((32, 34, 40, 255))
                .with_ipc_handler(move |request: Request<String>| {
                    let _ = p.send_event(UserEvent::Toolbar(wid, request.body().clone()));
                });
            let builder = if skip_protocol {
                builder
            } else {
                builder.with_custom_protocol("oxide".into(), move |_id, request| serve_internal(&shared, request))
            };
            // Every web view in Oxide must be made with the same engine options, or WebView2 refuses to make it.
            #[cfg(windows)]
            let builder = builder
                .with_browser_extensions_enabled(true)
                .with_additional_browser_args(self.shared.started_args.clone());
            match builder.build_as_child(&self.window) {
                Ok(view) => self.popup = Some(view),
                Err(e) => {
                    eprintln!("could not show the menu: {e}");
                    return;
                }
            }
        }
        let (ww, wh) = self.logical_size();
        let w = w.min(ww - 16.0).max(160.0);
        let x = x.clamp(8.0, (ww - w - 8.0).max(8.0));
        let h = self.popup_rect.3.clamp(40.0, (wh - y - 8.0).max(40.0));
        self.popup_rect = (x, y, w, h);
        let payload = json!({"kind": kind, "data": data});
        *self.shared.popup_payload.lock().unwrap() = payload.to_string();
        self.popup_kind = kind.to_string();
        if let Some(view) = &self.popup {
            let _ = view.set_bounds(self.popup_bounds());
            let _ = view.set_visible(true);
            #[cfg(windows)]
            win::bring_to_front(view);
            // A tab's hover preview only shows; it doesn't take the keyboard.
            if kind != "preview" {
                let _ = view.focus();
            }
            let _ = view.evaluate_script(&format!("window.rbPopup && window.rbPopup({payload})"));
        }
        self.popup_shown = true;
    }

    fn resize_popup(&mut self, h: f64) {
        let (_, wh) = self.logical_size();
        let (x, y, w, _) = self.popup_rect;
        self.popup_rect = (x, y, w, h.min(wh - y - 8.0).max(40.0));
        if let Some(view) = &self.popup {
            let _ = view.set_bounds(self.popup_bounds());
        }
    }

    fn focus_active_tab(&self) {
        if let Some(tab) = self.tabs.get(self.active) {
            let _ = tab.webview.focus();
        }
    }

    fn hide_popup(&mut self) {
        if let Some(view) = &self.popup {
            let _ = view.set_visible(false);
        }
        self.popup_shown = false;
    }

    /// What a pop-up menu shows.
    fn popup_data(&self, kind: &str, msg: &Value) -> Value {
        let id = msg.get("id").and_then(Value::as_u64).map(|v| v as u32);
        let gid = msg.get("group").and_then(Value::as_u64).map(|v| v as u32);
        let groups: Vec<Value> = self
            .groups
            .iter()
            .filter(|g| self.tabs.iter().any(|t| t.group == Some(g.id)))
            .map(|g| json!({"id": g.id, "name": g.name, "color": g.color}))
            .collect();
        let containers = self.shared.store.lock().unwrap().settings.containers.clone();
        let container_list: Vec<Value> = containers.iter().map(|c| json!({"id": c.id, "name": c.name, "color": c.color})).collect();
        match kind {
            "tabmenu" => {
                let tab = id.and_then(|id| self.tabs.iter().find(|t| t.id == id));
                let in_split = self.split.map_or(false, |(a, b)| Some(a) == id || Some(b) == id);
                json!({"id": id, "group": tab.and_then(|t| t.group), "groups": groups, "count": self.tabs.len(),
                       "pinned": tab.map_or(false, |t| t.pinned), "muted": tab.map_or(false, |t| t.muted),
                       "audio": tab.map_or(false, |t| t.audio), "inSplit": in_split,
                       "private": tab.map_or(false, |t| t.private), "container": tab.and_then(|t| t.container.clone()),
                       "containers": if self.app_mode.is_some() { json!([]) } else { json!(container_list) }})
            }
            "newmenu" => json!({"containers": container_list}),
            "ai" => self.ai_details(),
            "siteinfo" => {
                let tab = self.active_tab();
                let url = tab.map(|t| t.url.clone()).unwrap_or_default();
                let current = tab.and_then(|t| t.container.as_ref()).and_then(|c| containers.iter().find(|x| &x.id == c));
                let app_id = apps::id_for(&url);
                json!({
                    "url": url,
                    "host": storage::host_of(&url),
                    "origin": passwords::origin_of(&url),
                    "secure": url.starts_with("https://"),
                    "internal": url.starts_with(INTERNAL_PREFIX),
                    "file": url.starts_with("file:"),
                    "zoom": tab.map_or(1.0, |t| t.zoom),
                    "appInstalled": app_id.map_or(false, |id| apps::find(&self.shared.data_dir, &id).is_some()),
                    "inApp": self.app_mode.is_some(),
                    "private": tab.map_or(false, |t| t.private),
                    "containers": container_list,
                    "rule": self.shared.store.lock().unwrap().settings.container_rules.get(&storage::host_of(&url)).cloned(),
                    "containerName": current.map(|c| c.name.clone()),
                    "containerColor": current.map(|c| c.color.clone()),
                })
            }
            "zoom" => json!({"zoom": self.active_tab().map_or(1.0, |t| t.zoom)}),
            "youtube" => {
                let store = self.shared.store.lock().unwrap();
                json!({"premium": store.settings.youtube_premium,
                       "siteAllowed": !store.adblock_active_for("https://www.youtube.com/"),
                       "sb": store.settings.sponsorblock, "sbCats": store.settings.sb_categories,
                       "sbAll": sponsorblock::CATEGORIES.iter().map(|c| json!({"id": c.0, "name": c.1, "color": c.2})).collect::<Vec<_>>()})
            }
            "netflix" => {
                let st = &self.shared.store.lock().unwrap().settings;
                let card = network::nvidia_cards().first();
                json!({"ads": st.netflix_skip_ads, "intros": st.netflix_skip_intros, "still": st.netflix_still_watching,
                       "gpuFix": network::drm_gpu_fix(st), "gpu": card.map(|c| c.0.clone()), "driver": card.map(|c| c.1.clone()),
                       "gpuFixRunning": self.shared.started_args.contains("EdgePlayReadyDrmWin10")})
            }
            "share" => {
                let tab = self.active_tab();
                json!({"url": tab.map(|t| t.url.clone()).unwrap_or_default(),
                       "title": tab.map(|t| t.title.clone()).unwrap_or_default(),
                       "canInstall": tab.map_or(false, |t| is_web_page(&t.url)) && self.app_mode.is_none()})
            }
            "preview" => {
                let tab = id.and_then(|id| self.tabs.iter().find(|t| t.id == id));
                match tab {
                    Some(t) => json!({"title": if t.title.is_empty() { pages::display_url(&t.url) } else { t.title.clone() },
                                      "url": pages::display_url(&t.url), "thumb": t.thumb, "sleeping": t.sleeping || t.discarded,
                                      "audio": t.audio, "muted": t.muted, "fav": favicon_for(&t.url)}),
                    None => json!({}),
                }
            }
            "groupmenu" => {
                let g = self.groups.iter().find(|g| Some(g.id) == gid);
                json!({"group": g.map(|g| json!({"id": g.id, "name": g.name, "color": g.color, "collapsed": g.collapsed})),
                       "colors": GROUP_COLORS, "fresh": msg.get("fresh").and_then(Value::as_bool).unwrap_or(false)})
            }
            "tabsearch" | "cmd" => {
                let mut list = Vec::new();
                let mut add = |tabs: &[Tab], active: usize, window: usize, here: bool| {
                    for (i, t) in tabs.iter().enumerate() {
                        list.push(json!({
                            "id": t.id,
                            "title": if t.title.is_empty() { pages::display_url(&t.url) } else { t.title.clone() },
                            "url": pages::display_url(&t.url),
                            "fav": favicon_for(&t.url),
                            "active": here && i == active,
                            "window": window,
                            "here": here,
                            "sleeping": t.sleeping || t.discarded,
                            "private": t.private,
                        }));
                    }
                };
                add(&self.tabs, self.active, 1, true);
                for (k, w) in self.others.iter().enumerate() {
                    add(&w.tabs, w.active, k + 2, false);
                }
                if kind == "tabsearch" {
                    return json!({"tabs": list, "windows": self.others.len() + 1});
                }
                // The command bar also searches bookmarks and recent history.
                let store = self.shared.store.lock().unwrap();
                let bookmarks: Vec<Value> = store.bookmarks.iter().take(2000)
                    .map(|b| json!({"title": b.title, "url": b.url, "fav": favicon_for(&b.url)})).collect();
                let mut seen = HashSet::new();
                let history: Vec<Value> = store.history.iter().rev()
                    .filter(|h| is_web_page(&h.url) && seen.insert(h.url.clone()))
                    .take(500)
                    .map(|h| json!({"title": h.title, "url": h.url, "fav": favicon_for(&h.url)})).collect();
                let containers = if self.app_mode.is_some() { json!([]) } else { json!(container_list) };
                json!({"tabs": list, "windows": self.others.len() + 1, "bookmarks": bookmarks, "history": history, "containers": containers})
            }
            "profiles" => json!({
                "list": profiles::list(&self.shared.root_dir, &self.shared.profile),
                "colors": profiles::COLORS,
            }),
            _ => json!({}),
        }
    }

    // ---- Tab groups -----------------------------------------------------------------------------

    /// Drops groups that no longer have tabs in any window.
    fn prune_groups(&mut self) {
        let mut used: HashSet<u32> = self.tabs.iter().filter_map(|t| t.group).collect();
        for w in &self.others {
            used.extend(w.tabs.iter().filter_map(|t| t.group));
        }
        self.groups.retain(|g| used.contains(&g.id));
    }

    /// Keeps each group's tabs side by side in the current window (where its first tab is).
    fn normalize_groups(&mut self) {
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let mut tabs: Vec<Tab> = std::mem::take(&mut self.tabs);
        let mut out: Vec<Tab> = Vec::with_capacity(tabs.len());
        let mut done: HashSet<u32> = HashSet::new();
        while !tabs.is_empty() {
            let t = tabs.remove(0);
            match t.group {
                Some(g) if !done.contains(&g) => {
                    done.insert(g);
                    out.push(t);
                    let mut i = 0;
                    while i < tabs.len() {
                        if tabs[i].group == Some(g) { out.push(tabs.remove(i)); } else { i += 1; }
                    }
                }
                _ => out.push(t),
            }
        }
        // Pinned tabs always come first.
        let (mut pinned, rest): (Vec<Tab>, Vec<Tab>) = out.into_iter().partition(|t| t.pinned);
        pinned.extend(rest);
        self.tabs = pinned;
        // The two tabs of a split screen sit side by side.
        if let Some((a, b)) = self.split {
            if let (Some(ia), Some(ib)) = (self.tab_index(a), self.tab_index(b)) {
                if ib != ia + 1 {
                    let tab = self.tabs.remove(ib);
                    let ia = self.tab_index(a).unwrap_or(0);
                    self.tabs.insert(ia + 1, tab);
                }
            }
        }
        if let Some(aid) = active_id {
            self.active = self.tab_index(aid).unwrap_or(0);
        }
        self.prune_groups();
    }

    /// Moves a tab to a place in the strip (index in this window's tabs).
    fn move_tab_to(&mut self, id: u32, to: usize) {
        let Some(from) = self.tab_index(id) else { return };
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let tab = self.tabs.remove(from);
        self.tabs.insert(to.min(self.tabs.len()), tab);
        if let Some(aid) = active_id {
            self.active = self.tab_index(aid).unwrap_or(0);
        }
    }

    fn next_group_color(&self) -> String {
        let used: Vec<&str> = self.groups.iter().map(|g| g.color.as_str()).collect();
        GROUP_COLORS.iter().skip(1).find(|c| !used.contains(c)).unwrap_or(&GROUP_COLORS[1 + self.groups.len() % 8]).to_string()
    }

    fn group_tab(&mut self, id: u32, gid: Option<u32>) -> Option<u32> {
        let gid = match gid {
            Some(g) if self.groups.iter().any(|x| x.id == g) => g,
            _ => {
                let g = self.next_group;
                self.next_group += 1;
                let color = self.next_group_color();
                self.groups.push(TabGroup { id: g, name: String::new(), color, collapsed: false });
                g
            }
        };
        let index = self.tab_index(id)?;
        self.tabs[index].group = Some(gid);
        self.tabs[index].pinned = false; // a pinned tab added to a group is unpinned, like Chrome
        // Join the end of the group.
        if let Some(last) = self.tabs.iter().rposition(|t| t.group == Some(gid) && t.id != id) {
            let to = if last >= index { last } else { last + 1 };
            self.move_tab_to(id, to);
        }
        self.normalize_groups();
        Some(gid)
    }

    fn ungroup_tab(&mut self, id: u32) {
        let Some(index) = self.tab_index(id) else { return };
        let Some(gid) = self.tabs[index].group.take() else { return };
        // Step out to just after the rest of the group.
        if let Some(last) = self.tabs.iter().rposition(|t| t.group == Some(gid)) {
            let to = if last >= index { last } else { last + 1 };
            self.move_tab_to(id, to);
        }
        self.prune_groups();
    }

    /// Folds a group up (or opens it). Folding the group of the tab on screen switches to a tab outside it.
    fn toggle_group(&mut self, gid: u32) {
        let Some(g) = self.groups.iter_mut().find(|g| g.id == gid) else { return };
        g.collapsed = !g.collapsed;
        let collapsed = g.collapsed;
        // A folded-up tab can't stay on screen in split screen.
        if collapsed {
            if let Some((a, b)) = self.split {
                let in_group = |id: u32| self.tab_index(id).map_or(false, |i| self.tabs[i].group == Some(gid));
                if in_group(a) || in_group(b) {
                    self.split = None;
                    self.layout();
                }
            }
        }
        if collapsed && self.tabs.get(self.active).map_or(false, |t| t.group == Some(gid)) {
            let outside = |t: &Tab| t.group != Some(gid);
            let after = (self.active..self.tabs.len()).find(|&i| outside(&self.tabs[i]));
            let before = (0..self.active).rev().find(|&i| outside(&self.tabs[i]));
            match after.or(before) {
                Some(i) => {
                    // Activate without unfolding the group again.
                    self.activate(i);
                }
                None => self.new_tab(HOME),
            }
        }
        self.sync_toolbar();
        self.save_session();
    }

    // ---- Page tools -----------------------------------------------------------------------------

    /// Shows the page through Google Translate, or back to the original if it's already translated.
    fn translate_active(&mut self, lang: &str) {
        let Some(tab) = self.active_tab() else { return };
        let url = tab.url.clone();
        let Ok(parsed) = url::Url::parse(&url) else { return };
        let host = parsed.host_str().unwrap_or("").to_string();
        if let Some(enc) = host.strip_suffix(".translate.goog") {
            // Back to the original: the translated address encodes the site's host with dashes.
            let original_host = enc.replace("--", "\u{1}").replace('-', ".").replace('\u{1}', "-");
            let mut back = parsed.clone();
            if back.set_host(Some(&original_host)).is_ok() {
                let kept: Vec<(String, String)> =
                    parsed.query_pairs().filter(|(k, _)| !k.starts_with("_x_tr_")).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
                back.set_query(None);
                if !kept.is_empty() {
                    back.query_pairs_mut().extend_pairs(kept);
                }
                let _ = back.set_scheme("https");
                self.navigate_active(back.as_str());
            }
            return;
        }
        if !is_web_page(&url) {
            return;
        }
        let lang: String = lang.chars().take_while(|c| c.is_ascii_alphabetic()).take(3).collect();
        let lang = if lang.is_empty() { "en".to_string() } else { lang.to_lowercase() };
        let target = format!(
            "https://translate.google.com/translate?sl=auto&tl={lang}&hl={lang}&u={}",
            url::form_urlencoded::byte_serialize(url.as_bytes()).collect::<String>()
        );
        self.navigate_active(&target);
    }

    fn screenshot_active(&mut self, full: bool) {
        let Some(tab) = self.active_tab() else { return };
        let title = if tab.title.is_empty() { pages::display_url(&tab.url) } else { tab.title.clone() };
        #[cfg(windows)]
        {
            let p = self.proxy.clone();
            win::capture_screenshot(&tab.webview, full, move |result| {
                let _ = p.send_event(UserEvent::Screenshot { title, result });
            });
        }
        #[cfg(not(windows))]
        {
            let _ = (title, full);
        }
    }

    /// Saves a screenshot to the Downloads folder and shows it in the download list (where it can be opened
    /// or dragged out).
    fn save_screenshot(&mut self, title: &str, png: Vec<u8>) {
        let dir = std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Downloads")).unwrap_or_else(|| self.shared.data_dir.clone());
        let _ = fs::create_dir_all(&dir);
        let clean: String = title
            .chars()
            .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') { c } else { ' ' })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let clean: String = clean.chars().take(60).collect();
        // Like Windows' own screenshots: the local date and time.
        #[cfg(windows)]
        let stamp = {
            let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
            format!("{}-{:02}-{:02} {:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
        };
        #[cfg(not(windows))]
        let stamp = storage::now().to_string();
        let path = dir.join(format!("Screenshot {} {stamp}.png", if clean.is_empty() { "page" } else { clean.trim() }));
        if fs::write(&path, &png).is_err() {
            return;
        }
        let path_str = path.to_string_lossy().into_owned();
        {
            let mut list = self.shared.downloads.lock().unwrap();
            let size = png.len() as u64;
            list.push(storage::Download {
                url: String::new(),
                path: path_str,
                state: "Done".into(),
                time: storage::now(),
                id: 0,
                total: size,
                received: size,
            });
            self.shared.store.lock().unwrap().save_downloads(&list);
        }
        self.reload_internal_pages("downloads");
        self.dl_indicator("done");
        self.show_dl_panel(true);
    }

    /// Sends the page its saved addresses and cards (cards without their numbers) for the autofill picker.
    fn send_autofill(&mut self, tab_id: u32, source: &str) {
        if !(source.starts_with("https://") || source.starts_with("http://")) || source.starts_with(INTERNAL_PREFIX) {
            return;
        }
        let (addresses, cards) = {
            let af = self.shared.autofill.lock().unwrap();
            if af.is_empty() {
                return;
            }
            // Cards only on secure pages.
            let cards = if source.starts_with("https://") { af.cards_public() } else { vec![] };
            (serde_json::to_value(af.addresses()).unwrap_or(Value::Null), cards)
        };
        let Some(index) = self.tab_index(tab_id) else { return };
        let token = random_token();
        self.tabs[index].af_token = Some(token.clone());
        self.eval_in_tab(tab_id, &format!("window.__oxideAf && window.__oxideAf({addresses}, {}, {})", json!(cards), json!(token)));
    }

    fn handle_toolbar(&mut self, msg: Value) {
        let s = |key: &str| msg.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        // Using the tab strip or toolbar counts as the user doing something (see `UserEvent::OpenTab`);
        // a few messages the toolbar sends by itself (when it loads or the address bar gets focus) don't.
        if !matches!(s("t").as_str(), "ready" | "top_sites" | "suggest_close" | "dl_panel_close") {
            self.user_acted = true;
        }
        let id = msg.get("id").and_then(Value::as_u64).map(|v| v as u32);
        match msg.get("t").and_then(Value::as_str).unwrap_or("") {
            "ready" => {
                self.sync_toolbar();
                self.apply_theme();
            }
            // ---- Pop-up menus. The toolbar asks for one at a place; the menu itself sends "pm" actions.
            "popup" => {
                let kind = s("kind");
                let x = msg.get("x").and_then(Value::as_f64).unwrap_or(0.0);
                let y = msg.get("y").and_then(Value::as_f64).unwrap_or(TOOLBAR_HEIGHT);
                let w = msg.get("w").and_then(Value::as_f64).unwrap_or(260.0);
                // A hover preview never replaces a menu that's open.
                if kind == "preview" && self.popup_shown && self.popup_kind != "preview" {
                    return;
                }
                let data = self.popup_data(&kind, &msg);
                self.show_popup(&kind, x, y, w, data);
                if kind == "siteinfo" {
                    if let Some(id) = self.active_tab().map(|t| t.id) {
                        self.request_permissions(id);
                    }
                }
            }
            "preview_hide" => {
                if self.popup_shown && self.popup_kind == "preview" {
                    self.hide_popup();
                }
            }
            "mute" => {
                if let Some(i) = id.and_then(|id| self.tab_index(id)) {
                    let muted = !self.tabs[i].muted;
                    #[cfg(windows)]
                    win::set_muted(&self.tabs[i].webview, muted);
                    self.tabs[i].muted = muted;
                    self.sync_toolbar();
                }
            }
            "split_end" => {
                self.split = None;
                self.layout();
                self.sync_toolbar();
            }
            "popup_ready" => {
                if self.popup_shown {
                    let payload = self.shared.popup_payload.lock().unwrap().clone();
                    if let Some(view) = &self.popup {
                        let _ = view.evaluate_script(&format!("window.rbPopup && window.rbPopup({payload})"));
                    }
                    // The first time, the permissions can come back before the menu page is ready for them.
                    if self.popup_kind == "siteinfo" {
                        if let Some(id) = self.active_tab().map(|t| t.id) {
                            self.request_permissions(id);
                        }
                    }
                }
            }
            "popup_size" => {
                let h = msg.get("h").and_then(Value::as_f64).unwrap_or(200.0);
                self.resize_popup(h);
            }
            "popup_close" => {
                self.hide_popup();
                if msg.get("refocus").and_then(Value::as_bool).unwrap_or(false) {
                    self.focus_active_tab();
                }
            }
            "group_toggle" => {
                if let Some(g) = msg.get("group").and_then(Value::as_u64) {
                    self.toggle_group(g as u32);
                }
            }
            "translate" => self.translate_active(&s("lang")),
            "reader" => {
                if let Some(tab) = self.active_tab() {
                    if is_web_page(&tab.url) {
                        let id = tab.id;
                        self.eval_in_tab(id, READER_JS);
                    }
                }
            }
            "pm" => {
                let gid = msg.get("group").and_then(Value::as_u64).map(|v| v as u32);
                let a = s("a");
                // Most choices close the menu; editing a group's name or color keeps it open.
                let closes = !matches!(a.as_str(), "group_set" | "profile_add" | "profile_remove" | "ts_close" | "zoom_in" | "zoom_out" | "zoom_reset" | "perm_set" | "container_rule" | "sb_set" | "ai_res" | "nf_set");
                if closes {
                    self.hide_popup();
                }
                match a.as_str() {
                    "tab_new_right" => {
                        if let Some(index) = id.and_then(|id| self.tab_index(id)) {
                            let group = self.tabs[index].group;
                            self.new_tab(HOME);
                            if let Some(new_id) = self.tabs.last().map(|t| t.id) {
                                self.move_tab_to(new_id, index + 1);
                                if let Some(i) = self.tab_index(new_id) {
                                    self.tabs[i].group = group;
                                }
                                self.normalize_groups();
                                if let Some(i) = self.tab_index(new_id) {
                                    self.activate(i);
                                }
                            }
                        }
                    }
                    "tab_dup" => {
                        if let Some(index) = id.and_then(|id| self.tab_index(id)) {
                            let (url, private, group) = (self.tabs[index].url.clone(), self.tabs[index].private, self.tabs[index].group);
                            let container = self.tabs[index].container.clone();
                            self.open_tab_in(&url, private, container);
                            if let Some(new_id) = self.tabs.last().map(|t| t.id) {
                                self.move_tab_to(new_id, index + 1);
                                if let Some(i) = self.tab_index(new_id) {
                                    self.tabs[i].group = group;
                                }
                                self.normalize_groups();
                                if let Some(i) = self.tab_index(new_id) {
                                    self.activate(i);
                                }
                            }
                        }
                    }
                    "tab_reload" => {
                        if let Some(id) = id {
                            self.reload_tab(id);
                        }
                    }
                    "tab_close" => {
                        if let Some(id) = id {
                            self.close_tab(id);
                        }
                    }
                    "tab_close_others" => {
                        if let Some(id) = id {
                            // Like Chrome, pinned tabs stay.
                            let others: Vec<u32> = self.tabs.iter().filter(|t| !t.pinned && t.id != id).map(|t| t.id).collect();
                            for t in others {
                                self.close_tab(t);
                            }
                        }
                    }
                    "tab_group_new" => {
                        if let Some(id) = id {
                            if let Some(g) = self.group_tab(id, None) {
                                self.sync_toolbar();
                                self.save_session();
                                // Name it right away, like Chrome.
                                let _ = self.toolbar.evaluate_script(&format!("window.rbEditGroup && rbEditGroup({g})"));
                            }
                        }
                    }
                    "tab_group_add" => {
                        if let Some(id) = id {
                            self.group_tab(id, gid);
                        }
                    }
                    "tab_group_remove" => {
                        if let Some(id) = id {
                            self.ungroup_tab(id);
                        }
                    }
                    "group_set" => {
                        if let Some(g) = self.groups.iter_mut().find(|g| Some(g.id) == gid) {
                            if let Some(name) = msg.get("name").and_then(Value::as_str) {
                                g.name = name.chars().take(40).collect();
                            }
                            if let Some(color) = msg.get("color").and_then(Value::as_str) {
                                if GROUP_COLORS.contains(&color) {
                                    g.color = color.to_string();
                                }
                            }
                        }
                    }
                    "group_newtab" => {
                        if let Some(g) = gid {
                            self.new_tab(HOME);
                            if let Some(new_id) = self.tabs.last().map(|t| t.id) {
                                self.group_tab(new_id, Some(g));
                                if let Some(i) = self.tab_index(new_id) {
                                    self.activate(i);
                                }
                            }
                        }
                    }
                    "group_ungroup" => {
                        for t in self.tabs.iter_mut().filter(|t| t.group.is_some() && t.group == gid) {
                            t.group = None;
                        }
                        self.prune_groups();
                    }
                    "group_close" => {
                        let ids: Vec<u32> = self.tabs.iter().filter(|t| t.group.is_some() && t.group == gid).map(|t| t.id).collect();
                        for t in ids {
                            self.close_tab(t);
                        }
                        self.prune_groups();
                    }
                    // Tab search: switch to a tab in any window, or close it.
                    "ts_switch" => {
                        if let Some(id) = id {
                            if self.make_current_for_tab(id) {
                                if let Some(i) = self.tab_index(id) {
                                    self.activate(i);
                                }
                                self.window.set_minimized(false);
                                self.window.set_focus();
                                self.focused = self.window.id();
                            }
                        }
                    }
                    "ts_close" => {
                        if let Some(id) = id {
                            let home = self.window.id();
                            if self.make_current_for_tab(id) {
                                self.close_tab(id);
                            }
                            if self.make_current_window(home) {
                                let data = self.popup_data("tabsearch", &json!({}));
                                if let Some(view) = &self.popup {
                                    let _ = view.evaluate_script(&format!("window.rbPopupData && rbPopupData({data})"));
                                }
                            }
                        }
                    }
                    "shot" => {
                        let full = s("mode") == "full";
                        self.screenshot_active(full);
                    }
                    "tab_pin" | "tab_unpin" => {
                        if let Some(i) = id.and_then(|id| self.tab_index(id)) {
                            self.tabs[i].pinned = a == "tab_pin";
                            if self.tabs[i].pinned {
                                self.tabs[i].group = None;
                                if self.split.map_or(false, |(x, y)| Some(x) == id || Some(y) == id) {
                                    self.split = None;
                                }
                            }
                            self.normalize_groups();
                            self.layout();
                        }
                    }
                    "tab_mute" => {
                        if let Some(i) = id.and_then(|id| self.tab_index(id)) {
                            let muted = !self.tabs[i].muted;
                            #[cfg(windows)]
                            win::set_muted(&self.tabs[i].webview, muted);
                            self.tabs[i].muted = muted;
                        }
                    }
                    // Split screen: the tab on screen and the chosen one side by side (or a new tab beside it).
                    "tab_split" => {
                        if let Some(target) = id {
                            let active = self.tabs.get(self.active).map(|t| t.id);
                            let (left, right) = match active {
                                Some(act) if act != target => (act, target),
                                _ => {
                                    self.new_tab(HOME);
                                    (target, self.tabs.last().map(|t| t.id).unwrap_or(target))
                                }
                            };
                            if left != right {
                                for t in self.tabs.iter_mut().filter(|t| t.id == left || t.id == right) {
                                    t.pinned = false;
                                }
                                self.split = Some((left, right));
                                self.split_ratio = 0.5;
                                self.normalize_groups();
                                if let Some(i) = self.tab_index(right) {
                                    self.activate(i);
                                }
                                self.layout();
                            }
                        }
                    }
                    "split_end" => {
                        self.split = None;
                        self.layout();
                    }
                    // Reopen a tab's page in a container (or out of one), in the tab's place.
                    "tab_container" => {
                        if let Some(index) = id.and_then(|id| self.tab_index(id)) {
                            let c = s("container");
                            let (old, url, group) = (self.tabs[index].id, self.tabs[index].url.clone(), self.tabs[index].group);
                            let was_active = index == self.active;
                            self.open_tab_in(&url, false, (!c.is_empty()).then_some(c));
                            if let Some(new_id) = self.tabs.last().map(|t| t.id) {
                                if let Some(i) = self.tab_index(new_id) {
                                    self.tabs[i].group = group;
                                }
                                self.move_tab_to(new_id, index + 1);
                                self.close_tab(old);
                                if let Some(i) = self.tab_index(new_id) {
                                    if was_active || self.tabs.len() == 1 {
                                        self.activate(i);
                                    }
                                }
                                self.normalize_groups();
                            }
                        }
                    }
                    "new_in_container" => self.run_command(&format!("ctr:{}", s("container"))),
                    "newtab" => self.shortcut("newtab"),
                    "private" => self.shortcut("private"),
                    "containers_manage" => self.open_page(&format!("{INTERNAL_PREFIX}settings#containers")),
                    // "Always open this site in" from the site info menu.
                    "container_rule" => {
                        let host = self.active_tab().map(|t| storage::host_of(&t.url)).unwrap_or_default();
                        if !host.is_empty() {
                            let c = s("container");
                            {
                                let mut st = self.shared.store.lock().unwrap();
                                if c.is_empty() {
                                    st.settings.container_rules.remove(&host);
                                } else {
                                    st.settings.container_rules.insert(host, c.clone());
                                }
                                st.save_settings();
                            }
                            // Move the page into that container now, like Firefox does.
                            let tab = self.active_tab().map(|t| (t.id, t.container.clone(), t.private));
                            if let Some((tid, current, false)) = tab {
                                if !c.is_empty() && current.as_deref() != Some(c.as_str()) {
                                    self.hide_popup();
                                    self.handle_toolbar(json!({"t": "pm", "a": "tab_container", "id": tid, "container": c}));
                                    return;
                                }
                            }
                            self.reload_internal_pages("settings");
                        }
                    }
                    "cmd" => self.run_command(&s("c")),
                    // The YouTube chip next to the address bar: "I pay for YouTube Premium".
                    "yt_premium" => self.set_youtube_premium(msg.get("on").and_then(Value::as_bool).unwrap_or(false)),
                    // The Netflix chip's menu: skip ads, skip intros, answer "Are you still watching?".
                    "nf_set" => self.set_netflix(&msg),
                    "nf_restart" => {
                        self.restart = true;
                        self.quit = true;
                    }
                    // Glass: the wallpaper layer has loaded and wants to know where it is.
                    "glass_ready" => self.position_glass_backdrop(),
                    // SponsorBlock on/off and which kinds of segment to skip (YouTube chip menu).
                    "ai_res" => self.ai_set_res(&s("res")),
                    "sb_set" => {
                        let on = msg.get("on").and_then(Value::as_bool).unwrap_or(true);
                        let cats: Vec<String> = msg.get("cats").and_then(Value::as_array).map(|a| {
                            a.iter().filter_map(Value::as_str)
                                .filter(|c| sponsorblock::CATEGORIES.iter().any(|x| x.0 == *c))
                                .map(String::from).collect()
                        }).unwrap_or_default();
                        self.set_sponsorblock(on, Some(cats));
                    }
                    "cmd_open" => {
                        let search = self.shared.store.lock().unwrap().settings.search_url.clone();
                        let url = pages::resolve_input(&s("url"), &search);
                        if self.active_tab().map_or(false, |t| t.url == HOME) {
                            self.navigate_active(&url);
                        } else {
                            let container = self.active_tab().and_then(|t| t.container.clone());
                            let private = self.active_tab().map_or(false, |t| t.private);
                            self.open_tab_in(&url, private, container);
                        }
                    }
                    "zoom_in" | "zoom_out" | "zoom_reset" => {
                        if let Some(tab) = self.active_tab() {
                            const STEPS: [f64; 13] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];
                            let z = tab.zoom;
                            let next = match a.as_str() {
                                "zoom_in" => STEPS.iter().copied().find(|&v| v > z + 0.001).unwrap_or(3.0),
                                "zoom_out" => STEPS.iter().rev().copied().find(|&v| v < z - 0.001).unwrap_or(0.25),
                                _ => 1.0,
                            };
                            let id = tab.id;
                            #[cfg(windows)]
                            win::set_zoom(&tab.webview, next);
                            self.record_zoom(id, next);
                        }
                    }
                    // Site info: change a permission for the site, or clear its cookies and data.
                    "perm_set" => {
                        if let Some(tab) = self.active_tab() {
                            let origin = passwords::origin_of(&tab.url).unwrap_or_default();
                            let kind = msg.get("kind").and_then(Value::as_i64).unwrap_or(-1) as i32;
                            let state = msg.get("state").and_then(Value::as_i64).unwrap_or(0) as i32;
                            if !origin.is_empty() && (0..=12).contains(&kind) && (0..=2).contains(&state) {
                                // The menu shows the new setting by itself.
                                #[cfg(windows)]
                                win::set_permission(&tab.webview, kind, &origin, state, || {});
                            }
                        }
                    }
                    "site_clear" => {
                        if let Some(tab) = self.active_tab() {
                            if let Some(origin) = passwords::origin_of(&tab.url) {
                                #[cfg(windows)]
                                win::clear_site_data(&tab.webview, &origin);
                                let id = tab.id;
                                let _ = origin;
                                self.reload_tab(id);
                            }
                        }
                    }
                    "site_settings" => self.open_in_normal_window(&format!("{INTERNAL_PREFIX}permissions")),
                    "app_install" => self.start_app_install(),
                    "app_open_browser" => {
                        // From a site app's window: open this page in a normal browser window.
                        if let Some(url) = self.active_tab().map(|t| t.url.clone()) {
                            self.open_in_normal_window(&url);
                        }
                    }
                    "share_email" => {
                        if let Some(tab) = self.active_tab() {
                            let enc = |v: &str| url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>().replace('+', "%20");
                            let mailto = format!("mailto:?subject={}&body={}", enc(&tab.title), enc(&tab.url));
                            let _ = std::process::Command::new("explorer").arg(mailto).spawn();
                        }
                    }
                    "profile_open" => {
                        let target = profiles::clean_name(&s("profile"));
                        if target != self.shared.profile {
                            profiles::launch(&target);
                        }
                    }
                    "profile_add" => {
                        match profiles::add(&self.shared.root_dir, &s("name"), &s("color")) {
                            Ok(name) => {
                                self.hide_popup();
                                profiles::launch(&name);
                            }
                            Err(e) => {
                                if let Some(view) = &self.popup {
                                    let _ = view.evaluate_script(&format!("window.rbPopupError && rbPopupError({})", json!(e)));
                                }
                            }
                        }
                    }
                    "profile_remove" => {
                        let target = profiles::clean_name(&s("profile"));
                        if !target.is_empty() && target != self.shared.profile {
                            profiles::remove(&self.shared.root_dir, &target);
                        }
                        let data = self.popup_data("profiles", &json!({}));
                        if let Some(view) = &self.popup {
                            let _ = view.evaluate_script(&format!("window.rbPopupData && rbPopupData({data})"));
                        }
                    }
                    "profile_rename_default" => profiles::set_default_name(&self.shared.root_dir, &s("name")),
                    _ => {}
                }
                // Typing goes back to the page, the one on screen after the choice (e.g. a tab picked in tab search).
                if closes {
                    self.focus_active_tab();
                }
                self.sync_toolbar();
                self.save_session();
            }
            "new" => self.new_tab(HOME),
            // A tab dragged to a new place in the tab strip.
            "move_tab" => {
                // Dropped before the tab `before` (or at the end). Dropped between two tabs of a group, it joins
                // the group; dragged away from the rest of its group, it leaves it.
                if let Some(id) = id {
                    let before = msg.get("before").and_then(Value::as_u64).map(|v| v as u32);
                    if let Some(from) = self.tab_index(id) {
                        let active_id = self.tabs.get(self.active).map(|t| t.id);
                        let tab = self.tabs.remove(from);
                        let to = before.and_then(|b| self.tab_index(b)).unwrap_or(self.tabs.len());
                        self.tabs.insert(to, tab);
                        let left = to.checked_sub(1).and_then(|i| self.tabs.get(i)).and_then(|t| t.group);
                        let right = self.tabs.get(to + 1).and_then(|t| t.group);
                        let mine = self.tabs[to].group;
                        if self.tabs[to].pinned {
                            // pinned tabs are never in a group
                        } else if left.is_some() && left == right {
                            self.tabs[to].group = left;
                        } else if mine.is_some() && left != mine && right != mine {
                            self.tabs[to].group = None;
                        }
                        if let Some(aid) = active_id {
                            self.active = self.tab_index(aid).unwrap_or(0);
                        }
                        self.normalize_groups();
                        self.sync_toolbar();
                        self.save_session();
                    }
                }
            }
            // A tab drag started in the strip: get a window ready in case it's pulled off.
            "drag_begin" => self.want_spare = true,
            // A tab pulled off the tab strip (mouse still down): it becomes a window that follows the mouse.
            "tear_start" => {
                if let Some(id) = id {
                    let x = msg.get("x").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                    let y = msg.get("y").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                    let gx = msg.get("gx").and_then(Value::as_f64).unwrap_or(110.0) as i32;
                    let gy = msg.get("gy").and_then(Value::as_f64).unwrap_or(18.0) as i32;
                    self.tear_start(id, x, y, (gx, gy));
                }
            }
            // A tab dragged out of the tab strip: into its own window, or onto another window's tabs.
            "tear_off" => {
                if let Some(id) = id {
                    let x = msg.get("x").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                    let y = msg.get("y").and_then(Value::as_f64).unwrap_or(0.0) as i32;
                    self.tear_off(id, x, y);
                }
            }
            "close" => {
                if let Some(id) = id {
                    self.close_tab(id);
                }
            }
            "switch" => {
                if let Some(index) = id.and_then(|id| self.tab_index(id)) {
                    self.activate(index);
                }
            }
            "navigate" => {
                let search = self.shared.store.lock().unwrap().settings.search_url.clone();
                let url = pages::resolve_input(&s("text"), &search);
                self.navigate_active(&url);
            }
            "open" => {
                let search = self.shared.store.lock().unwrap().settings.search_url.clone();
                let url = pages::resolve_input(&s("url"), &search);
                self.open_page(&url);
            }
            "open_tab" => {
                let url = s("url");
                if url.starts_with("http://") || url.starts_with("https://") {
                    self.new_tab(&url);
                }
            }
            // The address bar was clicked: give it the sites to complete to as you type.
            "top_sites" => {
                let sites = self.top_sites();
                let _ = self.toolbar.evaluate_script(&format!("window.rbSites && rbSites({})", json!(sites)));
            }
            "suggest" => {
                let text = s("text");
                let list = self.suggestions(&text);
                self.suggest_rows = list.len();
                #[cfg(windows)]
                win::bring_to_front(&self.toolbar);
                self.layout();
                let _ = self
                    .toolbar
                    .evaluate_script(&format!("window.rbSuggest({}, {})", json!(text), Value::Array(list)));
            }
            // The side bar: its drawer opened or closed, or a setting changed in it.
            "sb" => match s("a").as_str() {
                "open" => {
                    self.drawer_open = true;
                    self.layout();
                    #[cfg(windows)]
                    if let Some(sidebar) = &self.sidebar {
                        win::bring_to_front(sidebar);
                    }
                }
                "closed" => {
                    self.drawer_open = false;
                    self.layout();
                    if msg.get("refocus").and_then(Value::as_bool).unwrap_or(false) {
                        self.focus_active_tab();
                    }
                }
                "settings" => self.open_page(&format!("{INTERNAL_PREFIX}settings")),
                // The little arrow at the left of the toolbar: show or hide the side bar (in every window).
                "toggle" => {
                    {
                        let mut st = self.shared.store.lock().unwrap();
                        st.settings.show_sidebar = !st.settings.show_sidebar;
                        st.save_settings();
                    }
                    self.for_all_windows(|app| {
                        app.drawer_open = false;
                        app.layout();
                        app.sync_toolbar();
                    });
                }
                _ => {}
            },
            "rb" => {
                if let Some(id) = self.active_tab().map(|t| t.id) {
                    self.handle_internal_action(id, &msg);
                }
            }
            // The download button: show or hide the download panel (or the Downloads page if there are none).
            "dl_toggle" => {
                let just_closed = self.dl_panel_closed.map_or(false, |t| t.elapsed() < std::time::Duration::from_millis(350));
                if self.dl_panel_shown {
                    self.hide_dl_panel();
                } else if just_closed {
                    // The click that closed it (the panel lost focus) — leave it closed.
                } else if self.shared.downloads.lock().unwrap().is_empty() {
                    self.open_page(&format!("{INTERNAL_PREFIX}downloads"));
                } else {
                    self.show_dl_panel(false);
                }
            }
            // From the download panel.
            "dl_panel_close" => {
                self.hide_dl_panel();
                if msg.get("refocus").and_then(Value::as_bool).unwrap_or(false) {
                    self.focus_active_tab();
                }
            }
            // A finished download dragged out of the panel: Windows' own file drag, so it can be dropped into
            // a folder, on the desktop or into another app (Discord, an email...).
            "dl_drag" => {
                let path = s("path");
                let known = self.shared.downloads.lock().unwrap().iter().any(|d| d.path == path && d.state == "Done");
                #[cfg(windows)]
                if known && std::path::Path::new(&path).exists() {
                    if let Some(panel) = &self.dl_panel {
                        win::drag_file_out(panel, &path);
                        let _ = panel.focus();
                    }
                }
                #[cfg(not(windows))]
                let _ = known;
            }
            "dl_open" | "dl_show" => {
                self.open_download(&s("path"), s("t") == "dl_show");
                self.hide_dl_panel();
            }
            "dl_all" => {
                self.hide_dl_panel();
                self.open_page(&format!("{INTERNAL_PREFIX}downloads"));
            }
            "suggest_close" => {
                self.suggest_rows = 0;
                self.layout();
            }
            "find" => {
                let fresh = msg.get("fresh").and_then(Value::as_bool).unwrap_or(false);
                let back = msg.get("back").and_then(Value::as_bool).unwrap_or(false);
                self.find_in_page(&s("q"), back, fresh);
            }
            "find_close" => {
                self.find_open = false;
                if let Some(tab) = self.active_tab() {
                    let _ = tab.webview.evaluate_script("window.getSelection().removeAllRanges()");
                    let _ = tab.webview.focus();
                }
                self.layout();
                self.sync_toolbar();
            }
            "back" => {
                #[cfg(windows)]
                if let Some(tab) = self.active_tab() {
                    win::go_back(&tab.webview);
                }
            }
            "forward" => {
                #[cfg(windows)]
                if let Some(tab) = self.active_tab() {
                    win::go_forward(&tab.webview);
                }
            }
            "stop" => {
                #[cfg(windows)]
                if let Some(tab) = self.active_tab() {
                    win::stop(&tab.webview);
                }
            }
            "reload" => {
                if let Some(id) = self.active_tab().map(|t| t.id) {
                    self.reload_tab(id);
                }
            }
            "home" => self.navigate_active(HOME),
            "bookmark" => self.toggle_bookmark(),
            // The SponsorBlock chip next to the address bar on YouTube: on or off in one click.
            "sb_toggle" => {
                let on = !self.shared.store.lock().unwrap().settings.sponsorblock;
                self.set_sponsorblock(on, None);
            }
            "shield" => {
                let Some((id, url)) = self.active_tab().map(|t| (t.id, t.url.clone())) else { return };
                if !is_web_page(&url) {
                    return;
                }
                let enabled = self.shared.store.lock().unwrap().settings.adblock_enabled;
                if enabled {
                    self.shared.store.lock().unwrap().toggle_site_allow(&url);
                    self.update_youtube_flag();
                    self.reload_tab(id);
                } else {
                    self.open_page(&format!("{INTERNAL_PREFIX}settings"));
                }
                self.sync_toolbar();
            }
            "key" => self.shortcut(&s("k")),
            "install_ext" => {
                if let Some(url) = self.active_tab().map(|t| t.url.clone()) {
                    self.install_extension(&url);
                }
            }
            "win" => match s("a").as_str() {
                "drag" => self.drag_window(),
                "resize_top" => {
                    let _ = self.window.drag_resize_window(tao::window::ResizeDirection::North);
                }
                "min" => self.window.set_minimized(true),
                "max" => {
                    self.window.set_maximized(!self.window.is_maximized());
                    self.sync_toolbar();
                }
                "close" => {
                    let wid = self.window.id();
                    self.close_window(wid);
                }
                _ => {}
            },
            "upd" => match s("a").as_str() {
                "install" => self.start_update(),
                "notes" => {
                    let page = match &*self.shared.update.lock().unwrap() {
                        updater::Status::Available(r) | updater::Status::Downloading(r, _) => Some(r.page.clone()),
                        _ => None,
                    };
                    if let Some(page) = page.filter(|p| p.starts_with("https://github.com/")) {
                        self.new_tab(&page);
                    }
                }
                "skip" => {
                    if let updater::Status::Available(r) = &*self.shared.update.lock().unwrap() {
                        let mut st = self.shared.store.lock().unwrap();
                        st.settings.skipped_version = r.version.clone();
                        st.save_settings();
                    }
                    self.update_bar_hidden = true;
                    self.refresh_update_ui();
                }
                _ => {
                    self.update_bar_hidden = true;
                    self.refresh_update_ui();
                }
            },
            "pw" => {
                let action = s("a");
                let Some(index) = self.tabs.get(self.active).map(|_| self.active) else { return };
                if let Some(login) = self.tabs[index].pending_login.take() {
                    let mut vault = self.shared.vault.lock().unwrap();
                    match action.as_str() {
                        "save" => {
                            vault.store(&login.origin, &login.username, &login.password);
                        }
                        "never" => vault.set_never(&login.origin, true),
                        _ => {}
                    }
                }
                self.layout();
                self.sync_toolbar();
            }
            _ => {}
        }
    }

    fn handle_page(&mut self, tab_id: u32, source: &str, msg: Value) {
        let s = |key: &str| msg.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        match msg.get("t").and_then(Value::as_str).unwrap_or("") {
            // The user clicked or typed in a page.
            "input" => self.user_acted = true,
            // WideGlide's AI motion asking for, or using, the native engine.
            "ai" => self.ai_page(tab_id, 0, &msg),
            // Any page may ask for browser shortcuts and ad-hiding CSS.
            "key" => self.shortcut(&s("k")),
            "cosmetic" => {
                let url = s("url");
                if !self.shared.store.lock().unwrap().adblock_active_for(&url) {
                    return;
                }
                let result = {
                    let guard = self.engine.read().unwrap();
                    guard.as_ref().map(|engine| filters::cosmetic_for_url(engine, &url))
                };
                if let Some((css, exceptions, generichide)) = result {
                    if let Some(index) = self.tab_index(tab_id) {
                        self.tabs[index].cosmetic_exceptions = exceptions;
                        self.tabs[index].generichide = generichide;
                    }
                    if !css.is_empty() {
                        self.eval_in_tab(tab_id, &format!("window.__rbAddCss && window.__rbAddCss({})", json!(css)));
                    }
                }
            }
            "generic" => {
                let Some(index) = self.tab_index(tab_id) else { return };
                let tab = &self.tabs[index];
                if tab.generichide || !self.shared.store.lock().unwrap().adblock_active_for(&tab.url) {
                    return;
                }
                let list = |key: &str| -> Vec<String> {
                    msg.get(key)
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).take(5000).collect())
                        .unwrap_or_default()
                };
                let css = {
                    let guard = self.engine.read().unwrap();
                    guard
                        .as_ref()
                        .map(|engine| filters::generic_css(engine, &list("classes"), &list("ids"), &tab.cosmetic_exceptions))
                };
                if let Some(css) = css.filter(|c| !c.is_empty()) {
                    self.eval_in_tab(tab_id, &format!("window.__rbAddCss && window.__rbAddCss({})", json!(css)));
                }
            }
            // Password manager. The site is taken from the page that sent the message, never from the message.
            "pw_capture" => {
                let Some(origin) = passwords::origin_of(source) else { return };
                let (username, password) = (s("username"), s("password"));
                if password.is_empty() || password.len() > 1000 {
                    return;
                }
                let update = {
                    let vault = self.shared.vault.lock().unwrap();
                    if vault.is_never(&origin) {
                        return;
                    }
                    match vault.check(&origin, &username, &password) {
                        passwords::SaveResult::Unchanged => return,
                        passwords::SaveResult::Updated => true,
                        passwords::SaveResult::Saved => false,
                    }
                };
                let Some(index) = self.tab_index(tab_id) else { return };
                let was_showing = self.tabs[index].pending_login.as_ref().map_or(false, |l| l.ready);
                self.tabs[index].pending_login =
                    Some(PendingLogin { origin, username, password, update, ready: was_showing, since: std::time::Instant::now() });
                if was_showing && index == self.active {
                    self.sync_toolbar();
                }
            }
            // The login form went away (the site signed in without loading a new page): offer to save now.
            // The password generator filled in a new password: save it right away, so it's never lost.
            "pw_generated" => {
                let Some(origin) = passwords::origin_of(source) else { return };
                let password = s("password");
                if password.len() < 8 || password.len() > 200 {
                    return;
                }
                self.shared.vault.lock().unwrap().store(&origin, &s("username"), &password);
                self.send_password_accounts(tab_id, source);
            }
            "pw_settled" => {
                if let Some(index) = self.tab_index(tab_id) {
                    self.show_save_password_bar(index);
                }
            }
            "pw_query" => self.send_password_accounts(tab_id, source),
            // Netflix: a Netflix page asks for the current settings.
            "nf_query" => {
                let js = netflix_settings_js(&self.shared.store.lock().unwrap().settings);
                self.eval_in_tab(tab_id, &js);
            }
            // SponsorBlock: a YouTube page asks for a video's segments (and gets the current settings).
            "sb_query" => {
                let id = s("id");
                let (on, cats) = {
                    let st = self.shared.store.lock().unwrap();
                    (st.settings.sponsorblock, st.settings.sb_categories.clone())
                };
                self.eval_in_tab(tab_id, &format!("window.__oxideSbSettings && __oxideSbSettings({on}, {})", json!(cats)));
                if on && sponsorblock::valid_video_id(&id) {
                    let proxy = self.proxy.clone();
                    std::thread::spawn(move || {
                        if let Ok(segments) = sponsorblock::segments(&id) {
                            let _ = proxy.send_event(UserEvent::Sponsor { tab: tab_id, video: id, segments });
                        }
                    });
                }
            }
            "sb_viewed" => {
                let uuid = s("uuid");
                std::thread::spawn(move || sponsorblock::report_viewed(&uuid));
            }
            "pw_pick" => {
                let Some(origin) = passwords::origin_of(source) else { return };
                let Some(index) = self.tab_index(tab_id) else { return };
                let token = s("token");
                if token.is_empty() || self.tabs[index].pw_token.as_deref() != Some(token.as_str()) {
                    return;
                }
                let username = s("username");
                let password = self.shared.vault.lock().unwrap().password(&origin, &username);
                if let Some(password) = password {
                    self.eval_in_tab(tab_id, &format!("window.__oxidePwFill({}, {})", json!(username), json!(password)));
                }
                // A fresh token for the next pick.
                self.send_password_accounts(tab_id, source);
            }
            // Autofill: the page found an address or card form and asks what's saved.
            "af_query" => self.send_autofill(tab_id, source),
            // The user picked a card in the picker: only then does the page get its number (secure pages only).
            "af_card" => {
                if !source.starts_with("https://") {
                    return;
                }
                let Some(index) = self.tab_index(tab_id) else { return };
                let token = s("token");
                if token.is_empty() || self.tabs[index].af_token.as_deref() != Some(token.as_str()) {
                    return;
                }
                let card = self.shared.autofill.lock().unwrap().card_for_fill(&s("id"));
                if let Some(card) = card {
                    self.eval_in_tab(tab_id, &format!("window.__oxideAfCard && window.__oxideAfCard({card})"));
                }
                self.send_autofill(tab_id, source);
            }
            // Everything else may only come from the browser's own pages.
            "rb" if source.starts_with(INTERNAL_PREFIX) => self.handle_internal_action(tab_id, &msg),
            _ => {}
        }
    }

    fn handle_internal_action(&mut self, tab_id: u32, msg: &Value) {
        let s = |key: &str| msg.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let store = self.shared.store.clone();
        match s("a").as_str() {
            "containers_save" => {
                let list: Vec<storage::Container> = msg
                    .get("list")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|c| {
                                let id: String = c.get("id")?.as_str()?.chars().filter(|ch| ch.is_ascii_alphanumeric()).take(24).collect();
                                let name: String = c.get("name")?.as_str()?.trim().chars().take(40).collect();
                                let color = c.get("color")?.as_str()?;
                                let color = if GROUP_COLORS.contains(&color) { color } else { "grey" };
                                (!id.is_empty() && !name.is_empty()).then(|| storage::Container { id, name, color: color.to_string() })
                            })
                            .take(30)
                            .collect()
                    })
                    .unwrap_or_default();
                {
                    let mut st = self.shared.store.lock().unwrap();
                    let ids: HashSet<String> = list.iter().map(|c| c.id.clone()).collect();
                    st.settings.container_rules.retain(|_, c| ids.contains(c));
                    st.settings.containers = list;
                    st.save_settings();
                }
                self.for_all_windows(|app| app.sync_toolbar());
            }
            "container_rule_remove" => {
                {
                    let mut st = self.shared.store.lock().unwrap();
                    st.settings.container_rules.remove(&s("host"));
                    st.save_settings();
                }
                self.reload_internal_pages("settings");
            }
            "session_open" => {
                let url = s("url");
                if is_web_page(&url) || url.starts_with(INTERNAL_PREFIX) {
                    let c = s("container");
                    self.open_tab_in(&url, false, (!c.is_empty()).then_some(c));
                }
            }
            "session_restore" => {
                let time = msg.get("time").and_then(Value::as_u64).unwrap_or(0);
                let mut snap = self.shared.store.lock().unwrap().load_snapshot(time);
                // Back as plain tabs at the end of this window (their old groups may clash with today's).
                snap.groups.clear();
                snap.tab_groups.clear();
                snap.pinned.clear();
                snap.active = snap.tabs.len().saturating_sub(1);
                self.restore_session_tabs(&snap);
                self.save_session();
            }
            "session_delete" => {
                let time = msg.get("time").and_then(Value::as_u64).unwrap_or(0);
                self.shared.store.lock().unwrap().delete_snapshot(time);
                self.reload_internal_pages("sessions");
            }
            "af_save_address" => {
                if let Some(a) = msg.get("address") {
                    self.shared.autofill.lock().unwrap().save_address(a);
                }
                self.reload_internal_pages("autofill");
            }
            "af_delete_address" => {
                self.shared.autofill.lock().unwrap().delete_address(&s("id"));
                self.reload_internal_pages("autofill");
            }
            "af_save_card" => {
                let result = msg.get("card").map(|c| self.shared.autofill.lock().unwrap().save_card(c));
                match result {
                    Some(Err(e)) => self.eval_in_tab(tab_id, &format!("window.__afError && __afError({})", json!(e))),
                    _ => self.reload_internal_pages("autofill"),
                }
            }
            "af_delete_card" => {
                self.shared.autofill.lock().unwrap().delete_card(&s("id"));
                self.reload_internal_pages("autofill");
            }
            "refresh_processes" => self.refresh_process_labels(),
            "check_updates" => {
                self.check_for_updates(true);
                self.reload_internal_pages("settings");
            }
            "install_update" => self.start_update(),
            "set_auto_update" => {
                let mut st = store.lock().unwrap();
                st.settings.auto_update = msg.get("on").and_then(Value::as_bool).unwrap_or(true);
                st.save_settings();
            }
            // Task manager buttons.
            "tm_activate" | "tm_sleep" | "tm_close" => {
                let id = msg.get("id").and_then(Value::as_u64).unwrap_or(0) as u32;
                let home = self.window.id();
                self.make_current_for_tab(id);
                if let Some(index) = self.tab_index(id) {
                    match s("a").as_str() {
                        "tm_activate" => {
                            self.activate(index);
                            self.window.set_minimized(false);
                            self.window.set_focus();
                            self.focused = self.window.id();
                        }
                        "tm_sleep" => {
                            if !self.on_screen(index) && !self.tabs[index].discarded {
                                #[cfg(windows)]
                                {
                                    win::set_low_memory(&self.tabs[index].webview, true);
                                    win::sleep_tab(&self.tabs[index].webview);
                                }
                                self.tabs[index].sleeping = true;
                                self.sync_toolbar();
                            }
                        }
                        _ => self.close_tab(id),
                    }
                }
                if self.focused != self.window.id() || s("a") != "tm_activate" {
                    self.make_current_window(home);
                }
                self.refresh_process_labels();
            }
            "navigate" => {
                let search = store.lock().unwrap().settings.search_url.clone();
                let url = pages::resolve_input(&s("text"), &search);
                self.navigate_active(&url);
            }
            "remove_bookmark" => {
                store.lock().unwrap().remove_bookmark(&s("url"));
                self.reload_tab(tab_id);
                self.sync_toolbar();
            }
            "remove_history" => {
                {
                    let mut st = store.lock().unwrap();
                    let url = s("url");
                    st.history.retain(|h| h.url != url);
                    st.save_history();
                }
                self.reload_tab(tab_id);
            }
            "clear_history" => {
                {
                    let mut st = store.lock().unwrap();
                    st.history.clear();
                    st.save_history();
                }
                self.reload_tab(tab_id);
            }
            "set_adblock" => {
                {
                    let mut st = store.lock().unwrap();
                    st.settings.adblock_enabled = msg.get("on").and_then(Value::as_bool).unwrap_or(true);
                    st.save_settings();
                }
                self.update_youtube_flag();
                self.sync_toolbar();
            }
            "set_search" => {
                let url = s("url");
                if url.contains("%s") {
                    let mut st = store.lock().unwrap();
                    st.settings.search_url = url;
                    st.save_settings();
                }
            }
            "remove_allow" => {
                {
                    let mut st = store.lock().unwrap();
                    let host = s("host");
                    st.settings.adblock_allowlist.retain(|h| *h != host);
                    st.save_settings();
                }
                self.update_youtube_flag();
                self.reload_tab(tab_id);
                self.sync_toolbar();
            }
            "update_filters" => {
                start_filters(&self.shared, &self.engine, &self.proxy, true);
                self.reload_tab(tab_id);
            }
            "clear_data" => {
                if let Some(tab) = self.active_tab() {
                    let _ = tab.webview.clear_all_browsing_data();
                }
            }
            "set_youtube_premium" => {
                let _ = &store;
                self.set_youtube_premium(msg.get("on").and_then(Value::as_bool).unwrap_or(false));
                self.reload_tab(tab_id);
            }
            "import" => self.start_import(tab_id, msg),
            "set_theme" => {
                let id = s("id");
                if id.is_empty() || themes::is_theme(&self.shared.themes_dir.join(&id)) {
                    self.set_theme(&id);
                }
            }
            "remove_theme" => {
                let id = s("id");
                if !id.is_empty() && !id.contains(['/', '\\']) && !id.starts_with('.') {
                    if self.shared.store.lock().unwrap().settings.theme == id {
                        self.set_theme("");
                    }
                    let _ = fs::remove_dir_all(self.shared.themes_dir.join(&id));
                    self.reload_tab(tab_id);
                }
            }
            "set_ntp" => {
                let value = msg.get("value");
                {
                    let mut st = store.lock().unwrap();
                    let text = || value.and_then(Value::as_str).unwrap_or("").chars().take(100).collect::<String>();
                    let on = || value.and_then(Value::as_bool).unwrap_or(true);
                    match s("key").as_str() {
                        "show_clock" => st.settings.show_clock = on(),
                        "show_weather" => st.settings.show_weather = on(),
                        "clock_format" => st.settings.clock_format = text(),
                        "weather_unit" => st.settings.weather_unit = text(),
                        "weather_city" => st.settings.weather_city = text(),
                        _ => {}
                    }
                    st.save_settings();
                }
                // Open New Tab pages pick the change up.
                for tab in &self.tabs {
                    if tab.url == HOME || tab.url.starts_with(&pages::private_home()) {
                        let _ = tab.webview.reload();
                    }
                }
            }
            "set_network" => {
                {
                    let mut st = store.lock().unwrap();
                    let set = &mut st.settings;
                    let mode = s("mode");
                    set.proxy_mode = if ["system", "direct", "manual", "tor"].contains(&mode.as_str()) { mode } else { "system".into() };
                    let scheme = s("scheme");
                    if network::SCHEMES.contains(&scheme.as_str()) {
                        set.proxy_scheme = scheme;
                    }
                    set.proxy_host = s("host").chars().take(253).collect();
                    set.proxy_port = s("port").chars().take(5).collect();
                    set.proxy_bypass = s("bypass").chars().take(2000).collect();
                    let tor_port = s("tor_port");
                    set.tor_port = if network::valid_port(&tor_port) { tor_port } else { "9150".into() };
                    set.webrtc_protect = msg.get("webrtc").and_then(Value::as_bool).unwrap_or(true);
                    st.save_settings();
                }
                self.reload_internal_pages("settings");
            }
            "set_smartscreen" => {
                {
                    let mut st = store.lock().unwrap();
                    st.settings.smartscreen = msg.get("on").and_then(Value::as_bool).unwrap_or(true);
                    st.save_settings();
                }
                self.reload_internal_pages("settings");
            }
            "set_cpu_video" => {
                {
                    let mut st = store.lock().unwrap();
                    st.settings.cpu_video = msg.get("on").and_then(Value::as_bool).unwrap_or(false);
                    st.save_settings();
                }
                self.reload_internal_pages("settings");
            }
            "set_drm_fix" => {
                {
                    let mut st = store.lock().unwrap();
                    st.settings.drm_gpu_fix = Some(msg.get("on").and_then(Value::as_bool).unwrap_or(true));
                    st.save_settings();
                }
                self.reload_internal_pages("settings");
            }
            "restart_browser" => {
                self.restart = true;
                self.quit = true;
            }
            "set_ram_limit" => {
                let mb = msg.get("mb").and_then(Value::as_u64).unwrap_or(0).min(65536) as u32;
                let mut st = store.lock().unwrap();
                st.settings.ram_limit_mb = if mb == 0 { 0 } else { mb.max(512) };
                st.settings.ram_hard_limit = msg.get("hard").and_then(Value::as_bool).unwrap_or(false);
                st.save_settings();
            }
            "set_glass" => self.set_glass(&msg),
            "set_memory_saver" => {
                let mode = s("mode");
                if ["off", "balanced", "maximum"].contains(&mode.as_str()) {
                    let mut st = store.lock().unwrap();
                    st.settings.memory_saver = mode;
                    st.save_settings();
                }
            }
            "set_restore" => {
                let mut st = store.lock().unwrap();
                st.settings.restore_session = msg.get("on").and_then(Value::as_bool).unwrap_or(true);
                st.save_settings();
            }
            "perm_list" => self.request_permissions(tab_id),
            "perm_set" => {
                let origin = s("origin");
                let kind = msg.get("kind").and_then(Value::as_i64).unwrap_or(-1) as i32;
                let state = msg.get("state").and_then(Value::as_i64).unwrap_or(0) as i32;
                if (origin.starts_with("https://") || origin.starts_with("http://")) && (0..=12).contains(&kind) && (0..=2).contains(&state) {
                    #[cfg(windows)]
                    if let Some(i) = self.tab_index(tab_id) {
                        let p = self.proxy.clone();
                        win::set_permission(&self.tabs[i].webview, kind, &origin, state, move || {
                            let _ = p.send_event(UserEvent::Page {
                                tab: tab_id,
                                source: format!("{INTERNAL_PREFIX}permissions"),
                                body: json!({"t": "rb", "a": "perm_list"}).to_string(),
                            });
                        });
                    }
                }
            }
            "set_wideglide" => {
                let on = msg.get("on").and_then(Value::as_bool).unwrap_or(true);
                {
                    let mut st = store.lock().unwrap();
                    st.settings.wideglide = on;
                    st.save_settings();
                }
                #[cfg(windows)]
                sync_wideglide(&self.toolbar, &self.shared.data_dir, on);
                self.reload_internal_pages("settings");
            }
            "set_ai_motion" => {
                let on = msg.get("on").and_then(Value::as_bool).unwrap_or(false);
                {
                    let mut st = store.lock().unwrap();
                    st.settings.ai_motion = on;
                    st.save_settings();
                }
                self.ai_setting(on);
                // Open pages switch straight away (their main frame; embedded players on their next load).
                let js = ai_motion_js(on);
                self.for_all_windows(|app| {
                    for tab in &app.tabs {
                        let _ = tab.webview.evaluate_script(&js);
                    }
                });
            }
            "set_autoplay" => {
                {
                    let mut st = store.lock().unwrap();
                    st.settings.block_autoplay = msg.get("on").and_then(Value::as_bool).unwrap_or(true);
                    st.save_settings();
                }
                self.reload_internal_pages("settings");
            }
            "app_open" => {
                let id = s("id");
                self.open_app(&id, None);
            }
            "app_remove" => {
                let id = s("id");
                self.uninstall_app(&id);
            }
            "set_sidebar" => {
                {
                    let mut st = store.lock().unwrap();
                    st.settings.show_sidebar = msg.get("on").and_then(Value::as_bool).unwrap_or(true);
                    st.save_settings();
                }
                self.for_all_windows(|app| {
                    app.drawer_open = false;
                    app.layout();
                    app.sync_toolbar();
                });
            }
            "sleep_all" => self.sleep_all_background_tabs(),
            // Links from the side bar (more themes, release notes).
            "open_url" => {
                let url = s("url");
                let allowed = ["https://chromewebstore.google.com/", "https://github.com/maddreer/oxide-browser/"];
                if allowed.iter().any(|p| url.starts_with(p)) {
                    self.new_tab(&url);
                }
            }
            "set_bookmarks_bar" => {
                {
                    let mut st = store.lock().unwrap();
                    st.settings.show_bookmarks_bar = msg.get("on").and_then(Value::as_bool).unwrap_or(false);
                    st.save_settings();
                }
                self.layout();
                self.sync_toolbar();
            }
            "make_default" => {
                // Windows only lets the user pick the default browser themselves, in Settings.
                let _ = std::process::Command::new("explorer")
                    .arg("ms-settings:defaultapps?registeredAppUser=Oxide%20Browser")
                    .spawn();
            }
            "open_download" | "show_download" => self.open_download(&s("path"), s("a") == "show_download"),
            "clear_downloads" => {
                let mut list = self.shared.downloads.lock().unwrap();
                list.retain(|d| d.state == "Downloading");
                self.shared.store.lock().unwrap().save_downloads(&list);
                drop(list);
                self.reload_tab(tab_id);
            }
            "pw_reveal" => {
                let (origin, username) = (s("origin"), s("username"));
                let password = self.shared.vault.lock().unwrap().password(&origin, &username);
                if let Some(password) = password {
                    self.eval_in_tab(
                        tab_id,
                        &format!("window.__reveal && window.__reveal({}, {}, {})", json!(origin), json!(username), json!(password)),
                    );
                }
            }
            "pw_delete" => {
                self.shared.vault.lock().unwrap().remove(&s("origin"), &s("username"));
                self.reload_tab(tab_id);
            }
            "pw_unnever" => {
                self.shared.vault.lock().unwrap().set_never(&s("origin"), false);
                self.reload_tab(tab_id);
            }
            "pw_import" => {
                let (added, skipped) = self.shared.vault.lock().unwrap().import_csv(&s("csv"));
                self.eval_in_tab(tab_id, &format!("window.__importDone && window.__importDone({added}, {skipped})"));
            }
            "skip_import" => self.navigate_active(HOME),
            "install_ext" => self.install_extension(&s("text")),
            "remove_ext" => self.remove_extension(&s("folder")),
            "retry_ext" => {
                if let Some(path) = self.safe_extension_folder(&s("folder")) {
                    #[cfg(windows)]
                    {
                        let proxy = self.proxy.clone();
                        win::retry_extension(
                            &self.toolbar,
                            path,
                            self.shared.extensions.clone(),
                            self.shared.data_dir.join("extensions.json"),
                            move || {
                                let _ = proxy.send_event(UserEvent::ExtensionsChanged);
                            },
                        );
                    }
                    #[cfg(not(windows))]
                    let _ = path;
                    self.extensions_changed();
                }
            }
            "toggle_ext" => self.toggle_extension(&s("folder"), msg.get("on").and_then(Value::as_bool).unwrap_or(true)),
            "open_folder" => {
                let dir = match s("which").as_str() {
                    "downloads" => std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Downloads")).unwrap_or_default(),
                    "extensions" => self.shared.ext_dir.clone(),
                    "filters" => self.shared.filters_dir.clone(),
                    _ => self.shared.data_dir.clone(),
                };
                let _ = fs::create_dir_all(&dir);
                let _ = std::process::Command::new("explorer").arg(&dir).spawn();
            }
            _ => {}
        }
    }

    /// Shows the "save password?" bar for a login captured in this tab, if it isn't showing yet.
    fn show_save_password_bar(&mut self, index: usize) {
        let Some(login) = self.tabs.get_mut(index).and_then(|t| t.pending_login.as_mut()) else { return };
        if login.ready {
            return;
        }
        login.ready = true;
        if index == self.active {
            self.layout();
            self.sync_toolbar();
        }
    }

    /// Gives a page's password picker the usernames saved for its site, with a new one-time token.
    fn send_password_accounts(&mut self, tab_id: u32, source: &str) {
        let Some(origin) = passwords::origin_of(source) else { return };
        let accounts = self.shared.vault.lock().unwrap().accounts_for(&origin);
        let Some(index) = self.tab_index(tab_id) else { return };
        if accounts.is_empty() {
            self.tabs[index].pw_token = None;
            return;
        }
        let token = random_token();
        self.tabs[index].pw_token = Some(token.clone());
        self.eval_in_tab(tab_id, &format!("window.__oxidePwAccounts && window.__oxidePwAccounts({}, {})", json!(accounts), json!(token)));
    }

    /// Turns SponsorBlock on or off (and, if given, sets which kinds of segment to skip), applies it to open
    /// YouTube pages straight away, and updates the chips in every window.
    fn set_sponsorblock(&mut self, on: bool, cats: Option<Vec<String>>) {
        let cats = {
            let mut st = self.shared.store.lock().unwrap();
            st.settings.sponsorblock = on;
            if let Some(c) = cats {
                st.settings.sb_categories = c;
            }
            st.save_settings();
            st.settings.sb_categories.clone()
        };
        let js = format!("window.__oxideSbSettings && __oxideSbSettings({on}, {})", json!(cats));
        self.for_all_windows(|app| {
            for tab in app.tabs.iter().filter(|t| is_youtube(&t.url)) {
                let _ = tab.webview.evaluate_script(&js);
            }
            app.sync_toolbar();
        });
    }

    /// Glass: makes (or removes) the current window's wallpaper layer, behind its pages, and lines it up.
    fn ensure_glass_backdrop(&mut self) {
        let wid = self.window.id();
        let on = self.shared.store.lock().unwrap().settings.glass_mode != "off";
        if !on {
            self.glass_backdrops.remove(&wid);
            return;
        }
        if !self.glass_backdrops.contains_key(&wid) {
            let skip_protocol = cfg!(target_os = "linux") && self.context.is_custom_protocol_registered("oxide");
            let shared = self.shared.clone();
            let rect = self.content_rect();
            let p = self.proxy.clone();
            let builder = WebViewBuilder::new_with_web_context(&mut self.context)
                .with_url(format!("{INTERNAL_PREFIX}glass-backdrop"))
                .with_bounds(rect)
                .with_background_color((0, 0, 0, 255))
                .with_ipc_handler(move |request: Request<String>| {
                    let _ = p.send_event(UserEvent::Toolbar(wid, request.body().clone()));
                });
            let builder = if skip_protocol {
                builder
            } else {
                builder.with_custom_protocol("oxide".into(), move |_id, request| serve_internal(&shared, request))
            };
            // Every web view in Oxide must be made with the same engine options, or WebView2 refuses to make it.
            #[cfg(windows)]
            let builder = builder
                .with_browser_extensions_enabled(true)
                .with_additional_browser_args(self.shared.started_args.clone());
            match builder.build_as_child(&self.window) {
                Ok(view) => {
                    // Below every page, so the pages are drawn over it.
                    #[cfg(windows)]
                    win::send_to_back(&view);
                    self.glass_backdrops.insert(wid, view);
                }
                Err(e) => {
                    eprintln!("could not make the glass layer: {e}");
                    return;
                }
            }
        }
        self.position_glass_backdrop();
    }

    /// Glass: lines the current window's wallpaper layer up with the desktop: where the window is on screen,
    /// which wallpaper each monitor shows and how, and clear or frosted.
    fn position_glass_backdrop(&self) {
        let Some(view) = self.glass_backdrops.get(&self.window.id()) else { return };
        let hide = self.is_fullscreen();
        let _ = view.set_visible(!hide);
        if hide {
            return;
        }
        let rect = self.content_rect();
        let _ = view.set_bounds(rect);
        let sf = self.window.scale_factor();
        let at = rect.position.to_physical::<f64>(sf);
        let origin = self.window.inner_position().unwrap_or_default();
        let mode = self.shared.store.lock().unwrap().settings.glass_mode.clone();
        #[cfg(windows)]
        let monitors: Vec<Value> = win::wallpapers()
            .iter()
            .enumerate()
            .map(|(i, w)| json!({"l": w.left, "t": w.top, "w": w.width, "h": w.height, "pos": w.position, "video": w.video,
                "url": format!("{INTERNAL_PREFIX}wallpaper?i={i}&v={}", w.stamp)}))
            .collect();
        #[cfg(not(windows))]
        let monitors: Vec<Value> = Vec::new();
        let js = format!(
            "window.__wp && __wp({})",
            json!({"x": origin.x as f64 + at.x, "y": origin.y as f64 + at.y, "frosted": mode == "frosted", "mons": monitors})
        );
        let _ = view.evaluate_script(&js);
    }

    /// Changes the Glass settings (any of "mode", "text", "clear") and applies them to every window and tab.
    fn set_glass(&mut self, msg: &Value) {
        let g = {
            let mut st = self.shared.store.lock().unwrap();
            if let Some(m) = msg.get("mode").and_then(Value::as_str) {
                if ["off", "clear", "frosted"].contains(&m) { st.settings.glass_mode = m.into(); }
            }
            if let Some(t) = msg.get("text").and_then(Value::as_str) {
                if ["light", "glow"].contains(&t) { st.settings.glass_text = t.into(); }
            }
            if let Some(c) = msg.get("clear").and_then(Value::as_u64) { st.settings.glass_clear = c.min(100) as u8; }
            if let Some(d) = msg.get("dark").and_then(Value::as_bool) { st.settings.glass_dark = d; }
            if let Some(d) = msg.get("darkAll").and_then(Value::as_bool) { st.settings.dark_all = d; }
            st.save_settings();
            glass_cfg(&st.settings)
        };
        let js = format!("window.__oxideGlass && __oxideGlass({})", glass_json(&g));
        let bg = glass_page_background(&g.0);
        let wids: Vec<_> = std::iter::once(self.window.id()).chain(self.others.iter().map(|w| w.window.id())).collect();
        let current = self.window.id();
        for wid in wids {
            if self.make_current_window(wid) {
                self.ensure_glass_backdrop();
            }
        }
        self.make_current_window(current);
        self.for_all_windows(|app| {
            for tab in &app.tabs {
                let _ = tab.webview.set_background_color(bg);
                apply_page_theme(&tab.webview, g.4);
                let _ = tab.webview.evaluate_script(&js);
            }
        });
    }

    /// Changes the Netflix settings (any of "ads", "intros", "still" in the message), applies them to open
    /// Netflix pages straight away, and updates the chips in every window.
    fn set_netflix(&mut self, msg: &Value) {
        let js = {
            let mut st = self.shared.store.lock().unwrap();
            if let Some(v) = msg.get("ads").and_then(Value::as_bool) { st.settings.netflix_skip_ads = v; }
            if let Some(v) = msg.get("intros").and_then(Value::as_bool) { st.settings.netflix_skip_intros = v; }
            if let Some(v) = msg.get("still").and_then(Value::as_bool) { st.settings.netflix_still_watching = v; }
            // The GPU crash fix is a start-up switch of the engine: it takes effect after a restart.
            if let Some(v) = msg.get("gpuFix").and_then(Value::as_bool) { st.settings.drm_gpu_fix = Some(v); }
            st.save_settings();
            netflix_settings_js(&st.settings)
        };
        self.for_all_windows(|app| {
            for tab in app.tabs.iter().filter(|t| is_netflix(&t.url)) {
                let _ = tab.webview.evaluate_script(&js);
            }
            app.sync_toolbar();
        });
    }

    /// Turns "I pay for YouTube Premium" on or off, in every window, and reloads open YouTube pages.
    fn set_youtube_premium(&mut self, on: bool) {
        {
            let mut st = self.shared.store.lock().unwrap();
            st.settings.youtube_premium = on;
            st.save_settings();
        }
        self.for_all_windows(|app| {
            app.update_youtube_flag();
            for tab in app.tabs.iter().filter(|t| is_youtube(&t.url)) {
                let _ = tab.webview.reload();
            }
            app.sync_toolbar();
            app.reload_internal_pages("settings");
        });
    }

    /// Tells every tab, right away and for future pages, whether YouTube ad blocking is on.
    fn update_youtube_flag(&self) {
        let off = self.shared.store.lock().unwrap().youtube_blocking_off();
        let js = youtube_flag_js(off);
        for tab in &self.tabs {
            #[cfg(windows)]
            win::add_document_script(&tab.webview, &js);
            let _ = tab.webview.evaluate_script(&js);
        }
    }

    fn reload_internal_pages(&self, page: &str) {
        let url = format!("{INTERNAL_PREFIX}{page}");
        for tab in &self.tabs {
            if tab.url.starts_with(&url) {
                let _ = tab.webview.reload();
            }
        }
    }

    fn start_import(&mut self, tab_id: u32, msg: &Value) {
        {
            let mut status = self.shared.import.lock().unwrap();
            if status.running {
                return;
            }
            status.running = true;
            status.messages.clear();
        }
        let request = importer::ImportRequest {
            profile_dir: PathBuf::from(msg.get("profile").and_then(Value::as_str).unwrap_or("")),
            bookmarks: msg.get("bookmarks").and_then(Value::as_bool).unwrap_or(false),
            history: msg.get("history").and_then(Value::as_bool).unwrap_or(false),
            extension_ids: msg
                .get("extensions")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                .unwrap_or_default(),
        };
        let ext_dir = self.shared.ext_dir.clone();
        let themes_dir = self.shared.themes_dir.clone();
        let work_dir = self.shared.data_dir.join("import-tmp");
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let result = importer::run(&request, &ext_dir, &themes_dir, &work_dir);
            let _ = proxy.send_event(UserEvent::ImportDone(result));
        });
        self.reload_tab(tab_id);
    }

    fn finish_import(&mut self, result: importer::ImportResult) {
        let (bookmarks, history) = self.shared.store.lock().unwrap().merge_import(result.bookmarks, result.history);
        let ext_count = result.extensions.len();
        if let Some(theme) = result.themes.first() {
            self.set_theme(&theme.clone());
        }
        #[cfg(windows)]
        for folder in result.extensions {
            let proxy = self.proxy.clone();
            win::add_extension(
                &self.toolbar,
                folder,
                self.shared.extensions.clone(),
                self.shared.data_dir.join("extensions.json"),
                move || {
                    let _ = proxy.send_event(UserEvent::ExtensionsChanged);
                },
            );
        }
        {
            let mut status = self.shared.import.lock().unwrap();
            status.running = false;
            status.messages = vec![format!(
                "Done: {bookmarks} bookmarks, {history} history entries and {ext_count} extensions imported."
            )];
            status.messages.extend(result.messages);
        }
        self.reload_internal_pages("import");
        self.sync_toolbar();
    }

    /// Paints the toolbar with the current theme and reloads open New Tab pages.
    fn apply_theme(&self) {
        let css = themes::toolbar_css(self.shared.theme_dir().as_deref(), &self.shared.theme_version());
        let _ = self.toolbar.evaluate_script(&format!("window.rbTheme && window.rbTheme({})", json!(css)));
        for tab in &self.tabs {
            if tab.url == HOME || tab.url.starts_with(&pages::private_home()) {
                let _ = tab.webview.reload();
            }
        }
    }

    fn set_theme(&mut self, id: &str) {
        {
            let mut store = self.shared.store.lock().unwrap();
            store.settings.theme = id.to_string();
            store.save_settings();
        }
        self.for_all_windows(|app| app.apply_theme());
        self.reload_internal_pages("settings");
    }

    fn set_extension_status(&self, folder: &str, text: &str) {
        let mut list = self.shared.extensions.lock().unwrap();
        match list.iter_mut().find(|e| e.folder == folder) {
            Some(e) => e.status = text.to_string(),
            None => list.push(ExtensionInfo {
                folder: folder.to_string(),
                name: folder.to_string(),
                status: text.to_string(),
                id: String::new(),
                enabled: true,
            }),
        }
    }

    /// Reloads open oxide://extensions pages and refreshes the toolbar's store button.
    fn extensions_changed(&self) {
        let page = format!("{INTERNAL_PREFIX}extensions");
        for tab in &self.tabs {
            if tab.url.starts_with(&page) {
                let _ = tab.webview.reload();
            }
        }
        self.sync_toolbar();
    }

    /// Installs an extension from a Chrome Web Store link or id.
    fn install_extension(&mut self, text: &str) {
        let Some(id) = webstore::parse_id(text) else {
            self.open_page(&format!("{INTERNAL_PREFIX}extensions"));
            return;
        };
        let busy = self
            .shared
            .extensions
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.folder == id && (e.status == "Loaded" || e.status.ends_with('…')));
        if !busy {
            self.set_extension_status(&id, "Downloading…");
            let ext_dir = self.shared.ext_dir.clone();
            let themes_dir = self.shared.themes_dir.clone();
            let proxy = self.proxy.clone();
            std::thread::spawn(move || {
                let result = webstore::download_and_unpack(&id, &ext_dir);
                // A Chrome theme isn't loaded as an extension: Oxide applies it itself.
                if let Ok(path) = &result {
                    if themes::is_theme(path) {
                        let dest = themes_dir.join(&id);
                        let _ = fs::create_dir_all(&themes_dir);
                        let _ = fs::remove_dir_all(&dest);
                        if fs::rename(path, &dest).is_ok() {
                            let _ = proxy.send_event(UserEvent::ThemeInstalled(id));
                            return;
                        }
                    }
                }
                let _ = proxy.send_event(UserEvent::ExtensionDownloaded { folder: id, result });
            });
        }
        self.extensions_changed();
    }

    fn safe_extension_folder(&self, folder: &str) -> Option<PathBuf> {
        if folder.is_empty() || folder.contains(['/', '\\']) || folder.starts_with('.') {
            return None;
        }
        Some(self.shared.ext_dir.join(folder))
    }

    fn remove_extension(&mut self, folder: &str) {
        let Some(path) = self.safe_extension_folder(folder) else { return };
        #[cfg(windows)]
        {
            let proxy = self.proxy.clone();
            win::remove_extension(
                &self.toolbar,
                path,
                self.shared.extensions.clone(),
                self.shared.data_dir.join("extensions.json"),
                move || {
                    let _ = proxy.send_event(UserEvent::ExtensionsChanged);
                },
            );
        }
        #[cfg(not(windows))]
        let _ = path;
        self.extensions_changed();
    }

    fn toggle_extension(&mut self, folder: &str, on: bool) {
        let id = self
            .shared
            .extensions
            .lock()
            .unwrap()
            .iter()
            .find(|e| e.folder == folder)
            .map(|e| e.id.clone())
            .unwrap_or_default();
        if id.is_empty() {
            return;
        }
        #[cfg(windows)]
        {
            let proxy = self.proxy.clone();
            win::set_extension_enabled(&self.toolbar, folder.to_string(), id, on, self.shared.extensions.clone(), move || {
                let _ = proxy.send_event(UserEvent::ExtensionsChanged);
            });
        }
        #[cfg(not(windows))]
        let _ = on;
    }

    fn handle(&mut self, event: UserEvent) {
        match event {
            UserEvent::Toolbar(_, body) => {
                if let Ok(msg) = serde_json::from_str(&body) {
                    self.handle_toolbar(msg);
                }
            }
            UserEvent::Ai(reply) => self.ai_reply(reply),
            UserEvent::AiPackDone(ok) => self.ai_pack_done(ok),
            UserEvent::AiProgress => self.ai_push_pill(),
            UserEvent::AiDetected(gpu) => self.ai_detected(gpu),
            UserEvent::FrameMessage { tab, frame, body } => {
                let msg: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                match msg.get("t").and_then(Value::as_str) {
                    Some("ai") => self.ai_page(tab, frame, &msg),
                    Some("frame-gone") => self.ai_frame_gone(tab, frame),
                    _ => {}
                }
            }
            UserEvent::Page { tab, source, body } => {
                if let Ok(msg) = serde_json::from_str(&body) {
                    self.handle_page(tab, &source, msg);
                }
            }
            UserEvent::Title(id, title) => {
                if let Some(index) = self.tab_index(id).filter(|&i| !self.tabs[i].discarded) {
                    let url = self.tabs[index].url.clone();
                    self.tabs[index].title = title.clone();
                    if is_web_page(&url) && !title.is_empty() {
                        self.shared.store.lock().unwrap().update_history_title(&url, &title);
                    }
                    if index == self.active {
                        self.sync_toolbar();
                    }
                }
            }
            UserEvent::Load { tab, started, url } => {
                let Some(index) = self.tab_index(tab) else { return };
                if self.tabs[index].discarded {
                    return; // the empty stand-in for an unloaded tab
                }
                {
                    let t = &mut self.tabs[index];
                    t.loading = started;
                    if !url.is_empty() {
                        t.url = url.clone();
                    }
                    if started {
                        t.pw_token = None;
                        t.blocked.set(0);
                        t.cosmetic_exceptions.clear();
                        t.generichide = false;
                    }
                }
                if started {
                    self.ai_drop_tab(index);
                }
                if !started && !self.tabs[index].private {
                    self.save_session();
                }
                // A tab's start-up scripts keep the AI motion setting from when the tab was made, so tell each
                // loaded page the current one.
                if !started && is_web_page(&url) {
                    let on = self.shared.store.lock().unwrap().settings.ai_motion;
                    let _ = self.tabs[index].webview.evaluate_script(&ai_motion_js(on));
                }
                // The site's remembered zoom (or 100% for sites without one).
                if !started && is_web_page(&url) {
                    let want = self.shared.store.lock().unwrap().settings.site_zoom.get(&storage::host_of(&url)).copied().unwrap_or(1.0);
                    if (self.tabs[index].zoom - want).abs() > 0.001 {
                        #[cfg(windows)]
                        win::set_zoom(&self.tabs[index].webview, want);
                        self.tabs[index].zoom = want;
                        if index == self.active {
                            self.sync_toolbar();
                        }
                    }
                }
                if !started && index == self.active {
                    self.capture_active_thumb();
                }
                // A login was sent and the next page has loaded: now offer to save it.
                if !started {
                    self.show_save_password_bar(index);
                }
                if !started && is_web_page(&url) && !self.tabs[index].private {
                    let title = self.tabs[index].title.clone();
                    let mut store = self.shared.store.lock().unwrap();
                    store.add_history(&url, &title);
                    store.save_history();
                }
                if index == self.active {
                    self.sync_toolbar();
                }
            }
            UserEvent::OpenTab(url) => {
                // Right after launch, before the user has done anything, nothing should open tabs by itself.
                // Some extensions (Dark Reader) open their help or welcome page at every start under WebView2.
                if !self.user_acted && self.started_at.elapsed() < std::time::Duration::from_secs(20) {
                    eprintln!("ignored a tab opened by itself at startup: {url}");
                    return;
                }
                // Already open (in any window): go to it instead of opening it twice.
                let same = |u: &str| u.trim_end_matches('/') == url.trim_end_matches('/');
                if let Some(i) = self.tabs.iter().position(|t| same(&t.url)) {
                    self.activate(i);
                    return;
                }
                if let Some(k) = self.others.iter().position(|w| w.tabs.iter().any(|t| same(&t.url))) {
                    self.swap_with(k);
                    if let Some(i) = self.tabs.iter().position(|t| same(&t.url)) {
                        self.activate(i);
                    }
                    self.window.set_focus();
                    self.focused = self.window.id();
                    return;
                }
                // Links from a site app's window open in a normal window.
                if self.app_mode.is_some() {
                    self.open_in_normal_window(&url);
                    return;
                }
                // A link opened from a private tab stays private, and one from a container tab stays in its container.
                let private = self.active_tab().map(|t| t.private).unwrap_or(false);
                let container = self.active_tab().and_then(|t| t.container.clone());
                self.open_tab_in(&url, private, container);
            }
            UserEvent::Fullscreen(id, on) => {
                if self.active_tab().map(|t| t.id) == Some(id) {
                    self.page_fullscreen = on;
                    self.apply_fullscreen();
                }
            }
            UserEvent::External(urls) => {
                let mut opened_app = false;
                for url in urls {
                    if let Some(id) = url.strip_prefix("oxide-app:") {
                        self.open_app(id, None);
                        opened_app = true;
                    } else {
                        self.open_in_normal_window(&url);
                    }
                }
                if !opened_app {
                    self.window.set_minimized(false);
                    self.window.set_focus();
                }
            }
            UserEvent::Download(event) => self.on_download(event),
            UserEvent::UpdateChecked { result, manual } => {
                let skipped = self.shared.store.lock().unwrap().settings.skipped_version.clone();
                let status = match result {
                    Ok(Some(r)) if manual || r.version != skipped => {
                        self.update_bar_hidden = false;
                        updater::Status::Available(r)
                    }
                    Ok(_) => updater::Status::UpToDate,
                    // A failed automatic check stays quiet; a manual one says what went wrong.
                    Err(e) if manual => updater::Status::Failed(e),
                    Err(_) => updater::Status::Idle,
                };
                *self.shared.update.lock().unwrap() = status;
                self.refresh_update_ui();
            }
            UserEvent::UpdateProgress(pct) => {
                let changed = {
                    let mut status = self.shared.update.lock().unwrap();
                    match &mut *status {
                        updater::Status::Downloading(_, p) if *p != pct => {
                            *p = pct;
                            true
                        }
                        _ => false,
                    }
                };
                if changed {
                    let bar = self.update_bar_state();
                    self.for_all_windows(|app| {
                        let _ = app.toolbar.evaluate_script(&format!("window.rbUpdateBar && rbUpdateBar({})", json!(bar)));
                    });
                }
            }
            UserEvent::Screenshot { title, result } => match result {
                Ok(png) => self.save_screenshot(&title, png),
                Err(e) => eprintln!("screenshot failed: {e}"),
            },
            UserEvent::UpdateDownloaded(result) => match result {
                Ok(installer) => {
                    *self.shared.update.lock().unwrap() = updater::Status::Installing;
                    self.refresh_update_ui();
                    // The installer waits for Oxide to close, installs, then starts Oxide again with these tabs.
                    match std::process::Command::new(&installer)
                        .arg("--update")
                        .arg(format!("--pid={}", std::process::id()))
                        .spawn()
                    {
                        Ok(_) => self.quit = true,
                        Err(e) => {
                            *self.shared.update.lock().unwrap() = updater::Status::Failed(format!("couldn't start the installer ({e})"));
                            self.refresh_update_ui();
                        }
                    }
                }
                Err(e) => {
                    *self.shared.update.lock().unwrap() = updater::Status::Failed(e);
                    self.update_bar_hidden = true;
                    self.refresh_update_ui();
                }
            },
            UserEvent::TearMove(x, y) => self.tear_move(x, y),
            UserEvent::TearEnd(x, y) => self.tear_end(x, y),
            UserEvent::Tick(n) => {
                // Keeps the tab counts that the side bar and task manager show up to date.
                self.refresh_process_labels();
                // A login that went through without the page changing at all: offer after a few seconds.
                let waiting: Vec<usize> = (0..self.tabs.len())
                    .filter(|&i| self.tabs[i].pending_login.as_ref().map_or(false, |l| !l.ready && l.since.elapsed().as_secs() >= 6))
                    .collect();
                for i in waiting {
                    self.show_save_password_bar(i);
                }
                if (n == 4 || n % 4320 == 0) && self.shared.store.lock().unwrap().settings.auto_update {
                    self.check_for_updates(false);
                }
                self.finish_stuck_downloads();
                // A copy of the open tabs for Tab history every 5 minutes (only when they've changed).
                if n % 60 == 30 {
                    self.snapshot_session();
                }
                self.for_all_windows(|app| {
                    app.enforce_ram_limit();
                    app.update_memory_chip();
                    if n % 6 == 0 {
                        app.sleep_idle_tabs();
                    }
                    // A fresh picture of the tab on screen every 20 seconds, for tab hover previews.
                    if n % 4 == 1 {
                        app.capture_active_thumb();
                    }
                });
            }
            UserEvent::Audio { tab, playing, muted } => {
                if let Some(i) = self.tab_index(tab) {
                    self.tabs[i].audio = playing;
                    self.tabs[i].muted = muted;
                    self.sync_toolbar();
                }
            }
            UserEvent::Zoom { tab, factor } => self.record_zoom(tab, factor),
            #[cfg(windows)]
            UserEvent::WorkerCheck { tab, worker, start } => {
                let stuck = self.tab_workers.get(&tab).map_or(false, |w| w.borrow_mut().is_stuck(&worker, start));
                if let (true, Some(i)) = (stuck, self.tab_index(tab)) {
                    win::stop_worker(&self.tabs[i].webview, &worker);
                    builtin::log(&self.shared.data_dir, "A site's service worker hung while starting (WebView2 bug 5764); restarted it");
                }
            }
            #[cfg(not(windows))]
            UserEvent::WorkerCheck { .. } => {}
            UserEvent::Sponsor { tab, video, segments } => {
                self.eval_in_tab(tab, &format!("window.__oxideSb && __oxideSb({}, {})", json!(video), json!(segments)));
            }
            UserEvent::UrlChanged { tab, url } => {
                let Some(i) = self.tab_index(tab) else { return };
                if self.tabs[i].discarded || url.is_empty() || self.tabs[i].url == url {
                    return;
                }
                self.tabs[i].url = url.clone();
                if is_web_page(&url) && !self.tabs[i].private {
                    let title = self.tabs[i].title.clone();
                    let mut store = self.shared.store.lock().unwrap();
                    store.add_history(&url, &title);
                    store.save_history();
                }
                if i == self.active {
                    self.sync_toolbar();
                }
                self.save_session();
            }
            UserEvent::TabFocused(tab) => {
                // Split screen: the page clicked into becomes the one the address bar shows.
                if self.split.map_or(false, |(a, b)| a == tab || b == tab) && self.split_visible() {
                    if let Some(i) = self.tab_index(tab) {
                        if i != self.active {
                            self.active = i;
                            self.sync_toolbar();
                        }
                    }
                }
            }
            UserEvent::Permissions { tab, list } => self.show_permissions(tab, list),
            UserEvent::Thumb { tab, data } => {
                if let Some(i) = self.tab_index(tab) {
                    self.tabs[i].thumb = Some(data);
                }
            }
            UserEvent::AppIcon { app, png, tab } => self.finish_app_install(app, png, tab),
            UserEvent::FindCount(q, n) => {
                let _ = self.toolbar.evaluate_script(&format!("window.rbFindCount({}, {n})", json!(q)));
            }
            UserEvent::Blocked(id) => {
                if self.active_tab().map(|t| t.id) == Some(id) {
                    self.sync_toolbar();
                }
            }
            UserEvent::FiltersReady => self.sync_toolbar(),
            UserEvent::ExtensionDownloaded { folder, result } => {
                match result {
                    #[cfg(windows)]
                    Ok(path) => {
                        let proxy = self.proxy.clone();
                        win::add_extension(
                            &self.toolbar,
                            path,
                            self.shared.extensions.clone(),
                            self.shared.data_dir.join("extensions.json"),
                            move || {
                                let _ = proxy.send_event(UserEvent::ExtensionsChanged);
                            },
                        );
                    }
                    #[cfg(not(windows))]
                    Ok(_) => {}
                    Err(e) if e.starts_with("Not installed") => self.set_extension_status(&folder, &e),
                    Err(e) => self.set_extension_status(&folder, &format!("Error: {e}")),
                }
                self.extensions_changed();
            }
            UserEvent::ExtensionsChanged => self.extensions_changed(),
            UserEvent::ThemeInstalled(id) => {
                self.shared.extensions.lock().unwrap().retain(|e| e.folder != id);
                self.set_theme(&id);
                self.extensions_changed();
            }
            UserEvent::ImportDone(result) => self.finish_import(result),
        }
    }
}

/// WebView2's engine died, so every tab is blank: save and start Oxide again.
/// Gives up after 3 restarts in a row so a crash at startup can't loop forever.
#[cfg_attr(not(windows), allow(dead_code))]
/// For `--after-restart=<pid>`: waits (up to 15 s) for that Oxide to quit. Returns true if this is a restart.
fn wait_for_previous_instance() -> bool {
    let Some(pid) = std::env::args().find_map(|a| a.strip_prefix("--after-restart=").and_then(|n| n.parse::<u32>().ok())) else {
        return false;
    };
    #[cfg(windows)]
    unsafe {
        use windows::Win32::{
            Foundation::CloseHandle,
            System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
        };
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(handle, 15_000);
            let _ = CloseHandle(handle);
        }
    }
    let _ = pid;
    // Give its WebView2 processes a moment to close too, so the new start-up options apply.
    std::thread::sleep(std::time::Duration::from_millis(1500));
    true
}

fn restart_after_crash(store: &Arc<Mutex<Store>>) -> ! {
    if let Ok(store) = store.lock() {
        store.save_history();
    }
    let restarts: u32 = std::env::args()
        .find_map(|a| a.strip_prefix("--crash-restart=").and_then(|n| n.parse().ok()))
        .unwrap_or(0);
    if restarts < 3 {
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe)
                .arg(format!("--crash-restart={}", restarts + 1))
                .args(profiles::relaunch_args())
                .spawn();
        }
    }
    std::process::exit(1);
}

const EXTENSIONS_README: &str = "Put unpacked browser extensions here, one folder per extension.\r\n\
Each extension folder must contain a manifest.json file.\r\n\
Restart Oxide Browser after adding or removing an extension.\r\n";

fn main() -> wry::Result<()> {
    // Each profile has its own data folder (cookies, history, passwords, settings…).
    let root_dir = data_dir();
    let profile = profiles::current();
    let data_dir = profiles::dir_for(&root_dir, &profile);
    let _ = fs::create_dir_all(&data_dir);
    // Links from other apps arrive as command-line arguments. If Oxide is already open, hand them over.
    let start_urls = instance::urls_from_args();
    // Started from an installed site app's shortcut (`--app=<id>`).
    let start_app: Option<apps::SiteApp> = std::env::args()
        .find_map(|a| a.strip_prefix("--app=").map(str::to_string))
        .and_then(|id| apps::find(&data_dir, &id));
    let forward: Vec<String> = match &start_app {
        Some(app) => vec![format!("oxide-app:{}", app.id)],
        None => start_urls.clone(),
    };
    // Restarted from Settings: wait for the old Oxide to close, then reopen its tabs.
    let restarted = wait_for_previous_instance();
    if !restarted
        && !std::env::args().any(|a| a.starts_with("--crash-restart"))
        && instance::forward_to_running(&data_dir, &forward)
    {
        return Ok(());
    }
    let ext_dir = data_dir.join("extensions");
    let filters_dir = data_dir.join("filters");
    let _ = fs::create_dir_all(&ext_dir);
    let _ = fs::create_dir_all(&filters_dir);
    let readme = ext_dir.join("README.txt");
    if !readme.exists() {
        let _ = fs::write(&readme, EXTENSIONS_README);
    }

    // Which version and video switches this run has (to match against a crash later).
    {
        let s = Store::load(&data_dir).settings;
        let cards = network::nvidia_cards().iter().map(|(n, v)| format!("{n} (driver {v})")).collect::<Vec<_>>().join(", ");
        builtin::log(&data_dir, &format!(
            "Oxide {} started; GPU crash fix {}, video decoded on the {}; {cards}",
            env!("CARGO_PKG_VERSION"),
            if network::drm_gpu_fix(&s) { "on" } else { "off" },
            if s.cpu_video { "processor" } else { "graphics card" },
        ));
    }
    let shared = Arc::new(Shared {
        store: Arc::new(Mutex::new(Store::load(&data_dir))),
        extensions: Arc::new(Mutex::new(Vec::new())),
        filters: Arc::new(Mutex::new(FilterStatus { loading: true, lists: vec![], errors: vec![] })),
        import: Arc::new(Mutex::new(ImportStatus::default())),
        downloads: Arc::new(Mutex::new(Store::load(&data_dir).load_downloads())),
        installed: std::env::current_exe()
            .map(|p| p.to_string_lossy().to_lowercase().contains("\\programs\\oxide browser\\"))
            .unwrap_or(false),
        vault: Arc::new(Mutex::new(passwords::Vault::load(&data_dir))),
        data_dir: data_dir.clone(),
        ext_dir,
        filters_dir,
        themes_dir: data_dir.join("themes"),
        procs: Arc::new(Mutex::new(std::collections::HashMap::new())),
        tab_info: Mutex::new(Vec::new()),
        update: Mutex::new(updater::Status::Idle),
        started_args: network::browser_args(&Store::load(&data_dir).settings),
        autofill: Arc::new(Mutex::new(autofill::Autofill::load(&data_dir))),
        root_dir: root_dir.clone(),
        profile: profile.clone(),
        popup_payload: Mutex::new(String::new()),
        ai: Mutex::new(Default::default()),
    });
    // Themes installed as extensions by older versions move to the themes folder.
    let _ = fs::create_dir_all(&shared.themes_dir);
    if let Ok(entries) = fs::read_dir(&shared.ext_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && themes::is_theme(&path) {
                let name = entry.file_name();
                let dest = shared.themes_dir.join(&name);
                if !dest.exists() && fs::rename(&path, &dest).is_ok() {
                    for marker in ["crashed", "loading"] {
                        let mut m = name.clone();
                        m.push(format!(".{marker}"));
                        let _ = fs::remove_file(shared.ext_dir.join(m));
                    }
                }
            }
        }
    }

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // No Windows title bar: the tab strip is the title bar, like Chrome. The undecorated shadow
    // keeps the normal window shadow and resizable edges.
    let window = build_window(&event_loop, None, None, true);

    // All web views share one data folder, so cookies and logins are shared between tabs and windows.
    let mut context = WebContext::new(Some(data_dir.join("webview")));
    let toolbar = build_toolbar(&mut context, &window, &shared, &proxy, start_app.is_some())?;

    #[cfg(windows)]
    {
        let store = shared.store.clone();
        win::on_browser_crash(&toolbar, move || {
            restart_after_crash(&store);
        });
    }

    #[cfg(windows)]
    {
        let p = proxy.clone();
        if let Err(e) = win::sync_extensions(
            &toolbar,
            shared.ext_dir.clone(),
            data_dir.join("extensions.json"),
            shared.extensions.clone(),
            move || {
                let _ = p.send_event(UserEvent::ExtensionsChanged);
            },
        ) {
            builtin::log(&data_dir, &format!("extensions could not load: {e}"));
        }
        // The built-in video enhancer.
        let wideglide_on = shared.store.lock().unwrap().settings.wideglide;
        sync_wideglide(&toolbar, &data_dir, wideglide_on);
    }

    let engine: SharedEngine = Default::default();
    start_filters(&shared, &engine, &proxy, false);

    let window_id = window.id();
    let mut app = App {
        window,
        toolbar,
        context,
        tabs: Vec::new(),
        active: 0,
        next_id: 1,
        proxy,
        shared,
        engine,
        quit: false,
        restart: false,
        closed_tabs: Vec::new(),
        find_open: false,
        suggest_rows: 0,
        page_fullscreen: false,
        f11: false,
        dl_panel: None,
        dl_panel_shown: false,
        popup: None,
        popup_shown: false,
        popup_rect: (0.0, 0.0, 0.0, 0.0),
        split: None,
        split_ratio: 0.5,
        app_mode: None,
        sidebar: None,
        drawer_open: false,
        dl_panel_closed: None,
        glass_backdrops: Default::default(),
        others: Vec::new(),
        focused: window_id,
        pending_window: None,
        tear: None,
        spare: None,
        want_spare: false,
        started_at: std::time::Instant::now(),
        user_acted: false,
        update_bar_hidden: false,
        #[cfg(windows)]
        tab_frames: std::collections::HashMap::new(),
        #[cfg(windows)]
        tab_workers: std::collections::HashMap::new(),
        groups: Vec::new(),
        next_group: 1,
        popup_kind: String::new(),
        cursor: (0.0, 0.0),
        split_drag: false,
        restore_pending: false,
    };
    {
        // Memory figure every 5 seconds; memory saver checks the background tabs twice a minute.
        let proxy = app.proxy.clone();
        std::thread::spawn(move || {
            for n in 1u64.. {
                std::thread::sleep(std::time::Duration::from_secs(if n == 1 { 2 } else { 5 }));
                if proxy.send_event(UserEvent::Tick(n)).is_err() {
                    break;
                }
            }
        });
    }
    {
        let proxy = app.proxy.clone();
        instance::listen(&data_dir, move |urls| {
            let _ = proxy.send_event(UserEvent::External(urls));
        });
    }
    // First start: offer to import from other browsers on this PC.
    let first_run = {
        let mut store = app.shared.store.lock().unwrap();
        let first = !store.settings.import_prompted;
        if first {
            store.settings.import_prompted = true;
            store.save_settings();
        }
        first
    };
    let session = {
        let store = app.shared.store.lock().unwrap();
        if store.settings.restore_session || restarted { store.load_session() } else { storage::Session::default() }
    };
    // The last session goes into Tab history first, whatever happens next (crash, settings, an update).
    {
        app.shared.store.lock().unwrap().snapshot_last_session();
    }
    if let Some(site) = &start_app {
        // Only the app's window; the last session comes back when a normal window is opened.
        app.setup_app_window(&site.id);
        app.restore_pending = true;
        app.new_tab(&site.url);
    } else if first_run && !importer::detect().is_empty() {
        app.new_tab(&format!("{INTERNAL_PREFIX}import"));
    } else if !session.tabs.is_empty() {
        // Continue where you left off.
        app.restore_session_tabs(&session);
    } else if start_urls.is_empty() {
        app.new_tab(HOME);
    }
    app.ensure_sidebar();
    app.layout();
    if start_app.is_none() {
        for url in &start_urls {
            app.new_tab(url);
        }
    }

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { window_id, event, .. } => {
                if !app.make_current_window(window_id) {
                    return;
                }
                match event {
                    WindowEvent::CloseRequested => app.close_window(window_id),
                    WindowEvent::Focused(true) => {
                        app.focused = window_id;
                        // The wallpaper may have changed while Oxide was in the background.
                        app.ensure_glass_backdrop();
                    }
                    WindowEvent::Moved(_) => app.position_glass_backdrop(),
                    WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                        app.ensure_glass_backdrop();
                        app.layout();
                        app.sync_toolbar(); // maximize / restore icon
                    }
                    // Split screen: drag the gap between the two pages to resize them.
                    WindowEvent::CursorMoved { position, .. } => {
                        let p = position.to_logical::<f64>(app.window.scale_factor());
                        app.cursor = (p.x, p.y);
                        if app.split_drag {
                            let full = app.content_rect();
                            let sf = app.window.scale_factor();
                            let fp = full.position.to_logical::<f64>(sf);
                            let fz = full.size.to_logical::<f64>(sf);
                            app.split_ratio = ((p.x - fp.x - SPLIT_GAP / 2.0) / (fz.width - SPLIT_GAP)).clamp(0.15, 0.85);
                            app.show_tabs();
                        } else {
                            let on = app.on_split_divider(p.x, p.y);
                            app.window.set_cursor_icon(if on { tao::window::CursorIcon::ColResize } else { tao::window::CursorIcon::Default });
                        }
                    }
                    WindowEvent::MouseInput { state, button: tao::event::MouseButton::Left, .. } => {
                        if state == tao::event::ElementState::Pressed && app.on_split_divider(app.cursor.0, app.cursor.1) {
                            app.split_drag = true;
                        } else if state == tao::event::ElementState::Released && app.split_drag {
                            app.split_drag = false;
                        }
                    }
                    WindowEvent::CursorLeft { .. } => {
                        if !left_button_down() {
                            app.split_drag = false;
                        }
                    }
                    _ => {}
                }
            }
            Event::UserEvent(event) => {
                // Work in the window the event belongs to.
                match &event {
                    UserEvent::Toolbar(wid, _) => {
                        if !app.make_current_window(*wid) {
                            return;
                        }
                    }
                    UserEvent::Page { tab, .. }
                    | UserEvent::Title(tab, _)
                    | UserEvent::Load { tab, .. }
                    | UserEvent::Blocked(tab)
                    | UserEvent::Audio { tab, .. }
                    | UserEvent::Zoom { tab, .. }
                    | UserEvent::WorkerCheck { tab, .. }
                    | UserEvent::UrlChanged { tab, .. }
                    | UserEvent::Sponsor { tab, .. }
                    | UserEvent::TabFocused(tab)
                    | UserEvent::Permissions { tab, .. }
                    | UserEvent::Thumb { tab, .. }
                    | UserEvent::Fullscreen(tab, _) => {
                        if !app.make_current_for_tab(*tab) {
                            return;
                        }
                    }
                    UserEvent::FrameMessage { tab, .. } => {
                        if !app.make_current_for_tab(*tab) {
                            return;
                        }
                    }
                    UserEvent::Ai(reply) => {
                        if let Some(tab) = reply.tab() {
                            if !app.make_current_for_tab(tab) {
                                return;
                            }
                        }
                    }
                    _ => {}
                }
                app.handle(event);
            }
            _ => return,
        }
        if app.pending_window.is_some() && !app.quit {
            app.open_pending_window(target);
        }
        if app.want_spare && !app.quit {
            app.make_spare(target);
        }
        if app.quit {
            app.save_session();
            app.shared.store.lock().unwrap().save_history();
            if app.restart {
                // The new Oxide waits for this one (and its WebView2 processes) to close first.
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe)
                        .arg(format!("--after-restart={}", std::process::id()))
                        .args(profiles::relaunch_args())
                        .spawn();
                }
            }
            *control_flow = ControlFlow::Exit;
            return;
        }
        // Back to the window the user is in, for links from other apps, new tabs and so on.
        let focused = app.focused;
        if !app.make_current_window(focused) {
            app.focused = app.window.id();
        }
    });
}
