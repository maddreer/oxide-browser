//! Windows-only parts that talk to WebView2 directly: network-level ad blocking,
//! back/forward/stop, and loading browser extensions.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
};

use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::core::{Interface, BOOL, HSTRING, PWSTR};
use wry::{WebView, WebViewExtWindows};

use crate::{
    filters::{self, SharedEngine},
    webstore,
    pages::{ExtensionInfo, INTERNAL_PREFIX},
    storage::Store,
};

fn request_type(context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT, is_main_document: bool) -> &'static str {
    let c = context;
    if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT {
        if is_main_document { "document" } else { "subdocument" }
    } else if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET {
        "stylesheet"
    } else if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE {
        "image"
    } else if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA || c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_TEXT_TRACK {
        "media"
    } else if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT {
        "font"
    } else if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT {
        "script"
    } else if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST || c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH {
        "xhr"
    } else if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING {
        "ping"
    } else if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET {
        "websocket"
    } else if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MANIFEST {
        "web_manifest"
    } else if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_CSP_VIOLATION_REPORT {
        "csp_report"
    } else {
        "other"
    }
}

/// Checks every request a tab makes and answers blocked ones with an empty 403 before they hit the network.
pub fn install_adblock(
    webview: &WebView,
    engine: SharedEngine,
    store: Arc<Mutex<Store>>,
    pending_main_url: Rc<RefCell<String>>,
    blocked: Rc<Cell<u32>>,
    on_blocked: impl Fn() + 'static,
) -> windows::core::Result<()> {
    unsafe {
        let core = webview.webview();
        let env = webview.environment();
        let all = HSTRING::from("*");
        // The newer API also sees requests from iframes and workers.
        match core.cast::<ICoreWebView2_22>() {
            Ok(core22) => core22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                &all,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?,
            Err(_) => core.AddWebResourceRequestedFilter(&all, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?,
        }

        let mut token = 0i64;
        core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
                let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };

                let request = args.Request()?;
                let mut uri = PWSTR::null();
                request.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                if !(uri.starts_with("http://") || uri.starts_with("https://")) || uri.starts_with(INTERNAL_PREFIX) {
                    return Ok(());
                }

                let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut context)?;
                let is_main = *pending_main_url.borrow() == uri;
                let kind = request_type(context, is_main);
                // Never block a page the user is navigating to.
                if kind == "document" {
                    return Ok(());
                }

                let mut source = PWSTR::null();
                sender.Source(&mut source)?;
                let mut source = take_pwstr(source);
                if !source.starts_with("http") {
                    source = uri.clone();
                }

                let active = store.lock().map(|s| s.adblock_active_for(&source)).unwrap_or(false);
                if !active {
                    return Ok(());
                }
                let block = match engine.read() {
                    Ok(guard) => match guard.as_ref() {
                        Some(engine) => filters::should_block(engine, &uri, &source, kind),
                        None => false,
                    },
                    Err(_) => false,
                };
                if block {
                    let response = env.CreateWebResourceResponse(
                        None::<&windows::Win32::System::Com::IStream>,
                        403,
                        &HSTRING::from("Blocked"),
                        &HSTRING::new(),
                    )?;
                    args.SetResponse(&response)?;
                    blocked.set(blocked.get() + 1);
                    on_blocked();
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

pub fn go_back(webview: &WebView) {
    unsafe {
        let _ = webview.webview().GoBack();
    }
}

pub fn go_forward(webview: &WebView) {
    unsafe {
        let _ = webview.webview().GoForward();
    }
}

pub fn stop(webview: &WebView) {
    unsafe {
        let _ = webview.webview().Stop();
    }
}

/// (can go back, can go forward)
pub fn history_state(webview: &WebView) -> (bool, bool) {
    unsafe {
        let core = webview.webview();
        let mut back = BOOL::default();
        let mut forward = BOOL::default();
        let _ = core.CanGoBack(&mut back);
        let _ = core.CanGoForward(&mut forward);
        (back.as_bool(), forward.as_bool())
    }
}

fn extension_folders(dir: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.join("manifest.json").is_file())
                .collect()
        })
        .unwrap_or_default();
    folders.sort();
    folders
}

fn folder_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn display_name(ext: &ICoreWebView2BrowserExtension, folder: &Path) -> String {
    unsafe {
        let mut name = PWSTR::null();
        if ext.Name(&mut name).is_ok() {
            let name = take_pwstr(name);
            if !name.is_empty() && !name.starts_with("__MSG_") {
                return name;
            }
        }
    }
    webstore::manifest_name(folder).unwrap_or_else(|| folder_name(folder))
}

fn ext_id(ext: &ICoreWebView2BrowserExtension) -> String {
    unsafe {
        let mut id = PWSTR::null();
        if ext.Id(&mut id).is_ok() {
            return take_pwstr(id);
        }
    }
    String::new()
}

fn ext_enabled(ext: &ICoreWebView2BrowserExtension) -> bool {
    unsafe {
        let mut on = BOOL::default();
        ext.IsEnabled(&mut on).is_ok() && on.as_bool()
    }
}

/// folder path -> WebView2 extension id, remembered between runs.
fn load_map(path: &Path) -> HashMap<String, String> {
    fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_map(path: &Path, map: &HashMap<String, String>) {
    if let Ok(text) = serde_json::to_string_pretty(map) {
        let _ = fs::write(path, text);
    }
}

/// Creates or updates the status entry for one extension folder.
pub fn set_status(
    status: &Arc<Mutex<Vec<ExtensionInfo>>>,
    folder: &str,
    update: impl FnOnce(&mut ExtensionInfo),
) {
    if let Ok(mut list) = status.lock() {
        let index = match list.iter().position(|e| e.folder == folder) {
            Some(i) => i,
            None => {
                list.push(ExtensionInfo {
                    folder: folder.to_string(),
                    name: folder.to_string(),
                    status: String::new(),
                    id: String::new(),
                    enabled: true,
                });
                list.len() - 1
            }
        };
        update(&mut list[index]);
    }
}

fn profile(webview: &WebView) -> windows::core::Result<ICoreWebView2Profile7> {
    unsafe { webview.webview().cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile7>() }
}

// Extensions are installed one at a time: WebView2 can crash when many are added at once, and
// loading them in turn tells us exactly which one caused a crash.
type Job = Box<dyn FnOnce(Box<dyn FnOnce()>)>;
thread_local! {
    static QUEUE: RefCell<VecDeque<Job>> = RefCell::new(VecDeque::new());
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

fn enqueue(job: Job) {
    QUEUE.with(|q| q.borrow_mut().push_back(job));
    pump();
}

fn pump() {
    if BUSY.with(|b| b.get()) {
        return;
    }
    let Some(job) = QUEUE.with(|q| q.borrow_mut().pop_front()) else { return };
    BUSY.with(|b| b.set(true));
    job(Box::new(|| {
        BUSY.with(|b| b.set(false));
        pump();
    }));
}

/// Marker files next to an extension's folder: "<folder>.loading" while it's being installed,
/// renamed to "<folder>.crashed" at the next start if the browser crashed during the install.
fn marker(folder: &Path, kind: &str) -> PathBuf {
    let mut name = folder.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".{kind}"));
    folder.with_file_name(name)
}

pub const CRASHED: &str = "Crashed: this extension crashed the browser, so Oxide turned it off";

/// Extensions belong to a WebView2 profile, and each container has its own profile: install the
/// browser's extensions into a container's profile (once per run; already-installed ones are skipped by WebView2).
pub fn mirror_extensions(webview: &WebView, profile_name: &str, folders: Vec<PathBuf>) {
    thread_local!(static DONE: RefCell<HashSet<String>> = RefCell::new(HashSet::new()));
    if folders.is_empty() || !DONE.with(|d| d.borrow_mut().insert(profile_name.to_string())) {
        return;
    }
    let Ok(profile) = profile(webview) else { return };
    for folder in folders {
        let profile = profile.clone();
        enqueue(Box::new(move |done| {
            let done = Rc::new(RefCell::new(Some(done)));
            let done_cb = done.clone();
            let result = unsafe {
                profile.AddBrowserExtension(
                    &HSTRING::from(folder.as_path()),
                    &ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |_, _| {
                        if let Some(d) = done_cb.borrow_mut().take() {
                            d();
                        }
                        Ok(())
                    })),
                )
            };
            if result.is_err() {
                if let Some(d) = done.borrow_mut().take() {
                    d();
                }
            }
        }));
    }
}

/// Installs the unpacked extension in `folder` into the browser profile. Works while the browser runs.
pub fn add_extension(
    webview: &WebView,
    folder: PathBuf,
    status: Arc<Mutex<Vec<ExtensionInfo>>>,
    map_path: PathBuf,
    on_done: impl FnOnce() + 'static,
) {
    add_extension_to(profile(webview), folder, status, map_path, on_done);
}

