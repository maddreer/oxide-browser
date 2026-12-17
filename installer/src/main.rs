// Oxide Browser Setup: installs Oxide for the current Windows user (no administrator rights needed),
// adds Start menu / desktop shortcuts, registers Oxide with Windows as a web browser (so it can be
// picked as the default browser), and registers an uninstaller under Settings > Apps.
// Run with --uninstall (Installed apps does this) to remove it again.
// Oxide's updater runs it with --update --pid=<Oxide's process id>: no window; it waits for Oxide to close,
// installs, and starts Oxide again (which reopens its tabs).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::{json, Value};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{Icon, WindowBuilder},
};
use wry::{http::Request, WebContext, WebViewBuilder};

const APP: &str = "Oxide Browser";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.exe"));
const LOGO_PNG: &[u8] = include_bytes!("../../assets/logo-128.png");
const ICON_RGBA: &[u8] = include_bytes!("../../assets/icon-64.rgba");
const EXE: &str = "oxide-browser.exe";
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\OxideBrowser";
const CLIENT_KEY: &str = r"HKCU\Software\Clients\StartMenuInternet\OxideBrowser";
const CAPABILITIES: &str = r"Software\Clients\StartMenuInternet\OxideBrowser\Capabilities";

enum Msg {
    Status(String),
    Done(Result<String, String>),
}

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).unwrap_or_default()
}

fn install_dir() -> PathBuf {
    env_dir("LOCALAPPDATA").join("Programs").join(APP)
}


/// Runs a program without flashing a console window.
fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        // Show what the program said, so a failure can be understood.
        let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let text = if text.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { text };
        let tail: String = text.chars().rev().take(300).collect::<Vec<_>>().into_iter().rev().collect();
        Err(format!("{program} failed ({}): {tail}", out.status))
    }
}

fn reg_set(key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    let mut args = vec!["add", key];
    match name {
        Some(n) => args.extend(["/v", n]),
        None => args.push("/ve"),
    }
    args.extend(["/t", "REG_SZ", "/d", value, "/f"]);
    run("reg", &args)
}

fn reg_dword(key: &str, name: &str, value: u32) -> Result<(), String> {
    let v = value.to_string();
    run("reg", &["add", key, "/v", name, "/t", "REG_DWORD", "/d", &v, "/f"])
}

fn reg_delete(key: &str) {
    let _ = run("reg", &["delete", key, "/f"]);
}

fn reg_delete_value(key: &str, name: &str) {
    let _ = run("reg", &["delete", key, "/v", name, "/f"]);
}

fn powershell(script: &str) -> Result<(), String> {
    run("powershell", &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
}

/// Creates "Oxide Browser.lnk" in a special folder ("Programs" = Start menu, or "Desktop").
/// Windows is asked where that folder really is: OneDrive often moves the Desktop.
fn make_shortcut(folder: &str, target: &Path) -> Result<(), String> {
    let quote = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         $dir = [Environment]::GetFolderPath('{folder}'); \
         if (-not $dir) {{ throw 'Windows has no {folder} folder for this user' }}; \
         New-Item -ItemType Directory -Force -Path $dir | Out-Null; \
         $s = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $dir '{APP}.lnk')); \
         $s.TargetPath = '{target}'; $s.WorkingDirectory = '{dir}'; $s.IconLocation = '{target},0'; \
         $s.Description = 'Browse the web'; $s.Save()",
        target = quote(target),
        dir = quote(target.parent().unwrap_or(Path::new("."))),
    );
    powershell(&script)
}

fn remove_shortcuts() {
    let _ = powershell(&format!(
        "foreach ($f in 'Programs','Desktop') {{ $d = [Environment]::GetFolderPath($f); \
         if ($d) {{ Remove-Item -LiteralPath (Join-Path $d '{APP}.lnk') -ErrorAction SilentlyContinue }} }}"
    ));
}

