//! Importing bookmarks, history and extensions from other browsers installed on this PC.
//! Chromium browsers (Chrome, Edge, Brave, Vivaldi, Opera, Chromium) and Firefox are supported.
//! Passwords and cookies are not imported.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use crate::storage::{Bookmark, HistoryEntry};

const MAX_HISTORY: usize = 5000;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Chromium,
    Firefox,
}

pub struct FoundExtension {
    pub id: String,
    pub name: String,
    /// A Chrome theme rather than an extension.
    pub is_theme: bool,
    /// The theme this Chrome profile is using.
    pub active_theme: bool,
    /// The installed version's folder (has manifest.json).
    pub dir: PathBuf,
}

pub struct Profile {
    pub browser: String,
    pub name: String,
    pub dir: PathBuf,
    pub kind: Kind,
    /// None when counting would be slow (Firefox).
    pub bookmark_count: Option<usize>,
    pub extensions: Vec<FoundExtension>,
}

pub struct ImportRequest {
    pub profile_dir: PathBuf,
    pub bookmarks: bool,
    pub history: bool,
    pub extension_ids: Vec<String>,
}

#[derive(Default)]
pub struct ImportResult {
    pub bookmarks: Vec<Bookmark>,
    pub history: Vec<HistoryEntry>,
    /// Extension folders copied into the extensions folder, ready to load.
    pub extensions: Vec<PathBuf>,
    /// Theme folders copied into the themes folder; the profile's active theme first.
    pub themes: Vec<String>,
    pub messages: Vec<String>,
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

/// Chromium-based browsers: (name, folder that holds profiles, whether the folder is itself the profile).
fn chromium_browsers() -> Vec<(&'static str, PathBuf, bool)> {
    let mut list = Vec::new();
    if let Some(local) = env_dir("LOCALAPPDATA") {
        list.push(("Google Chrome", local.join("Google").join("Chrome").join("User Data"), false));
        list.push(("Microsoft Edge", local.join("Microsoft").join("Edge").join("User Data"), false));
        list.push(("Brave", local.join("BraveSoftware").join("Brave-Browser").join("User Data"), false));
        list.push(("Vivaldi", local.join("Vivaldi").join("User Data"), false));
        list.push(("Chromium", local.join("Chromium").join("User Data"), false));
    }
    if let Some(roaming) = env_dir("APPDATA") {
        list.push(("Opera", roaming.join("Opera Software").join("Opera Stable"), true));
        list.push(("Opera GX", roaming.join("Opera Software").join("Opera GX Stable"), true));
    }
    list
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// Profile folders and their display names from Chromium's "Local State" file.
fn chromium_profiles(user_data: &Path) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let names = read_json(&user_data.join("Local State"))
        .and_then(|v| v.pointer("/profile/info_cache").cloned())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mut seen = HashSet::new();
    for (dir_name, info) in &names {
        let dir = user_data.join(dir_name);
        if dir.is_dir() {
            let name = info.get("name").and_then(|n| n.as_str()).unwrap_or(dir_name).to_string();
            seen.insert(dir_name.clone());
            found.push((dir, name));
        }
    }
    // Profiles missing from Local State.
    if let Ok(entries) = fs::read_dir(user_data) {
        for entry in entries.flatten() {
            let dir_name = entry.file_name().to_string_lossy().into_owned();
            let is_profile = dir_name == "Default" || dir_name.starts_with("Profile ");
            if is_profile && !seen.contains(&dir_name) && entry.path().join("Preferences").is_file() {
                found.push((entry.path(), dir_name));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn collect_chromium_bookmarks(node: &serde_json::Value, out: &mut Vec<Bookmark>) {
    match node.get("type").and_then(|t| t.as_str()) {
        Some("url") => {
            let url = node.get("url").and_then(|u| u.as_str()).unwrap_or("");
            if url.starts_with("http://") || url.starts_with("https://") {
                let title = node.get("name").and_then(|n| n.as_str()).unwrap_or(url);
                out.push(Bookmark { url: url.into(), title: title.into() });
            }
        }
        _ => {
            if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
                for child in children {
                    collect_chromium_bookmarks(child, out);
                }
            }
        }
    }
}

fn chromium_bookmarks(profile: &Path) -> Vec<Bookmark> {
    let mut out = Vec::new();
    if let Some(roots) = read_json(&profile.join("Bookmarks")).and_then(|v| v.get("roots").cloned()) {
        for key in ["bookmark_bar", "other", "synced"] {
            if let Some(root) = roots.get(key) {
                collect_chromium_bookmarks(root, &mut out);
            }
        }
    }
    out
}

/// Resolves "__MSG_name__" style names from an extension's locales.
fn extension_name(dir: &Path) -> Option<String> {
    crate::webstore::manifest_name(dir)
}

fn chromium_extensions(profile: &Path) -> Vec<FoundExtension> {
    let mut out = Vec::new();
    let active = read_json(&profile.join("Preferences"))
        .and_then(|v| v.pointer("/extensions/theme/id").and_then(|i| i.as_str()).map(String::from));
    let Ok(entries) = fs::read_dir(profile.join("Extensions")) else { return out };
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().into_owned();
        if id.len() != 32 || !id.bytes().all(|b| (b'a'..=b'p').contains(&b)) {
            continue;
        }
        // Use the newest installed version that has a manifest.
        let mut versions: Vec<PathBuf> = fs::read_dir(entry.path())
            .map(|v| v.flatten().map(|e| e.path()).filter(|p| p.join("manifest.json").is_file()).collect())
            .unwrap_or_default();
        versions.sort();
        let Some(dir) = versions.pop() else { continue };
        // Chrome apps can't run in Oxide. Themes are applied by Oxide itself.
        let is_theme = crate::themes::is_theme(&dir);
        if !is_theme && crate::webstore::unsupported_reason(&dir).is_some() {
            continue;
        }
        let name = extension_name(&dir).unwrap_or_else(|| id.clone());
        let active_theme = is_theme && active.as_deref() == Some(id.as_str());
        out.push(FoundExtension { id, name, is_theme, active_theme, dir });
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

fn firefox_profiles() -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let Some(roaming) = env_dir("APPDATA") else { return found };
    let root = roaming.join("Mozilla").join("Firefox").join("Profiles");
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            if entry.path().join("places.sqlite").is_file() {
                let raw = entry.file_name().to_string_lossy().into_owned();
                // Folder names look like "abcd1234.default-release".
                let name = raw.split_once('.').map(|(_, n)| n.to_string()).unwrap_or(raw);
                found.push((entry.path(), name));
            }
        }
    }
    found.sort();
    found
}

/// Finds every browser profile on this PC that has something to import.
pub fn detect() -> Vec<Profile> {
    let mut profiles = Vec::new();
    for (browser, root, root_is_profile) in chromium_browsers() {
        if !root.is_dir() {
            continue;
        }
        let list = if root_is_profile { vec![(root.clone(), "Default".to_string())] } else { chromium_profiles(&root) };
        for (dir, name) in list {
            let bookmarks = chromium_bookmarks(&dir).len();
            let extensions = chromium_extensions(&dir);
            if bookmarks == 0 && extensions.is_empty() && !dir.join("History").is_file() {
                continue;
            }
            profiles.push(Profile {
                browser: browser.to_string(),
                name,
                dir,
                kind: Kind::Chromium,
                bookmark_count: Some(bookmarks),
                extensions,
            });
        }
    }
    for (dir, name) in firefox_profiles() {
        profiles.push(Profile {
            browser: "Firefox".into(),
            name,
            dir,
            kind: Kind::Firefox,
            bookmark_count: None,
            extensions: vec![],
        });
    }
    profiles
}

/// The browser keeps its database locked while it runs, so work on a copy.
fn copy_database(src: &Path, work_dir: &Path, name: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(work_dir).map_err(|e| e.to_string())?;
    let dest = work_dir.join(name);
    fs::copy(src, &dest).map_err(|_| "it's in use (close that browser and try again)".to_string())?;
    // Firefox keeps recent changes in a separate -wal file.
    let wal = src.with_file_name(format!("{}-wal", src.file_name().unwrap().to_string_lossy()));
    let dest_wal = work_dir.join(format!("{name}-wal"));
    let _ = fs::remove_file(&dest_wal);
    if wal.is_file() {
        let _ = fs::copy(&wal, &dest_wal);
    }
    Ok(dest)
}

fn open_db(path: &Path) -> Result<rusqlite::Connection, String> {
    rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| e.to_string())
}

/// Chromium stores visit times as microseconds since 1601.
fn chromium_time(t: i64) -> u64 {
    (t / 1_000_000 - 11_644_473_600).max(0) as u64
}

fn chromium_history(profile: &Path, work_dir: &Path) -> Result<Vec<HistoryEntry>, String> {
    let db = copy_database(&profile.join("History"), work_dir, "chromium-history.sqlite")?;
    let conn = open_db(&db)?;
    let mut stmt = conn
        .prepare("SELECT url, title, last_visit_time FROM urls WHERE url LIKE 'http%' ORDER BY last_visit_time DESC LIMIT ?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([MAX_HISTORY as i64], |r| {
            Ok(HistoryEntry {
                url: r.get(0)?,
                title: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                time: chromium_time(r.get(2)?),
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

fn firefox_bookmarks(conn: &rusqlite::Connection) -> Result<Vec<Bookmark>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT p.url, COALESCE(b.title, p.title, p.url) FROM moz_bookmarks b JOIN moz_places p ON b.fk = p.id \
             WHERE b.type = 1 AND p.url LIKE 'http%' ORDER BY b.position",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok(Bookmark { url: r.get(0)?, title: r.get(1)? }))
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

fn firefox_history(conn: &rusqlite::Connection) -> Result<Vec<HistoryEntry>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT url, title, last_visit_date FROM moz_places WHERE last_visit_date IS NOT NULL \
             AND url LIKE 'http%' ORDER BY last_visit_date DESC LIMIT ?1",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([MAX_HISTORY as i64], |r| {
            Ok(HistoryEntry {
                url: r.get(0)?,
                title: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                // Microseconds since 1970.
                time: (r.get::<_, i64>(2)? / 1_000_000).max(0) as u64,
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

fn copy_dir(src: &Path, dest: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dest.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Copies an installed extension into Oxide's extensions folder, ready to load.
fn copy_extension(ext: &FoundExtension, ext_dir: &Path) -> Result<PathBuf, String> {
    let dest = ext_dir.join(&ext.id);
    if dest.exists() {
        // Replacing the files of an extension that's running can crash the browser.
        return Err("it's already installed in Oxide".into());
    }
    copy_dir(&ext.dir, &dest).map_err(|e| e.to_string())?;
    // Chromium refuses to load an unpacked extension with the store's signature folder.
    let _ = fs::remove_dir_all(dest.join("_metadata"));
    Ok(dest)
}

/// Does the import. Slow parts (databases, copying) run here, so call it off the UI thread.
pub fn run(request: &ImportRequest, ext_dir: &Path, themes_dir: &Path, work_dir: &Path) -> ImportResult {
    let mut result = ImportResult::default();
    let Some(profile) = detect().into_iter().find(|p| p.dir == request.profile_dir) else {
        result.messages.push("That browser profile wasn't found.".into());
        return result;
    };
    let label = format!("{} ({})", profile.browser, profile.name);

    match profile.kind {
        Kind::Chromium => {
            if request.bookmarks {
                result.bookmarks = chromium_bookmarks(&profile.dir);
            }
            if request.history {
                match chromium_history(&profile.dir, work_dir) {
                    Ok(h) => result.history = h,
                    Err(e) => result.messages.push(format!("History from {label} wasn't imported: {e}.")),
                }
            }
        }
        Kind::Firefox => {
            if request.bookmarks || request.history {
                match copy_database(&profile.dir.join("places.sqlite"), work_dir, "firefox-places.sqlite").and_then(|db| open_db(&db)) {
                    Ok(conn) => {
                        if request.bookmarks {
                            match firefox_bookmarks(&conn) {
                                Ok(b) => result.bookmarks = b,
                                Err(e) => result.messages.push(format!("Bookmarks from {label} weren't imported: {e}.")),
                            }
                        }
                        if request.history {
                            match firefox_history(&conn) {
                                Ok(h) => result.history = h,
                                Err(e) => result.messages.push(format!("History from {label} wasn't imported: {e}.")),
                            }
                        }
                    }
                    Err(e) => result.messages.push(format!("Nothing was imported from {label}: {e}.")),
                }
            }
        }
    }

    let wanted: HashSet<&String> = request.extension_ids.iter().collect();
    let mut chosen: Vec<&FoundExtension> = profile.extensions.iter().filter(|e| wanted.contains(&e.id)).collect();
    chosen.sort_by_key(|e| !e.active_theme);
    for ext in chosen {
        if ext.is_theme {
            let dest = themes_dir.join(&ext.id);
            let _ = fs::remove_dir_all(&dest);
            match copy_dir(&ext.dir, &dest) {
                Ok(()) => {
                    let _ = fs::remove_dir_all(dest.join("_metadata"));
                    result.themes.push(ext.id.clone());
                }
                Err(e) => result.messages.push(format!("The {} theme wasn't copied: {e}", ext.name)),
            }
            continue;
        }
        match copy_extension(ext, ext_dir) {
            Ok(path) => result.extensions.push(path),
            Err(e) => result.messages.push(format!("{} wasn't copied: {e}", ext.name)),
        }
    }
    let _ = fs::remove_dir_all(work_dir);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> PathBuf {
        let base = std::env::temp_dir().join("oxide-import-test");
        let _ = fs::remove_dir_all(&base);
        let local = base.join("local");
        let roaming = base.join("roaming");
        std::env::set_var("LOCALAPPDATA", &local);
        std::env::set_var("APPDATA", &roaming);

        // A Chrome profile with bookmarks, history and one extension.
        let ud = local.join("Google/Chrome/User Data");
        let prof = ud.join("Default");
        fs::create_dir_all(&prof).unwrap();
        fs::write(ud.join("Local State"), r#"{"profile":{"info_cache":{"Default":{"name":"Mike"}}}}"#).unwrap();
        fs::write(prof.join("Preferences"), "{}").unwrap();
        fs::write(
            prof.join("Bookmarks"),
            r#"{"roots":{"bookmark_bar":{"type":"folder","children":[
                {"type":"url","name":"Rust","url":"https://www.rust-lang.org/"},
                {"type":"folder","name":"Games","children":[{"type":"url","name":"Steam","url":"https://store.steampowered.com/"}]},
                {"type":"url","name":"Settings","url":"chrome://settings"}]},
              "other":{"type":"folder","children":[]}}}"#,
        )
        .unwrap();
        let conn = rusqlite::Connection::open(prof.join("History")).unwrap();
        conn.execute_batch(
            "CREATE TABLE urls(id INTEGER PRIMARY KEY, url TEXT, title TEXT, last_visit_time INTEGER);
             INSERT INTO urls(url,title,last_visit_time) VALUES('https://youtube.com/','YouTube',13400000000000000);
             INSERT INTO urls(url,title,last_visit_time) VALUES('chrome://newtab','',13400000000000001);",
        )
        .unwrap();
        drop(conn);
        let ext = prof.join("Extensions/eimadpbcbfnmbkopoojfekhnkhdbieeh/4.9.1_0");
        fs::create_dir_all(ext.join("_metadata")).unwrap();
        fs::write(ext.join("manifest.json"), r#"{"name":"Dark Reader","manifest_version":3,"version":"4.9.1"}"#).unwrap();

        let theme = prof.join("Extensions/hgoflmajhinnohnhkfeggflmmppiilck/1.0_0");
        fs::create_dir_all(&theme).unwrap();
        fs::write(theme.join("manifest.json"), r#"{"name":"Black blue shards","manifest_version":3,"version":"1","theme":{}}"#).unwrap();

        // A Firefox profile.
        let ff = roaming.join("Mozilla/Firefox/Profiles/abc123.default-release");
        fs::create_dir_all(&ff).unwrap();
        let conn = rusqlite::Connection::open(ff.join("places.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE moz_places(id INTEGER PRIMARY KEY, url TEXT, title TEXT, last_visit_date INTEGER);
             CREATE TABLE moz_bookmarks(id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER, title TEXT, position INTEGER);
             INSERT INTO moz_places VALUES(1,'https://github.com/','GitHub',1765000000000000);
             INSERT INTO moz_bookmarks VALUES(1,1,1,'GitHub',0);",
        )
        .unwrap();
        base
    }

    #[test]
    fn detects_and_imports() {
        let base = setup();
        let profiles = detect();
        assert_eq!(profiles.len(), 2);
        let chrome = &profiles[0];
        assert_eq!((chrome.browser.as_str(), chrome.name.as_str()), ("Google Chrome", "Mike"));
        assert_eq!(chrome.bookmark_count, Some(2));
        assert_eq!(chrome.extensions.len(), 2, "themes are listed too");
        assert_eq!(chrome.extensions[0].name, "Black blue shards");
        assert!(chrome.extensions[0].is_theme);
        assert_eq!(chrome.extensions[1].name, "Dark Reader");

        let ext_dir = base.join("ext");
        fs::create_dir_all(&ext_dir).unwrap();
        let r = run(
            &ImportRequest {
                profile_dir: chrome.dir.clone(),
                bookmarks: true,
                history: true,
                extension_ids: vec!["eimadpbcbfnmbkopoojfekhnkhdbieeh".into(), "hgoflmajhinnohnhkfeggflmmppiilck".into()],
            },
            &ext_dir,
            &base.join("themes"),
            &base.join("work"),
        );
        assert_eq!(r.themes, vec!["hgoflmajhinnohnhkfeggflmmppiilck".to_string()]);
        assert!(base.join("themes/hgoflmajhinnohnhkfeggflmmppiilck/manifest.json").is_file());
        assert!(r.messages.is_empty(), "{:?}", r.messages);
        assert_eq!(r.bookmarks.len(), 2);
        assert_eq!(r.history.len(), 1);
        assert_eq!(r.history[0].time, 13400000000 - 11644473600);
        assert!(r.extensions[0].join("manifest.json").is_file());
        assert!(!r.extensions[0].join("_metadata").exists());

        let ff = &profiles[1];
        assert_eq!((ff.browser.as_str(), ff.name.as_str()), ("Firefox", "default-release"));
        let r = run(
            &ImportRequest { profile_dir: ff.dir.clone(), bookmarks: true, history: true, extension_ids: vec![] },
            &ext_dir,
            &base.join("themes"),
            &base.join("work"),
        );
        assert!(r.messages.is_empty(), "{:?}", r.messages);
        assert_eq!(r.bookmarks[0].url, "https://github.com/");
        assert_eq!(r.history[0].time, 1765000000);
    }
}