fn add_extension_to(
    profile: windows::core::Result<ICoreWebView2Profile7>,
    folder: PathBuf,
    status: Arc<Mutex<Vec<ExtensionInfo>>>,
    map_path: PathBuf,
    on_done: impl FnOnce() + 'static,
) {
    let short = folder_name(&folder);
    set_status(&status, &short, |e| e.status = "Installing…".into());
    enqueue(Box::new(move |done| {
        let fail = |status: &Arc<Mutex<Vec<ExtensionInfo>>>, msg: String| set_status(status, &short, |s| s.status = msg);
        let profile = match profile {
            Ok(p) => p,
            Err(e) => {
                fail(&status, format!("Error: {}", e.message()));
                on_done();
                done();
                return;
            }
        };
        let loading = marker(&folder, "loading");
        let _ = fs::write(&loading, b"");
        let status_cb = status.clone();
        let folder_cb = folder.clone();
        let short_cb = short.clone();
        let loading_cb = loading.clone();
        // done() must run exactly once, from the callback or right here if the call fails.
        let done = Rc::new(RefCell::new(Some(done)));
        let done_cb = done.clone();
        let on_done = Rc::new(RefCell::new(Some(on_done)));
        let on_done_cb = on_done.clone();
        let result = unsafe {
            profile.AddBrowserExtension(
                &HSTRING::from(folder.as_path()),
                &ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |result, ext| {
                    let _ = fs::remove_file(&loading_cb);
                    match (result, ext) {
                        (Ok(()), Some(ext)) => {
                            let id = ext_id(&ext);
                            let name = display_name(&ext, &folder_cb);
                            let enabled = ext_enabled(&ext);
                            set_status(&status_cb, &short_cb, |e| {
                                e.name = name;
                                e.id = id.clone();
                                e.enabled = enabled;
                                e.status = "Loaded".into();
                            });
                            let mut map = load_map(&map_path);
                            map.insert(folder_cb.to_string_lossy().into_owned(), id);
                            save_map(&map_path, &map);
                        }
                        (Err(e), _) => set_status(&status_cb, &short_cb, |s| s.status = format!("Error: {}", e.message())),
                        _ => set_status(&status_cb, &short_cb, |s| s.status = "Error: not loaded".into()),
                    }
                    if let Some(f) = on_done_cb.borrow_mut().take() {
                        f();
                    }
                    if let Some(d) = done_cb.borrow_mut().take() {
                        d();
                    }
                    Ok(())
                })),
            )
        };
        if let Err(e) = result {
            let _ = fs::remove_file(&loading);
            fail(&status, format!("Error: {}", e.message()));
            if let Some(f) = on_done.borrow_mut().take() {
                f();
            }
            if let Some(d) = done.borrow_mut().take() {
                d();
            }
        }
    }));
}

/// A built-in extension (WideGlide): makes sure exactly one copy, the one from `folder`, is installed, and
/// switched on or off as `enabled` says (off disables it; it stays installed with its settings). If it isn't
/// installed yet it's loaded from `folder`; copies loaded from older version folders (remembered in
/// `map_path`) and stray copies with the same name are removed afterwards, and `on_removed` gets each old
/// folder so it can be deleted. Problems go to `log`; nothing here stops the browser from starting.
#[allow(clippy::too_many_arguments)]
pub fn sync_builtin(
    webview: &WebView,
    name: &'static str,
    folder: PathBuf,
    enabled: bool,
    map_path: PathBuf,
    user_map_path: PathBuf,
    log: Rc<dyn Fn(String)>,
    on_removed: Rc<dyn Fn(PathBuf)>,
) {
    let profile = match profile(webview) {
        Ok(p) => p,
        Err(e) => return (*log)(format!("{name}: no browser profile for extensions: {}", e.message())),
    };
    enqueue(Box::new(move |done| {
        // done() must run exactly once.
        let done: Rc<RefCell<Option<Box<dyn FnOnce()>>>> = Rc::new(RefCell::new(Some(done)));
        let finish: Rc<dyn Fn()> = {
            let done = done.clone();
            Rc::new(move || {
                if let Some(d) = done.borrow_mut().take() {
                    d();
                }
            })
        };
        let profile_cb = profile.clone();
        let (log_cb, removed_cb, finish_cb) = (log.clone(), on_removed.clone(), finish.clone());
        let listed = unsafe {
            profile.GetBrowserExtensions(&ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(
                move |result, list| {
                    builtin_listed(
                        result, list, profile_cb, name, folder, enabled, map_path, user_map_path, log_cb, removed_cb, finish_cb,
                    );
                    Ok(())
                },
            )))
        };
        if let Err(e) = listed {
            (*log)(format!("{name}: could not list extensions: {}", e.message()));
            (*finish)();
        }
    }));
}

/// The second half of sync_builtin, once WebView2 has listed the installed extensions.
#[allow(clippy::too_many_arguments)]
fn builtin_listed(
    result: windows::core::Result<()>,
    list: Option<ICoreWebView2BrowserExtensionList>,
    profile: ICoreWebView2Profile7,
    name: &'static str,
    folder: PathBuf,
    enabled: bool,
    map_path: PathBuf,
    user_map_path: PathBuf,
    log: Rc<dyn Fn(String)>,
    on_removed: Rc<dyn Fn(PathBuf)>,
    finish: Rc<dyn Fn()>,
) {
    if let Err(e) = result {
        (*log)(format!("{name}: could not list extensions: {}", e.message()));
        return (*finish)();
    }
    let key = folder.to_string_lossy().into_owned();
    let map = load_map(&map_path);
    let user_ids: HashSet<String> = load_map(&user_map_path).into_values().collect();
    let current_id = map.get(&key).cloned();
    let ours: HashMap<String, String> = map.iter().map(|(f, id)| (id.clone(), f.clone())).collect();
    let mut current: Option<ICoreWebView2BrowserExtension> = None;
    let mut old: Vec<(ICoreWebView2BrowserExtension, Option<PathBuf>)> = Vec::new();
    if let Some(list) = list {
        let mut count = 0u32;
        let _ = unsafe { list.Count(&mut count) };
        for i in 0..count {
            let Ok(ext) = (unsafe { list.GetValueAtIndex(i) }) else { continue };
            let id = ext_id(&ext);
            if current.is_none() && Some(&id) == current_id.as_ref() {
                current = Some(ext);
            } else if let Some(f) = ours.get(&id) {
                old.push((ext, Some(PathBuf::from(f))));
            } else if !user_ids.contains(&id) && raw_name(&ext) == name {
                // A copy that isn't ours and wasn't installed by the user: a leftover.
                old.push((ext, None));
            }
        }
    }
    match current {
        Some(ext) => {
            if ext_enabled(&ext) != enabled {
                set_enabled(&ext, enabled, name, log.clone());
            }
            (*log)(format!("{name}: loaded {key} ({}, {})", ext_id(&ext), if enabled { "on" } else { "off" }));
            remove_builtin_copies(old, name, map_path, log, on_removed);
            (*finish)();
        }
        None => add_builtin(profile, name, folder, key, map, map_path, enabled, old, log, on_removed, finish, true),
    }
}