/// Tells Windows that Oxide is a web browser, so it shows up in Settings > Default apps.
fn register_browser(exe: &Path) -> Result<(), String> {
    let exe_s = exe.to_string_lossy().to_string();
    let icon = format!("{exe_s},0");
    let open = format!("\"{exe_s}\"");
    let open_arg = format!("\"{exe_s}\" \"%1\"");
    reg_set(CLIENT_KEY, None, APP)?;
    reg_set(&format!(r"{CLIENT_KEY}\DefaultIcon"), None, &icon)?;
    reg_set(&format!(r"{CLIENT_KEY}\shell\open\command"), None, &open)?;
    let caps = format!(r"{CLIENT_KEY}\Capabilities");
    reg_set(&caps, Some("ApplicationName"), APP)?;
    reg_set(&caps, Some("ApplicationDescription"), "A fast browser with a built-in ad blocker")?;
    reg_set(&caps, Some("ApplicationIcon"), &icon)?;
    reg_set(&format!(r"{caps}\StartMenu"), Some("StartMenuInternet"), "OxideBrowser")?;
    for scheme in ["http", "https"] {
        reg_set(&format!(r"{caps}\URLAssociations"), Some(scheme), "OxideBrowserURL")?;
    }
    for ext in [".htm", ".html", ".shtml", ".xhtml", ".svg", ".pdf"] {
        reg_set(&format!(r"{caps}\FileAssociations"), Some(ext), "OxideBrowserHTML")?;
    }
    reg_set(r"HKCU\Software\RegisteredApplications", Some(APP), CAPABILITIES)?;
    for (class, name) in [("OxideBrowserURL", "Oxide Browser URL"), ("OxideBrowserHTML", "Oxide Browser Document")] {
        let key = format!(r"HKCU\Software\Classes\{class}");
        reg_set(&key, None, name)?;
        if class == "OxideBrowserURL" {
            reg_set(&key, Some("URL Protocol"), "")?;
        }
        reg_set(&format!(r"{key}\DefaultIcon"), None, &icon)?;
        reg_set(&format!(r"{key}\shell\open\command"), None, &open_arg)?;
    }
    Ok(())
}

fn install(desktop: bool, proxy: &EventLoopProxy<Msg>) -> Result<String, String> {
    install_with(desktop, &|s: &str| {
        let _ = proxy.send_event(Msg::Status(s.to_string()));
    })
}

fn install_with(desktop: bool, status: &dyn Fn(&str)) -> Result<String, String> {
    if PAYLOAD.is_empty() {
        return Err("This installer was built without Oxide inside it. Build Oxide first, then the installer.".into());
    }
    let dir = install_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;

    status("Copying Oxide Browser…");
    let exe = dir.join(EXE);
    // Write to a temporary name first, so a running Oxide or a full disk can't leave a broken exe.
    let tmp = dir.join("oxide-browser.new");
    fs::write(&tmp, PAYLOAD).map_err(|e| format!("Couldn't write the program: {e}"))?;
    if exe.exists() && fs::remove_file(&exe).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("Oxide Browser is running. Close it, then click Install again.".into());
    }
    fs::rename(&tmp, &exe).map_err(|e| format!("Couldn't install the program: {e}"))?;

    // The uninstaller is a copy of this setup program.
    let uninstaller = dir.join("uninstall.exe");
    if let Ok(me) = std::env::current_exe() {
        if me != uninstaller {
            let _ = fs::copy(&me, &uninstaller);
        }
    }

    // A shortcut that can't be made isn't worth failing the install over: report it at the end.
    status("Adding shortcuts…");
    let mut notes = Vec::new();
    if let Err(e) = make_shortcut("Programs", &exe) {
        notes.push(format!("The Start menu shortcut couldn't be created ({e})."));
    }
    if desktop {
        if let Err(e) = make_shortcut("Desktop", &exe) {
            notes.push(format!("The desktop shortcut couldn't be created ({e})."));
        }
    }

    status("Registering with Windows…");
    register_browser(&exe)?;
    let dir_s = dir.to_string_lossy().to_string();
    let size_kb = (PAYLOAD.len() / 1024) as u32 + 2000;
    reg_set(UNINSTALL_KEY, Some("DisplayName"), APP)?;
    reg_set(UNINSTALL_KEY, Some("DisplayVersion"), VERSION)?;
    reg_set(UNINSTALL_KEY, Some("Publisher"), APP)?;
    reg_set(UNINSTALL_KEY, Some("DisplayIcon"), &format!("{},0", exe.to_string_lossy()))?;
    reg_set(UNINSTALL_KEY, Some("InstallLocation"), &dir_s)?;
    reg_set(UNINSTALL_KEY, Some("UninstallString"), &format!("\"{}\" --uninstall", uninstaller.to_string_lossy()))?;
    reg_dword(UNINSTALL_KEY, "NoModify", 1)?;
    reg_dword(UNINSTALL_KEY, "NoRepair", 1)?;
    reg_dword(UNINSTALL_KEY, "EstimatedSize", size_kb)?;
    Ok(notes.join(" "))
}