/// Loads a built-in extension's folder. With a "key" in its manifest every version has the same id, so an
/// older copy with that id is updated in place (its settings stay): only its old folder is let go. If WebView2
/// refuses the folder while an older copy is loaded, the older copies are removed and it's tried once more.
#[allow(clippy::too_many_arguments)]
fn add_builtin(
    profile: ICoreWebView2Profile7,
    name: &'static str,
    folder: PathBuf,
    key: String,
    mut map: HashMap<String, String>,
    map_path: PathBuf,
    enabled: bool,
    old: Vec<(ICoreWebView2BrowserExtension, Option<PathBuf>)>,
    log: Rc<dyn Fn(String)>,
    on_removed: Rc<dyn Fn(PathBuf)>,
    finish: Rc<dyn Fn()>,
    retry: bool,
) {
    let (log2, finish2, key2, map_path2, profile2, folder2) =
        (log.clone(), finish.clone(), key.clone(), map_path.clone(), profile.clone(), folder.clone());
    let added = unsafe {
        profile.AddBrowserExtension(
            &HSTRING::from(folder.as_path()),
            &ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |res, ext| {
                match (res, ext) {
                    (Ok(()), Some(ext)) => {
                        let id = ext_id(&ext);
                        // Copies with the same id were just replaced by this one: forget their folders.
                        let (same, others): (Vec<_>, Vec<_>) = old.into_iter().partition(|(e, _)| ext_id(e) == id);
                        map.retain(|f, v| *v != id || *f == key2);
                        map.insert(key2.clone(), id.clone());
                        save_map(&map_path2, &map);
                        for (_, f) in same {
                            if let Some(f) = f.filter(|f| *f != folder2) {
                                (*on_removed)(f);
                            }
                            (*log2)(format!("{name}: updated in place ({id})"));
                        }
                        if !enabled {
                            set_enabled(&ext, false, name, log2.clone());
                        }
                        (*log2)(format!("{name}: installed {key2} ({id}, {})", if enabled { "on" } else { "off" }));
                        remove_builtin_copies(others, name, map_path2, log2.clone(), on_removed);
                        (*finish2)();
                    }
                    (res, _) => {
                        let why = res.err().map(|e| e.message().to_string()).unwrap_or_default();
                        if retry && !old.is_empty() {
                            (*log2)(format!("{name}: could not load {key2} next to the old copy ({why}); removing the old copy first"));
                            // Remove the old copies, then try once more when the last one is gone.
                            let left = Rc::new(Cell::new(old.len()));
                            let map_path3 = map_path2.clone();
                            for (e, f) in old {
                                let (left_cb, log3, on_removed3, map_path3, profile3, folder3, key3, finish3) = (
                                    left.clone(), log2.clone(), on_removed.clone(), map_path3.clone(), profile2.clone(),
                                    folder2.clone(), key2.clone(), finish2.clone(),
                                );
                                let rid = ext_id(&e);
                                let r = {
                                    e.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(move |_| {
                                        let mut m = load_map(&map_path3);
                                        m.retain(|_, v| *v != rid);
                                        save_map(&map_path3, &m);
                                        if let Some(f) = f.filter(|f| *f != folder3) {
                                            (*on_removed3)(f);
                                        }
                                        left_cb.set(left_cb.get() - 1);
                                        if left_cb.get() == 0 {
                                            let m = load_map(&map_path3);
                                            add_builtin(profile3.clone(), name, folder3.clone(), key3.clone(), m, map_path3.clone(), enabled, Vec::new(),
                                                log3.clone(), on_removed3.clone(), finish3.clone(), false);
                                        }
                                        Ok(())
                                    })))
                                };
                                if r.is_err() {
                                    left.set(left.get() - 1);
                                }
                            }
                        } else {
                            (*log2)(format!("{name}: could not load {key2}: {why}"));
                            (*finish2)();
                        }
                    }
                }
                Ok(())
            })),
        )
    };
    if let Err(e) = added {
        (*log)(format!("{name}: could not load {key}: {}", e.message()));
        (*finish)();
    }
}

/// Removes old copies of a built-in extension, forgets them, and hands their folders to `on_removed`.
fn remove_builtin_copies(
    old: Vec<(ICoreWebView2BrowserExtension, Option<PathBuf>)>,
    name: &'static str,
    map_path: PathBuf,
    log: Rc<dyn Fn(String)>,
    on_removed: Rc<dyn Fn(PathBuf)>,
) {
    for (ext, folder) in old {
        let (log2, on_removed, map_path) = (log.clone(), on_removed.clone(), map_path.clone());
        let id = ext_id(&ext);
        let r = unsafe {
            ext.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(move |res| {
                match res {
                    Ok(()) => {
                        let mut map = load_map(&map_path);
                        map.retain(|_, v| *v != id);
                        save_map(&map_path, &map);
                        if let Some(f) = folder {
                            (*on_removed)(f);
                        }
                        (*log2)(format!("{name}: removed an old copy ({id})"));
                    }
                    Err(e) => (*log2)(format!("{name}: could not remove an old copy: {}", e.message())),
                }
                Ok(())
            })))
        };
        if let Err(e) = r {
            (*log)(format!("{name}: could not remove an old copy: {}", e.message()));
        }
    }
}

/// An extension's name as WebView2 reports it.
fn raw_name(ext: &ICoreWebView2BrowserExtension) -> String {
    unsafe {
        let mut name = PWSTR::null();
        if ext.Name(&mut name).is_ok() {
            return take_pwstr(name);
        }
    }
    String::new()
}

fn set_enabled(ext: &ICoreWebView2BrowserExtension, on: bool, name: &'static str, log: Rc<dyn Fn(String)>) {
    let log2 = log.clone();
    let r = unsafe {
        ext.Enable(
            on,
            &BrowserExtensionEnableCompletedHandler::create(Box::new(move |res| {
                if let Err(e) = res {
                    (*log2)(format!("{name}: could not switch it {}: {}", if on { "on" } else { "off" }, e.message()));
                }
                Ok(())
            })),
        )
    };
    if let Err(e) = r {
        (*log)(format!("{name}: could not switch it {}: {}", if on { "on" } else { "off" }, e.message()));
    }
}

/// Lets a crashed extension be loaded again.
pub fn retry_extension(
    webview: &WebView,
    folder: PathBuf,
    status: Arc<Mutex<Vec<ExtensionInfo>>>,
    map_path: PathBuf,
    on_done: impl FnOnce() + 'static,
) {
    let _ = fs::remove_file(marker(&folder, "crashed"));
    add_extension(webview, folder, status, map_path, on_done);
}

/// Runs `action` on the installed extension with this id, if there is one.
fn with_installed(
    webview: &WebView,
    id: String,
    action: impl FnOnce(Option<ICoreWebView2BrowserExtension>) + 'static,
) -> windows::core::Result<()> {
    let profile = profile(webview)?;
    unsafe {
        profile.GetBrowserExtensions(&ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(
            move |result, list| {
                let mut found = None;
                if let (Ok(()), Some(list)) = (result, list) {
                    let mut count = 0u32;
                    let _ = list.Count(&mut count);
                    for i in 0..count {
                        if let Ok(ext) = list.GetValueAtIndex(i) {
                            if ext_id(&ext) == id {
                                found = Some(ext);
                                break;
                            }
                        }
                    }
                }
                action(found);
                Ok(())
            },
        )))
    }
}

/// Uninstalls the extension and deletes its folder.
pub fn remove_extension(
    webview: &WebView,
    folder: PathBuf,
    status: Arc<Mutex<Vec<ExtensionInfo>>>,
    map_path: PathBuf,
    on_done: impl FnOnce() + 'static,
) {
    let key = folder.to_string_lossy().into_owned();
    let short = folder_name(&folder);
    let id = load_map(&map_path).get(&key).cloned().unwrap_or_default();
    set_status(&status, &short, |e| e.status = "Removing…".into());

    let finish = {
        let status = status.clone();
        let short = short.clone();
        move || {
            let _ = fs::remove_file(marker(&folder, "crashed"));
            let _ = fs::remove_file(marker(&folder, "loading"));
            let _ = fs::remove_dir_all(&folder);
            let mut map = load_map(&map_path);
            map.remove(&key);
            save_map(&map_path, &map);
            if let Ok(mut list) = status.lock() {
                list.retain(|e| e.folder != short);
            }
            on_done();
        }
    };
    let finish = Rc::new(RefCell::new(Some(finish)));
    let finish_cb = finish.clone();
    let result = with_installed(webview, id, move |ext| {
        let run = move || {
            if let Some(f) = finish_cb.borrow_mut().take() {
                f();
            }
        };
        match ext {
            Some(ext) => unsafe {
                let run = Rc::new(RefCell::new(Some(run)));
                let run_cb = run.clone();
                let removed = ext.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(move |_| {
                    if let Some(r) = run_cb.borrow_mut().take() {
                        r();
                    }
                    Ok(())
                })));
                if removed.is_err() {
                    if let Some(r) = run.borrow_mut().take() {
                        r();
                    }
                }
            },
            None => run(),
        }
    });
    if result.is_err() {
        if let Some(f) = finish.borrow_mut().take() {
            f();
        }
    }
}

/// Switches an installed extension on or off.
pub fn set_extension_enabled(
    webview: &WebView,
    folder_short: String,
    id: String,
    on: bool,
    status: Arc<Mutex<Vec<ExtensionInfo>>>,
    on_done: impl FnOnce() + 'static,
) {
    let _ = with_installed(webview, id, move |ext| {
        if let Some(ext) = ext {
            unsafe {
                let _ = ext.Enable(
                    on,
                    &BrowserExtensionEnableCompletedHandler::create(Box::new(move |result| {
                        if result.is_ok() {
                            set_status(&status, &folder_short, |e| e.enabled = on);
                        }
                        on_done();
                        Ok(())
                    })),
                );
            }
        }
    });
}

/// At startup: makes the installed extensions match the folders in `ext_dir`. New folders are
/// installed, extensions whose folder was deleted are removed. Installed extensions keep their settings.
/// An extension that crashed the browser while being installed is turned off.
pub fn sync_extensions(
    webview: &WebView,
    ext_dir: PathBuf,
    map_path: PathBuf,
    status: Arc<Mutex<Vec<ExtensionInfo>>>,
    on_change: impl Fn() + Clone + 'static,
) -> windows::core::Result<()> {
    let folders = extension_folders(&ext_dir);
    let saved = load_map(&map_path);
    // A ".loading" marker left over means the browser died while installing that extension.
    for folder in &folders {
        let loading = marker(folder, "loading");
        if loading.exists() {
            let _ = fs::rename(&loading, marker(folder, "crashed"));
        }
    }
    if let Ok(mut list) = status.lock() {
        *list = folders
            .iter()
            .map(|f| ExtensionInfo {
                folder: folder_name(f),
                name: webstore::manifest_name(f).unwrap_or_else(|| folder_name(f)),
                status: match webstore::unsupported_reason(f) {
                    Some(reason) => format!("Not supported: {reason}"),
                    None if marker(f, "crashed").exists() => CRASHED.into(),
                    None => "Loading…".into(),
                },
                id: String::new(),
                enabled: true,
            })
            .collect();
    }

    let profile = profile(webview)?;
    let profile_for_add = profile.clone();
    unsafe {
        profile.GetBrowserExtensions(&ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(
            move |result, list| {
                result?;
                let mut installed: HashMap<String, ICoreWebView2BrowserExtension> = HashMap::new();
                if let Some(list) = list {
                    let mut count = 0u32;
                    list.Count(&mut count)?;
                    for i in 0..count {
                        let ext = list.GetValueAtIndex(i)?;
                        installed.insert(ext_id(&ext), ext);
                    }
                }

                // Keep only extensions whose folder still exists and didn't crash.
                let skip = |f: &PathBuf| marker(f, "crashed").exists() || webstore::unsupported_reason(f).is_some();
                let wanted: HashSet<String> = folders
                    .iter()
                    .filter(|f| !skip(f))
                    .filter_map(|f| saved.get(&f.to_string_lossy().into_owned()).cloned())
                    .collect();
                for (id, ext) in &installed {
                    // Built-in extensions (WideGlide) are looked after by sync_builtin, not by the folder list.
                    if !wanted.contains(id) && raw_name(ext) != crate::builtin::WIDEGLIDE_NAME {
                        let _ = ext.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(|_| Ok(()))));
                    }
                }

                let mut map = HashMap::new();
                let mut to_add = Vec::new();
                for folder in &folders {
                    if skip(folder) {
                        continue;
                    }
                    let key = folder.to_string_lossy().into_owned();
                    let short = folder_name(folder);
                    match saved.get(&key).and_then(|id| installed.get(id)) {
                        Some(ext) => {
                            let (id, name, enabled) = (ext_id(ext), display_name(ext, folder), ext_enabled(ext));
                            set_status(&status, &short, |e| {
                                e.id = id.clone();
                                e.name = name;
                                e.enabled = enabled;
                                e.status = "Loaded".into();
                            });
                            map.insert(key, id);
                        }
                        None => to_add.push(folder.clone()),
                    }
                }
                save_map(&map_path, &map);
                for folder in to_add {
                    let on_change = on_change.clone();
                    add_extension_to(Ok(profile_for_add.clone()), folder, status.clone(), map_path.clone(), move || on_change());
                }
                on_change();
                Ok(())
            },
        )))?;
    }
    Ok(())
}