fn uninstall(delete_data: bool, proxy: &EventLoopProxy<Msg>) -> Result<String, String> {
    let status = |s: &str| {
        let _ = proxy.send_event(Msg::Status(s.to_string()));
    };
    let dir = install_dir();
    let exe = dir.join(EXE);
    // If Oxide is running its exe can't be removed: stop before changing anything.
    if exe.exists() {
        let moved = dir.join("oxide-browser.removing");
        if fs::rename(&exe, &moved).is_err() {
            return Err("Oxide Browser is running. Close it, then click Uninstall again.".into());
        }
        let _ = fs::remove_file(&moved);
    }
    status("Removing shortcuts…");
    remove_shortcuts();
    status("Removing Oxide from Windows settings…");
    reg_delete(CLIENT_KEY);
    reg_delete_value(r"HKCU\Software\RegisteredApplications", APP);
    reg_delete(r"HKCU\Software\Classes\OxideBrowserURL");
    reg_delete(r"HKCU\Software\Classes\OxideBrowserHTML");
    reg_delete(UNINSTALL_KEY);
    if delete_data {
        status("Deleting your browsing data…");
        let _ = fs::remove_dir_all(env_dir("LOCALAPPDATA").join("OxideBrowser"));
    }
    // This uninstaller lives in the folder being removed, so delete the folder just after it exits.
    let dir_s = dir.to_string_lossy().to_string();
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", &format!("ping 127.0.0.1 -n 3 >nul & rmdir /s /q \"{dir_s}\"")]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let _ = cmd.spawn();
    Ok(String::new())
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn page(uninstalling: bool, already_installed: bool) -> String {
    let logo = format!("data:image/png;base64,{}", base64(LOGO_PNG));
    let (title, body) = if uninstalling {
        (
            "Uninstall Oxide Browser",
            r#"<p>This removes Oxide Browser and its shortcuts from this PC.</p>
<label><input type="checkbox" id="data"> Also delete my browsing data (bookmarks, history, saved passwords, extensions)</label>
<div class="actions"><button class="ghost" onclick="post({a:'close'})">Cancel</button>
<button id="go" class="danger" onclick="start({a:'uninstall', data: document.getElementById('data').checked})">Uninstall</button></div>"#,
        )
    } else {
        (
            if already_installed { "Update Oxide Browser" } else { "Install Oxide Browser" },
            r#"<p>A fast browser with a built-in ad blocker, password manager and Chrome extension support.</p>
<p class="muted">Installs for your Windows account only. No administrator rights needed.</p>
<label><input type="checkbox" id="desk" checked> Create a desktop shortcut</label>
<div class="actions"><button class="ghost" onclick="post({a:'close'})">Cancel</button>
<button id="go" onclick="start({a:'install', desktop: document.getElementById('desk').checked})">Install</button></div>"#,
        )
    };
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><style>
:root {{ color-scheme: dark; }}
body {{ margin:0; background:#17181c; color:#e7e8ec; font:14px/1.5 "Segoe UI", system-ui, sans-serif; user-select:none; }}
main {{ padding: 28px 34px; }}
.head {{ display:flex; align-items:center; gap:18px; margin-bottom:18px; }}
h1 {{ font-size:22px; font-weight:600; margin:0; }}
.ver {{ color:#9a9ca6; font-size:12px; }}
.muted {{ color:#9a9ca6; }}
label {{ display:block; margin:14px 0; }}
.actions {{ display:flex; justify-content:flex-end; gap:10px; margin-top:26px; }}
button {{ height:34px; padding:0 20px; border-radius:8px; border:1px solid #e07a3a; background:#e07a3a; color:#fff;
  font:600 13px "Segoe UI", system-ui, sans-serif; cursor:pointer; }}
button:hover {{ filter:brightness(1.1); }}
button.ghost {{ background:none; border-color:#3a3d48; color:#e7e8ec; }}
button.danger {{ background:#c42b1c; border-color:#c42b1c; }}
button:disabled {{ opacity:.5; cursor:default; }}
#status {{ margin-top:16px; min-height:20px; color:#9a9ca6; }}
#status.err {{ color:#ff8f8f; }}
.bar {{ height:4px; background:#2b2e37; border-radius:2px; overflow:hidden; margin-top:10px; display:none; }}
.bar i {{ display:block; height:100%; width:40%; background:#e07a3a; animation: go 1s ease-in-out infinite alternate; }}
@keyframes go {{ from {{ margin-left:0 }} to {{ margin-left:60% }} }}
</style></head><body><main>
<div class="head"><img src="{logo}" width="64" height="64"><div><h1>{title}</h1><div class="ver">Version {VERSION}</div></div></div>
<div id="content">{body}</div>
<div class="bar" id="bar"><i></i></div>
<div id="status"></div>
</main><script>
function post(m) {{ window.ipc.postMessage(JSON.stringify(m)); }}
function start(m) {{ document.querySelectorAll('button').forEach(b => b.disabled = true); document.getElementById('bar').style.display = 'block'; post(m); }}
window.setStatus = t => {{ const s = document.getElementById('status'); s.className = ''; s.textContent = t; }};
window.done = (ok, text, uninstalling, notes) => {{
  document.getElementById('bar').style.display = 'none';
  const s = document.getElementById('status');
  if (!ok) {{ s.className = 'err'; s.textContent = text; document.querySelectorAll('button').forEach(b => b.disabled = false); return; }}
  document.getElementById('content').innerHTML = uninstalling
    ? '<p>Oxide Browser has been removed.</p><div class="actions"><button onclick="post({{a:\'close\'}})">Close</button></div>'
    : '<p>Oxide Browser is installed. You\'ll find it in the Start menu.</p>' +
      '<p class="muted">To open links from other apps in Oxide, choose it as your default browser in Oxide\'s Settings.</p>' +
      '<div class="actions"><button class="ghost" onclick="post({{a:\'close\'}})">Close</button><button onclick="post({{a:\'launch\'}})">Launch Oxide Browser</button></div>';
  s.textContent = notes || '';
}};
</script></body></html>"#
    )
}

/// --update: install without a window once Oxide has closed, then start it again. True if that worked;
/// otherwise the normal setup window opens so the problem can be seen.
fn quiet_update() -> bool {
    let old_pid = std::env::args()
        .find_map(|a| a.strip_prefix("--pid=").map(str::to_string))
        .unwrap_or_default();
    // Oxide is closing; its program file stays locked until it has. Try for up to 30 seconds.
    for _ in 0..60 {
        if install_with(false, &|_| {}).is_ok() {
            let exe = install_dir().join(EXE);
            let mut cmd = Command::new(exe);
            if !old_pid.is_empty() {
                // Makes the new Oxide wait for the old one and reopen its tabs.
                cmd.arg(format!("--after-restart={old_pid}"));
            }
            let _ = cmd.spawn();
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    false
}

fn main() -> wry::Result<()> {
    if std::env::args().any(|a| a == "--update") && quiet_update() {
        return Ok(());
    }
    let uninstalling = std::env::args().any(|a| a == "--uninstall");
    let already_installed = install_dir().join(EXE).exists();
    let event_loop = EventLoopBuilder::<Msg>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title(if uninstalling { "Uninstall Oxide Browser" } else { "Oxide Browser Setup" })
        .with_inner_size(LogicalSize::new(560.0, 380.0))
        .with_resizable(false)
        .with_maximizable(false)
        .with_window_icon(Icon::from_rgba(ICON_RGBA.to_vec(), 64, 64).ok())
        .build(&event_loop)
        .expect("window");

    // Keep WebView2's working files in %TEMP%, not next to this program.
    let mut context = WebContext::new(Some(std::env::temp_dir().join("OxideBrowserSetup")));
    let p = proxy.clone();
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_html(page(uninstalling, already_installed))
        .with_ipc_handler(move |req: Request<String>| {
            let Ok(msg) = serde_json::from_str::<Value>(req.body()) else { return };
            let p = p.clone();
            match msg["a"].as_str().unwrap_or("") {
                "install" => {
                    let desktop = msg["desktop"].as_bool().unwrap_or(true);
                    std::thread::spawn(move || {
                        let result = install(desktop, &p);
                        let _ = p.send_event(Msg::Done(result));
                    });
                }
                "uninstall" => {
                    let data = msg["data"].as_bool().unwrap_or(false);
                    std::thread::spawn(move || {
                        let result = uninstall(data, &p);
                        let _ = p.send_event(Msg::Done(result));
                    });
                }
                "launch" => {
                    let _ = Command::new(install_dir().join(EXE)).spawn();
                    std::process::exit(0);
                }
                _ => std::process::exit(0),
            }
        })
        .with_bounds(wry::Rect {
            position: wry::dpi::LogicalPosition::new(0.0, 0.0).into(),
            size: wry::dpi::LogicalSize::new(560.0, 380.0).into(),
        })
        .build_as_child(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *control_flow = ControlFlow::Exit,
            Event::UserEvent(Msg::Status(text)) => {
                let _ = webview.evaluate_script(&format!("setStatus({})", json!(text)));
            }
            Event::UserEvent(Msg::Done(result)) => {
                let js = match &result {
                    Ok(notes) => format!("done(true, '', {uninstalling}, {})", json!(notes)),
                    Err(e) => format!("done(false, {}, {uninstalling})", json!(e)),
                };
                let _ = webview.evaluate_script(&js);
            }
            _ => {}
        }
    });
}