/// Calls `on_crash` if WebView2's browser process dies (every tab goes blank when that happens).
pub fn on_browser_crash(webview: &WebView, on_crash: impl Fn() + 'static) {
    unsafe {
        let mut token = 0i64;
        let _ = webview.webview().add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    if args.ProcessFailedKind(&mut kind).is_ok() && kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                        on_crash();
                    }
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

/// Adds a script that runs at the start of every page this tab loads from now on.
pub fn add_document_script(webview: &WebView, js: &str) {
    unsafe {
        let _ = webview.webview().AddScriptToExecuteOnDocumentCreated(
            &HSTRING::from(js),
            &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
        );
    }
}

/// Calls `on_change(true)` when the page enters fullscreen (a video's fullscreen button) and `false` when it leaves.
pub fn on_fullscreen_change(webview: &WebView, on_change: impl Fn(bool) + 'static) {
    unsafe {
        let mut token = 0i64;
        let _ = webview.webview().add_ContainsFullScreenElementChanged(
            &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |sender, _| {
                if let Some(core) = sender {
                    let mut full = BOOL::default();
                    if core.ContainsFullScreenElement(&mut full).is_ok() {
                        on_change(full.as_bool());
                    }
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

/// Puts a web view above its sibling web views (used so the address-bar suggestions can overlap the page).
/// Starts Windows' file drag for one file, from a web view where the mouse button is down. Returns when it's
/// dropped (or cancelled). Explorer copies or moves it, like dragging the file out of a folder.
pub fn drag_file_out(webview: &WebView, path: &str) {
    use windows::Win32::System::Com::{IBindCtx, IDataObject};
    use windows::Win32::System::Ole::{IDropSource, OleInitialize, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
    use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName, SHDoDragDrop, BHID_DataObject};
    unsafe {
        let _ = OleInitialize(None); // already done on this thread normally; harmless if so
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(path), None::<&IBindCtx>) else { return };
        let Ok(data) = item.BindToHandler::<_, IDataObject>(None::<&IBindCtx>, &BHID_DataObject) else { return };
        let _ = SHDoDragDrop(
            Some(webview.hwnd()),
            &data,
            None::<&IDropSource>,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
        );
    }
}

pub fn bring_to_front(webview: &WebView) {
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
    unsafe {
        let _ = SetWindowPos(webview.hwnd(), Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// Is this tab playing sound (music, a video)? Such tabs are never put to sleep.
pub fn is_playing_audio(webview: &WebView) -> bool {
    unsafe {
        let Ok(core8) = webview.webview().cast::<ICoreWebView2_8>() else { return false };
        let mut playing = BOOL::default();
        core8.IsDocumentPlayingAudio(&mut playing).is_ok() && playing.as_bool()
    }
}

/// Puts a hidden tab to sleep: its scripts and timers stop and WebView2 frees what memory it can.
/// It wakes up by itself when shown again.
pub fn sleep_tab(webview: &WebView) {
    unsafe {
        if let Ok(core3) = webview.webview().cast::<ICoreWebView2_3>() {
            let _ = core3.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))));
        }
    }
}

pub fn wake_tab(webview: &WebView) {
    unsafe {
        if let Ok(core3) = webview.webview().cast::<ICoreWebView2_3>() {
            let _ = core3.Resume();
        }
    }
}

/// Asks WebView2 to keep a background tab's memory use low (or back to normal when it's shown).
pub fn set_low_memory(webview: &WebView, low: bool) {
    let _ = webview.set_memory_usage_level(if low { wry::MemoryUsageLevel::Low } else { wry::MemoryUsageLevel::Normal });
}

/// Asks WebView2 which of its processes is which (GPU, renderer…) and which pages each renderer draws.
/// `tabs` is (address, title) of every open tab; the answer is written to `out`.
pub fn refresh_process_labels(
    webview: &WebView,
    tabs: Vec<(u32, String, String)>,
    extensions: Vec<(String, String)>,
    out: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<u32, crate::memory::ProcessLabel>>>,
) {
    fn kind_name(kind: COREWEBVIEW2_PROCESS_KIND) -> &'static str {
        match kind {
            COREWEBVIEW2_PROCESS_KIND_BROWSER => "Browser engine",
            COREWEBVIEW2_PROCESS_KIND_RENDERER => "Pages",
            COREWEBVIEW2_PROCESS_KIND_GPU => "GPU process",
            COREWEBVIEW2_PROCESS_KIND_UTILITY => "Utility",
            COREWEBVIEW2_PROCESS_KIND_SANDBOX_HELPER => "Sandbox helper",
            _ => "Plugin",
        }
    }
    unsafe {
        let env = webview.environment();
        let Ok(env13) = env.cast::<ICoreWebView2Environment13>() else {
            // Older runtime: kinds only.
            if let Ok(env8) = env.cast::<ICoreWebView2Environment8>() {
                if let Ok(list) = env8.GetProcessInfos() {
                    let mut count = 0u32;
                    let _ = list.Count(&mut count);
                    let mut map = std::collections::HashMap::new();
                    for i in 0..count {
                        let Ok(info) = list.GetValueAtIndex(i) else { continue };
                        let (mut pid, mut kind) = (0i32, COREWEBVIEW2_PROCESS_KIND::default());
                        let _ = info.ProcessId(&mut pid);
                        let _ = info.Kind(&mut kind);
                        map.insert(pid as u32, crate::memory::ProcessLabel { kind: kind_name(kind).into(), ..Default::default() });
                    }
                    *out.lock().unwrap() = map;
                }
            }
            return;
        };
        let _ = env13.GetProcessExtendedInfos(&GetProcessExtendedInfosCompletedHandler::create(Box::new(
            move |_, list| {
                let Some(list) = list else { return Ok(()) };
                let mut count = 0u32;
                let _ = list.Count(&mut count);
                let mut map = std::collections::HashMap::new();
                for i in 0..count {
                    let Ok(ext) = list.GetValueAtIndex(i) else { continue };
                    let Ok(info) = ext.ProcessInfo() else { continue };
                    let (mut pid, mut kind) = (0i32, COREWEBVIEW2_PROCESS_KIND::default());
                    let _ = info.ProcessId(&mut pid);
                    let _ = info.Kind(&mut kind);
                    let mut pages = Vec::new();
                    let mut tab_ids = Vec::new();
                    let mut ext_names = Vec::new();
                    if let Ok(frames) = ext.AssociatedFrameInfos() {
                        if let Ok(iter) = frames.GetIterator() {
                            let mut has = BOOL::default();
                            let _ = iter.HasCurrent(&mut has);
                            while has.as_bool() {
                                if let Ok(frame) = iter.GetCurrent() {
                                    let main = frame
                                        .cast::<ICoreWebView2FrameInfo2>()
                                        .map(|f2| {
                                            let mut k = COREWEBVIEW2_FRAME_KIND::default();
                                            let _ = f2.FrameKind(&mut k);
                                            k == COREWEBVIEW2_FRAME_KIND_MAIN_FRAME
                                        })
                                        .unwrap_or(true);
                                    if main {
                                        let mut source = PWSTR::null();
                                        let _ = frame.Source(&mut source);
                                        let source = take_pwstr(source);
                                        // An extension's background page or service worker.
                                        if let Some(rest) = source
                                            .strip_prefix("chrome-extension://")
                                            .or_else(|| source.strip_prefix("extension://"))
                                        {
                                            let ext_id = rest.split('/').next().unwrap_or("");
                                            let name = extensions
                                                .iter()
                                                .find(|(id, _)| id == ext_id)
                                                .map(|(_, n)| n.clone())
                                                .unwrap_or_else(|| ext_id.to_string());
                                            if !ext_names.contains(&name) {
                                                ext_names.push(name);
                                            }
                                            let _ = iter.MoveNext(&mut has);
                                            continue;
                                        }
                                        let same = |url: &str| url.trim_end_matches('/') == source.trim_end_matches('/');
                                        for (id, url, _) in &tabs {
                                            if same(url) && !tab_ids.contains(id) {
                                                tab_ids.push(*id);
                                            }
                                        }
                                        let label = tabs
                                            .iter()
                                            .find(|(_, url, _)| same(url))
                                            .map(|(_, _, title)| title.clone())
                                            .filter(|t| !t.is_empty())
                                            .unwrap_or_else(|| {
                                                url::Url::parse(&source)
                                                    .ok()
                                                    .and_then(|u| u.host_str().map(str::to_string))
                                                    .unwrap_or(source.clone())
                                            });
                                        let label = if source.ends_with("oxide.localhost/toolbar") { "Tab strip and toolbar".to_string() } else { label };
                                        if !label.is_empty() && label != "oxide.localhost" && !pages.contains(&label) {
                                            pages.push(label);
                                        }
                                    }
                                }
                                let _ = iter.MoveNext(&mut has);
                            }
                        }
                    }
                    map.insert(
                        pid as u32,
                        crate::memory::ProcessLabel { kind: kind_name(kind).into(), pages, tab_ids, extensions: ext_names },
                    );
                }
                *out.lock().unwrap() = map;
                Ok(())
            },
        )));
    }
}

use crate::DownloadEvent;

thread_local! {
    /// Downloads still running, by id: held so they keep reporting after their tab closes.
    static LIVE_DOWNLOADS: RefCell<std::collections::HashMap<u64, ICoreWebView2DownloadOperation>> = RefCell::new(Default::default());
}

/// Tracks this tab's downloads with live progress (wry only reports start and finish). WebView2's own
/// download pop-up is hidden; Oxide shows its own indicator and panel instead.
pub fn watch_downloads(webview: &WebView, report: impl Fn(DownloadEvent) + Clone + 'static) -> windows::core::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    // Download ids are saved with the download list, so they must not start over at 1 each time Oxide starts
    // (the panel would mix a new download up with an old one). They start from the time instead.
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    if NEXT_ID.load(Ordering::Relaxed) == 0 {
        let start = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_millis() as u64);
        let _ = NEXT_ID.compare_exchange(0, start, Ordering::Relaxed, Ordering::Relaxed);
    }
    unsafe {
        let core4 = webview.webview().cast::<ICoreWebView2_4>()?;
        let mut token = 0i64;
        core4.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let op = args.DownloadOperation()?;
                let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
                // Keep the download alive until it ends, even if the tab that started it closes
                // (download links that open a new tab); otherwise its "finished" event can be lost.
                LIVE_DOWNLOADS.with(|l| l.borrow_mut().insert(id, op.clone()));
                let mut uri = PWSTR::null();
                op.Uri(&mut uri)?;
                let mut path = PWSTR::null();
                args.ResultFilePath(&mut path)?;
                let mut total = 0i64;
                let _ = op.TotalBytesToReceive(&mut total);
                args.SetHandled(true)?;
                report(DownloadEvent::Started { id, url: take_pwstr(uri), path: take_pwstr(path), total: total.max(0) as u64 });

                // Progress, at most about 8 times a second.
                let r = report.clone();
                let last = std::cell::Cell::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
                let mut t1 = 0i64;
                op.add_BytesReceivedChanged(
                    &BytesReceivedChangedEventHandler::create(Box::new(move |op, _| {
                        let Some(op) = op else { return Ok(()) };
                        if last.get().elapsed() < std::time::Duration::from_millis(120) {
                            return Ok(());
                        }
                        last.set(std::time::Instant::now());
                        let (mut received, mut total) = (0i64, 0i64);
                        op.BytesReceived(&mut received)?;
                        let _ = op.TotalBytesToReceive(&mut total);
                        r(DownloadEvent::Progress { id, received: received.max(0) as u64, total: total.max(0) as u64 });
                        Ok(())
                    })),
                    &mut t1,
                )?;
                let r = report.clone();
                let mut t2 = 0i64;
                op.add_StateChanged(
                    &StateChangedEventHandler::create(Box::new(move |op, _| {
                        let Some(op) = op else { return Ok(()) };
                        let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
                        op.State(&mut state)?;
                        if state == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS {
                            return Ok(());
                        }
                        // The file's final location; if that can't be read, finish anyway with the one
                        // known from the start (an error here used to leave the panel stuck at 100%).
                        let mut path = PWSTR::null();
                        let path = if op.ResultFilePath(&mut path).is_ok() { take_pwstr(path) } else { String::new() };
                        r(DownloadEvent::Done { id, path, ok: state == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED });
                        LIVE_DOWNLOADS.with(|l| l.borrow_mut().remove(&id));
                        Ok(())
                    })),
                    &mut t2,
                )?;
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

/// Decodes standard base64 (as the DevTools protocol returns images).
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' => continue,
            _ => return None,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Takes a PNG screenshot of a tab's page with the DevTools protocol: what's on screen, or with `full` the
/// whole page from top to bottom. `done` gets the PNG bytes or an error.
pub fn capture_screenshot(webview: &WebView, full: bool, done: impl FnOnce(std::result::Result<Vec<u8>, String>) + 'static) {
    let done: Box<dyn FnOnce(std::result::Result<Vec<u8>, String>)> = Box::new(done);
    let core = webview.webview();
    let shoot = move |core: ICoreWebView2, params: String, done: Box<dyn FnOnce(std::result::Result<Vec<u8>, String>)>| {
        let done = std::cell::RefCell::new(Some(done));
        let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
            let out = result.map_err(|e| e.message().to_string()).and_then(|_| {
                let v: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
                let data = v.get("data").and_then(|d| d.as_str()).ok_or_else(|| "no image in the reply".to_string())?;
                base64_decode(data).ok_or_else(|| "the image couldn't be read".to_string())
            });
            if let Some(done) = done.borrow_mut().take() {
                done(out);
            }
            Ok(())
        }));
        unsafe {
            let _ = core.CallDevToolsProtocolMethod(
                &HSTRING::from("Page.captureScreenshot"),
                &HSTRING::from(params),
                &handler,
            );
        }
    };
    if !full {
        shoot(core, r#"{"format":"png"}"#.to_string(), done);
        return;
    }
    // The whole page: ask how big it is, then capture beyond what's on screen (at most 16384 pixels tall).
    let core2 = core.clone();
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
        let size = result.ok().and_then(|_| serde_json::from_str::<serde_json::Value>(&json).ok()).and_then(|v| {
            let c = v.get("cssContentSize").or_else(|| v.get("contentSize"))?;
            Some((c.get("width")?.as_f64()?, c.get("height")?.as_f64()?))
        });
        let params = match size {
            Some((w, h)) => format!(
                r#"{{"format":"png","captureBeyondViewport":true,"clip":{{"x":0,"y":0,"width":{},"height":{},"scale":1}}}}"#,
                w.max(1.0).min(8192.0),
                h.max(1.0).min(16384.0)
            ),
            None => r#"{"format":"png","captureBeyondViewport":true}"#.to_string(),
        };
        shoot(core2, params, done);
        Ok(())
    }));
    unsafe {
        let _ = core.CallDevToolsProtocolMethod(&HSTRING::from("Page.getLayoutMetrics"), &HSTRING::from("{}"), &handler);
    }
}

// ---- Sound, zoom, focus -----------------------------------------------------------------------------

/// Listens for service workers starting, so ones that hang can be stopped (see workers.rs). `on_start` gets each
/// one that begins: look at it again after `workers::PATIENCE` with `Watch::is_stuck`.
pub fn watch_service_workers(
    webview: &WebView,
    watch: Rc<RefCell<crate::workers::Watch>>,
    on_start: impl Fn(String, u64) + 'static,
) -> windows::core::Result<()> {
    unsafe {
        let core = webview.webview();
        let events = core.GetDevToolsProtocolEventReceiver(&HSTRING::from("ServiceWorker.workerVersionUpdated"))?;
        let mut token = 0i64;
        events.add_DevToolsProtocolEventReceived(
            &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut json = PWSTR::null();
                args.ParameterObjectAsJson(&mut json)?;
                let fresh = watch.borrow_mut().update(&take_pwstr(json));
                for (id, start) in fresh {
                    on_start(id, start);
                }
                Ok(())
            })),
            &mut token,
        )?;
        core.CallDevToolsProtocolMethod(
            &HSTRING::from("ServiceWorker.enable"),
            &HSTRING::from("{}"),
            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
        )
    }
}

/// Stops a service worker that hangs while starting. Its waiting requests then go through and it starts afresh.
pub fn stop_worker(webview: &WebView, id: &str) {
    unsafe {
        let _ = webview.webview().CallDevToolsProtocolMethod(
            &HSTRING::from("ServiceWorker.stopWorker"),
            &HSTRING::from(serde_json::json!({"versionId": id}).to_string()),
            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
        );
    }
}

/// Calls `on_change(playing, muted)` whenever the tab starts or stops playing sound, or is muted or unmuted.
pub fn watch_audio(webview: &WebView, on_change: impl Fn(bool, bool) + Clone + 'static) -> windows::core::Result<()> {
    fn state(core: &ICoreWebView2) -> (bool, bool) {
        unsafe {
            let Ok(c8) = core.cast::<ICoreWebView2_8>() else { return (false, false) };
            let (mut playing, mut muted) = (BOOL::default(), BOOL::default());
            let _ = c8.IsDocumentPlayingAudio(&mut playing);
            let _ = c8.IsMuted(&mut muted);
            (playing.as_bool(), muted.as_bool())
        }
    }
    unsafe {
        let core8 = webview.webview().cast::<ICoreWebView2_8>()?;
        let (a, b) = (on_change.clone(), on_change);
        let mut t1 = 0i64;
        core8.add_IsDocumentPlayingAudioChanged(
            &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |sender, _| {
                if let Some(s) = sender {
                    let (p, m) = state(&s);
                    a(p, m);
                }
                Ok(())
            })),
            &mut t1,
        )?;
        let mut t2 = 0i64;
        core8.add_IsMutedChanged(
            &IsMutedChangedEventHandler::create(Box::new(move |sender, _| {
                if let Some(s) = sender {
                    let (p, m) = state(&s);
                    b(p, m);
                }
                Ok(())
            })),
            &mut t2,
        )?;
    }
    Ok(())
}

pub fn set_muted(webview: &WebView, muted: bool) {
    unsafe {
        if let Ok(c8) = webview.webview().cast::<ICoreWebView2_8>() {
            let _ = c8.SetIsMuted(muted);
        }
    }
}

/// Calls `on_change(factor)` when the page's zoom changes (Ctrl + scroll, Ctrl +/-, or Oxide setting it).
pub fn watch_zoom(webview: &WebView, on_change: impl Fn(f64) + 'static) {
    unsafe {
        let controller = webview.controller();
        let mut token = 0i64;
        let _ = controller.add_ZoomFactorChanged(
            &ZoomFactorChangedEventHandler::create(Box::new(move |sender, _| {
                if let Some(c) = sender {
                    let mut f = 1.0f64;
                    let _ = c.ZoomFactor(&mut f);
                    on_change(f);
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

/// Calls `on_change` with the new address when it changes without a page load (sites like YouTube
/// and GitHub change the address from script).
pub fn watch_source(webview: &WebView, on_change: impl Fn(String) + 'static) {
    unsafe {
        let mut token = 0i64;
        let _ = webview.webview().add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |sender, args| {
                let same_document = args.map_or(false, |a| {
                    let mut new_doc = BOOL::default();
                    let _ = a.IsNewDocument(&mut new_doc);
                    !new_doc.as_bool()
                });
                if let (true, Some(wv)) = (same_document, sender) {
                    let mut source = PWSTR::null();
                    if wv.Source(&mut source).is_ok() {
                        on_change(take_pwstr(source));
                    }
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

pub fn set_zoom(webview: &WebView, factor: f64) {
    unsafe {
        let _ = webview.controller().SetZoomFactor(factor.clamp(0.25, 5.0));
    }
}

/// Calls `on_focus` when the page gets keyboard focus (the user clicked into it).
pub fn on_got_focus(webview: &WebView, on_focus: impl Fn() + 'static) {
    unsafe {
        let mut token = 0i64;
        let _ = webview.controller().add_GotFocus(
            &FocusChangedEventHandler::create(Box::new(move |_, _| {
                on_focus();
                Ok(())
            })),
            &mut token,
        );
    }
}

// ---- Site permissions ---------------------------------------------------------------------------------

fn profile4(webview: &WebView) -> Option<ICoreWebView2Profile4> {
    unsafe { webview.webview().cast::<ICoreWebView2_13>().ok()?.Profile().ok()?.cast::<ICoreWebView2Profile4>().ok() }
}

/// The permissions sites have been given or refused (camera, microphone, location…): (kind, origin, state),
/// where state is 1 = allowed, 2 = blocked.
pub fn get_permissions(webview: &WebView, done: impl FnOnce(Vec<(i32, String, i32)>) + 'static) {
    let Some(profile) = profile4(webview) else { return done(vec![]) };
    let done = RefCell::new(Some(done));
    let handler = GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |_, list| {
        let mut out = Vec::new();
        if let Some(list) = list {
            unsafe {
                let mut count = 0u32;
                let _ = list.Count(&mut count);
                for i in 0..count {
                    let Ok(item) = list.GetValueAtIndex(i) else { continue };
                    let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                    let mut state = COREWEBVIEW2_PERMISSION_STATE::default();
                    let mut origin = PWSTR::null();
                    let _ = item.PermissionKind(&mut kind);
                    let _ = item.PermissionState(&mut state);
                    let _ = item.PermissionOrigin(&mut origin);
                    out.push((kind.0, take_pwstr(origin), state.0));
                }
            }
        }
        if let Some(done) = done.borrow_mut().take() {
            done(out);
        }
        Ok(())
    }));
    unsafe {
        let _ = profile.GetNonDefaultPermissionSettings(&handler);
    }
}

/// Allows (1), blocks (2) or resets to "ask" (0) a permission for a site.
pub fn set_permission(webview: &WebView, kind: i32, origin: &str, state: i32, done: impl FnOnce() + 'static) {
    let Some(profile) = profile4(webview) else { return done() };
    let done = RefCell::new(Some(done));
    let handler = SetPermissionStateCompletedHandler::create(Box::new(move |_| {
        if let Some(done) = done.borrow_mut().take() {
            done();
        }
        Ok(())
    }));
    unsafe {
        let _ = profile.SetPermissionState(
            COREWEBVIEW2_PERMISSION_KIND(kind),
            &HSTRING::from(origin),
            COREWEBVIEW2_PERMISSION_STATE(state),
            &handler,
        );
    }
}

/// Video sites where autoplay blocking gets in the way: their next video (a YouTube Short, the next song)
/// starts as you scroll or when the last one ends, which doesn't count as a click.
pub const AUTOPLAY_SITES: &[&str] = &[
    "https://www.youtube.com", "https://m.youtube.com", "https://music.youtube.com",
    "https://www.twitch.tv", "https://www.tiktok.com",
];

/// Lets the video sites above play by themselves even while autoplay blocking is on, once per profile
/// per run (each container is a profile). A choice the user made for one of these sites is kept.
pub fn allow_video_site_autoplay(webview: &WebView, profile_key: &str) {
    thread_local!(static DONE: RefCell<HashSet<String>> = RefCell::new(HashSet::new()));
    if !DONE.with(|d| d.borrow_mut().insert(profile_key.to_string())) {
        return;
    }
    let Some(profile) = profile4(webview) else { return };
    let set = move |existing: Vec<(i32, String, i32)>| {
        for origin in AUTOPLAY_SITES {
            let chosen = existing.iter().any(|(k, o, _)| *k == COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY.0 && o.trim_end_matches('/') == *origin);
            if chosen {
                continue;
            }
            let handler = SetPermissionStateCompletedHandler::create(Box::new(|_| Ok(())));
            unsafe {
                let _ = profile.SetPermissionState(
                    COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY,
                    &HSTRING::from(*origin),
                    COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                    &handler,
                );
            }
        }
    };
    get_permissions(webview, set);
}

/// Deletes a site's cookies and stored data (like "Clear site data" in Chrome's site info).
pub fn clear_site_data(webview: &WebView, origin: &str) {
    let params = serde_json::json!({"origin": origin, "storageTypes": "all"}).to_string();
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
    unsafe {
        let _ = webview.webview().CallDevToolsProtocolMethod(
            &HSTRING::from("Storage.clearDataForOrigin"),
            &HSTRING::from(params),
            &handler,
        );
    }
}

/// A small JPEG picture of what the tab shows (for the tab hover preview), as a data: URL.
pub fn capture_thumbnail(webview: &WebView, _width: f64, _height: f64, done: impl FnOnce(Option<String>) + 'static) {
    // WebView2's own preview capture copies the frame already on screen. (The DevTools screenshot used before
    // made the page draw itself again, which flashed videos and loading pages.)
    use windows::Win32::{Foundation::HGLOBAL, System::Com::{StructuredStorage::CreateStreamOnHGlobal, STREAM_SEEK_SET}};
    let Ok(stream) = (unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true) }) else {
        done(None);
        return;
    };
    let done = RefCell::new(Some(done));
    let reader = stream.clone();
    let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
        let shot = result.ok().and_then(|_| unsafe {
            reader.Seek(0, STREAM_SEEK_SET, None).ok()?;
            let mut bytes = Vec::new();
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let mut got = 0u32;
                let hr = reader.Read(buf.as_mut_ptr() as *mut _, buf.len() as u32, Some(&mut got));
                if hr.is_err() || got == 0 {
                    break;
                }
                bytes.extend_from_slice(&buf[..got as usize]);
            }
            (!bytes.is_empty()).then(|| format!("data:image/jpeg;base64,{}", base64_encode(&bytes)))
        });
        if let Some(done) = done.borrow_mut().take() {
            done(shot);
        }
        Ok(())
    }));
    unsafe {
        let _ = webview.webview().CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG, &stream, &handler);
    }
}

fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

// ---- Site apps --------------------------------------------------------------------------------------

/// A string PROPVARIANT (VT_LPWSTR) pointing at `wide`, which must outlive it. Never cleared (forgotten after use).
unsafe fn lpwstr_propvariant(wide: &[u16]) -> windows::Win32::System::Com::StructuredStorage::PROPVARIANT {
    use windows::Win32::System::Variant::VT_LPWSTR;
    let mut pv = windows::Win32::System::Com::StructuredStorage::PROPVARIANT::default();
    unsafe {
        (*pv.Anonymous.Anonymous).vt = VT_LPWSTR;
        (*pv.Anonymous.Anonymous).Anonymous.pwszVal = PWSTR(wide.as_ptr() as *mut u16);
    }
    pv
}

/// Gives a window its own taskbar button and icon group (an installed site app), separate from Oxide's.
pub fn set_app_user_model_id(hwnd: isize, id: &str) {
    use windows::Win32::{
        Foundation::HWND, Storage::EnhancedStorage::PKEY_AppUserModel_ID,
        UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
    };
    let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(HWND(hwnd as *mut _)) else { return };
        let pv = lpwstr_propvariant(&wide);
        let _ = store.SetValue(&PKEY_AppUserModel_ID, &pv);
        let _ = store.Commit();
        std::mem::forget(pv);
    }
}

/// Makes a Start menu shortcut that opens a site app (`args`), with its icon and taskbar identity.
pub fn create_shortcut(lnk: &Path, exe: &Path, args: &str, icon: &Path, app_id: &str, description: &str) -> std::result::Result<(), String> {
    use windows::Win32::{
        Storage::EnhancedStorage::PKEY_AppUserModel_ID,
        System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER},
        UI::Shell::{IShellLinkW, PropertiesSystem::IPropertyStore, ShellLink},
    };
    if let Some(dir) = lnk.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let wide: Vec<u16> = app_id.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message().to_string())?;
        link.SetPath(&HSTRING::from(exe)).map_err(|e| e.message().to_string())?;
        link.SetArguments(&HSTRING::from(args)).map_err(|e| e.message().to_string())?;
        let _ = link.SetIconLocation(&HSTRING::from(icon), 0);
        let _ = link.SetDescription(&HSTRING::from(description));
        if let Ok(store) = link.cast::<IPropertyStore>() {
            let pv = lpwstr_propvariant(&wide);
            let _ = store.SetValue(&PKEY_AppUserModel_ID, &pv);
            let _ = store.Commit();
            std::mem::forget(pv);
        }
        let file: IPersistFile = link.cast().map_err(|e| e.message().to_string())?;
        file.Save(&HSTRING::from(lnk), true).map_err(|e| e.message().to_string())?;
    }
    Ok(())
}

/// A monitor's wallpaper: where the monitor is (physical pixels), the picture, and how Windows fits it
/// (0 center, 1 tile, 2 stretch, 3 fit, 4 fill, 5 span). `stamp` changes when the picture file changes.
pub struct Wallpaper {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub path: String,
    pub position: i32,
    pub stamp: u64,
    /// A video (a Wallpaper Engine video wallpaper), played on a loop.
    pub video: bool,
}

/// Every monitor's wallpaper, from Windows' desktop wallpaper settings.
pub fn wallpapers() -> Vec<Wallpaper> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper};
    let mut out = Vec::new();
    unsafe {
        let Ok(dw) = CoCreateInstance::<_, IDesktopWallpaper>(&DesktopWallpaper, None, CLSCTX_ALL) else { return out };
        let position = dw.GetPosition().map(|p| p.0).unwrap_or(4);
        let engine = WallpaperEngine::current();
        let count = dw.GetMonitorDevicePathCount().unwrap_or(0);
        for i in 0..count {
            let Ok(id) = dw.GetMonitorDevicePathAt(i) else { continue };
            let rect = dw.GetMonitorRECT(windows::core::PCWSTR(id.0));
            let path = dw.GetWallpaper(windows::core::PCWSTR(id.0)).map(take_pwstr).unwrap_or_default();
            let id_str = take_pwstr(id);
            let Ok(r) = rect else { continue };
            if (path.is_empty() && engine.is_none()) || r.right <= r.left {
                continue;
            }
            // Wallpaper Engine draws over Windows' wallpaper: use what it shows on this monitor, if it's running.
            let (path, position, video) = match engine.as_ref().and_then(|e| e.for_monitor(&id_str, i as usize)) {
                Some((p, v)) => (p, 4, v),
                None => (path, position, false),
            };
            let stamp = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if path.is_empty() {
                continue;
            }
            out.push(Wallpaper { left: r.left, top: r.top, width: r.right - r.left, height: r.bottom - r.top, path, position, stamp, video });
        }
    }
    out
}

/// What Wallpaper Engine (Steam app 431960) is showing, when it's running: for each monitor (by Windows'
/// monitor id, or "Monitor0"-style index), the wallpaper's video, or for scenes and web wallpapers, its preview
/// picture (Wallpaper Engine's 3D scenes can't be played anywhere else).
struct WallpaperEngine {
    monitors: Vec<(String, String, bool)>,
}

impl WallpaperEngine {
    fn current() -> Option<Self> {
        if !process_running(&["wallpaper64.exe", "wallpaper32.exe"]) {
            return None;
        }
        let config = steam_libraries()
            .into_iter()
            .map(|lib| lib.join("steamapps").join("common").join("wallpaper_engine").join("config.json"))
            .find(|p| p.is_file())?;
        let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(config).ok()?).ok()?;
        let mut monitors = Vec::new();
        fn walk(v: &serde_json::Value, out: &mut Vec<(String, String, bool)>) {
            if let Some(obj) = v.as_object() {
                for (k, val) in obj {
                    if k == "selectedwallpapers" {
                        if let Some(sel) = val.as_object() {
                            for (mon, w) in sel {
                                let file = w.get("file").and_then(|f| f.as_str()).unwrap_or("");
                                if let Some((pic, video)) = WallpaperEngine::picture(file) {
                                    out.push((mon.clone(), pic, video));
                                }
                            }
                        }
                    } else {
                        walk(val, out);
                    }
                }
            }
        }
        walk(&json, &mut monitors);
        (!monitors.is_empty()).then_some(WallpaperEngine { monitors })
    }

    /// From a selected wallpaper's file: its video, or its preview picture.
    fn picture(file: &str) -> Option<(String, bool)> {
        let path = std::path::PathBuf::from(file.replace('/', "\\"));
        let dir = if path.is_dir() { path.clone() } else { path.parent()?.to_path_buf() };
        let project: serde_json::Value = std::fs::read_to_string(dir.join("project.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let kind = project.get("type").and_then(|t| t.as_str()).unwrap_or("").to_ascii_lowercase();
        if kind == "video" {
            if let Some(f) = project.get("file").and_then(|f| f.as_str()) {
                let p = dir.join(f);
                if p.is_file() {
                    return Some((p.to_string_lossy().into_owned(), true));
                }
            }
        }
        let preview = project.get("preview").and_then(|f| f.as_str()).map(|f| dir.join(f));
        for p in preview.into_iter().chain(["preview.jpg", "preview.png", "preview.gif"].map(|n| dir.join(n))) {
            if p.is_file() {
                return Some((p.to_string_lossy().into_owned(), false));
            }
        }
        None
    }

    fn for_monitor(&self, id: &str, index: usize) -> Option<(String, bool)> {
        let by_id = self.monitors.iter().find(|(k, _, _)| k.eq_ignore_ascii_case(id));
        let by_index = self.monitors.iter().find(|(k, _, _)| k.eq_ignore_ascii_case(&format!("Monitor{index}")));
        by_id.or(by_index).or(self.monitors.first()).map(|(_, p, v)| (p.clone(), *v))
    }
}

/// Is any of these programs running?
fn process_running(names: &[&str]) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// The graphics cards Windows has a driver for: name and driver version (from the display class in the registry).
pub fn display_adapters() -> Vec<(String, String)> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let read = |key: &HSTRING, value: PCWSTR| -> Option<String> {
        let mut buf = [0u16; 260];
        let mut size = (buf.len() * 2) as u32;
        let r = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(key.as_ptr()), value, RRF_RT_REG_SZ, None,
                Some(buf.as_mut_ptr() as *mut _), Some(&mut size))
        };
        r.is_ok().then(|| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]))
    };
    (0..16)
        .filter_map(|i| {
            let key = HSTRING::from(format!("SYSTEM\\CurrentControlSet\\Control\\Class\\{{4d36e968-e325-11ce-bfc1-08002be10318}}\\{i:04}"));
            Some((read(&key, w!("DriverDesc"))?, read(&key, w!("DriverVersion")).unwrap_or_default()))
        })
        .collect()
}

/// Steam's game libraries (Steam's own folder, and the others listed in its libraryfolders.vdf).
fn steam_libraries() -> Vec<std::path::PathBuf> {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let mut libs = Vec::new();
    let mut buf = [0u16; 520];
    let mut size = (buf.len() * 2) as u32;
    let steam = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Valve\\Steam"), w!("SteamPath"), RRF_RT_REG_SZ, None,
            Some(buf.as_mut_ptr() as *mut _), Some(&mut size))
    };
    if steam.is_ok() {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        let root = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len]).replace('/', "\\"));
        if let Ok(vdf) = std::fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) {
            for line in vdf.lines() {
                let t = line.trim();
                if let Some(rest) = t.strip_prefix("\"path\"") {
                    let p = rest.trim().trim_matches('"').replace("\\\\", "\\");
                    libs.push(std::path::PathBuf::from(p));
                }
            }
        }
        libs.push(root);
    }
    libs
}

/// Puts a web view behind all the others in its window (Glass's wallpaper layer goes under the pages).
pub fn send_to_back(view: &WebView) {
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
    unsafe {
        let _ = SetWindowPos(view.hwnd(), Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
    }
}

/// Memory shared between Oxide and one page (WebView2's shared buffer): the page sees it as an ArrayBuffer.
/// Used by the experimental native AI motion to pass video frames and motion maps without copying them
/// through messages. Closed when dropped.
pub struct SharedBuffer {
    buf: ICoreWebView2SharedBuffer,
    ptr: *mut u8,
    size: usize,
}

impl SharedBuffer {
    pub fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.size) }
    }
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.size) }
    }
}

impl Drop for SharedBuffer {
    fn drop(&mut self) {
        unsafe {
            let _ = self.buf.Close();
        }
    }
}

/// Makes a shared buffer of `size` bytes and hands it to the page's top document, where
/// `chrome.webview` fires `sharedbufferreceived` with `additionalData` = `json`.
pub fn post_shared_buffer(webview: &WebView, size: usize, json: &str) -> std::result::Result<SharedBuffer, String> {
    unsafe {
        let env = webview
            .environment()
            .cast::<ICoreWebView2Environment12>()
            .map_err(|_| "this WebView2 runtime is too old for shared buffers".to_string())?;
        let buf = env.CreateSharedBuffer(size as u64).map_err(|e| e.to_string())?;
        let mut ptr = std::ptr::null_mut();
        buf.Buffer(&mut ptr).map_err(|e| e.to_string())?;
        if ptr.is_null() {
            return Err("no shared memory".into());
        }
        let shared = SharedBuffer { buf, ptr, size };
        let core = webview
            .webview()
            .cast::<ICoreWebView2_17>()
            .map_err(|_| "this WebView2 runtime is too old for shared buffers".to_string())?;
        core.PostSharedBufferToScript(&shared.buf, COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE, &HSTRING::from(json))
            .map_err(|e| e.to_string())?;
        Ok(shared)
    }
}

/// A page's iframes (nested ones too), numbered from 1, so the native AI motion can work in embedded video
/// players: each frame gets its own shared buffer and messages, so a player's frames never pass through the
/// page that embeds it.
#[derive(Clone, Default)]
pub struct Frames {
    list: Rc<RefCell<HashMap<u32, ICoreWebView2Frame>>>,
    next: Rc<Cell<u32>>,
}

impl Frames {
    /// Runs a script in frame `id`.
    pub fn eval(&self, id: u32, js: &str) {
        let Some(frame) = self.list.borrow().get(&id).cloned() else { return };
        unsafe {
            if let Ok(f2) = frame.cast::<ICoreWebView2Frame2>() {
                let _ = f2.ExecuteScript(&HSTRING::from(js), &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))));
            }
        }
    }

    /// Like post_shared_buffer, for frame `id`.
    pub fn post_shared_buffer(&self, webview: &WebView, id: u32, size: usize, json: &str) -> std::result::Result<SharedBuffer, String> {
        let frame = self.list.borrow().get(&id).cloned().ok_or("the frame is gone")?;
        unsafe {
            let env = webview
                .environment()
                .cast::<ICoreWebView2Environment12>()
                .map_err(|_| "this WebView2 runtime is too old for shared buffers".to_string())?;
            let buf = env.CreateSharedBuffer(size as u64).map_err(|e| e.to_string())?;
            let mut ptr = std::ptr::null_mut();
            buf.Buffer(&mut ptr).map_err(|e| e.to_string())?;
            if ptr.is_null() {
                return Err("no shared memory".into());
            }
            let shared = SharedBuffer { buf, ptr, size };
            let f4 = frame.cast::<ICoreWebView2Frame4>().map_err(|_| "this WebView2 runtime is too old for frame buffers".to_string())?;
            f4.PostSharedBufferToScript(&shared.buf, COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE, &HSTRING::from(json))
                .map_err(|e| e.to_string())?;
            Ok(shared)
        }
    }
}

/// Watches a page's iframes: `on_message(frame, text)` gets what a frame's script sends with
/// chrome.webview.postMessage, and `{"t":"frame-gone"}` when a frame goes away.
pub fn watch_frames(webview: &WebView, frames: Frames, on_message: impl Fn(u32, String) + 'static) {
    let on_message: Rc<dyn Fn(u32, String)> = Rc::new(on_message);
    unsafe {
        let Ok(core4) = webview.webview().cast::<ICoreWebView2_4>() else { return };
        let mut token = 0i64;
        let _ = core4.add_FrameCreated(
            &FrameCreatedEventHandler::create(Box::new(move |_, args| {
                if let Some(frame) = args.and_then(|a| a.Frame().ok()) {
                    watch_frame(frame, frames.clone(), on_message.clone());
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

unsafe fn watch_frame(frame: ICoreWebView2Frame, frames: Frames, on_message: Rc<dyn Fn(u32, String)>) {
    let id = frames.next.get() + 1;
    frames.next.set(id);
    frames.list.borrow_mut().insert(id, frame.clone());
    let mut token = 0i64;
    unsafe {
        if let Ok(f2) = frame.cast::<ICoreWebView2Frame2>() {
            let on_message = on_message.clone();
            let _ = f2.add_WebMessageReceived(
                &FrameWebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut text = PWSTR::null();
                        if args.TryGetWebMessageAsString(&mut text).is_ok() {
                            (*on_message)(id, take_pwstr(text));
                        }
                    }
                    Ok(())
                })),
                &mut token,
            );
        }
        {
            let (frames, on_message) = (frames.clone(), on_message.clone());
            let _ = frame.add_Destroyed(
                &FrameDestroyedEventHandler::create(Box::new(move |_, _| {
                    frames.list.borrow_mut().remove(&id);
                    (*on_message)(id, r#"{"t":"frame-gone"}"#.into());
                    Ok(())
                })),
                &mut token,
            );
        }
        // Frames inside this frame.
        if let Ok(f7) = frame.cast::<ICoreWebView2Frame7>() {
            let _ = f7.add_FrameCreated(
                &FrameChildFrameCreatedEventHandler::create(Box::new(move |_, args| {
                    if let Some(child) = args.and_then(|a| a.Frame().ok()) {
                        watch_frame(child, frames.clone(), on_message.clone());
                    }
                    Ok(())
                })),
                &mut token,
            );
        }
    }
}
