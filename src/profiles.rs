//! Profiles: separate setups (for example Work and Personal), each with its own cookies, history, bookmarks,
//! passwords, extensions and settings. Each profile is its own data folder; the first ("default") profile is the
//! main Oxide data folder and the others live in its `Profiles` folder. A profile runs as its own copy of Oxide,
//! started with `--profile=<name>`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const COLORS: &[&str] = &["#5b8cff", "#ff7a45", "#4cd68a", "#c77dff", "#ff5c8a", "#ffc94d", "#3ec7d8", "#9aa0ad"];

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub color: String,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct File {
    /// What the default profile is called and its color.
    default_name: String,
    default_color: String,
    profiles: Vec<Profile>,
}

impl Default for File {
    fn default() -> Self {
        Self { default_name: "Personal".into(), default_color: COLORS[0].into(), profiles: vec![] }
    }
}

/// Keeps a name safe as a folder name: letters, digits, spaces, - and _, at most 30 characters.
pub fn clean_name(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .take(30)
        .collect();
    s.trim().to_string()
}

/// The profile this copy of Oxide runs (empty: the default profile).
pub fn current() -> String {
    std::env::args()
        .find_map(|a| a.strip_prefix("--profile=").map(clean_name))
        .unwrap_or_default()
}

/// The data folder of a profile, given the main data folder.
pub fn dir_for(root: &Path, name: &str) -> PathBuf {
    if name.is_empty() {
        root.to_path_buf()
    } else {
        root.join("Profiles").join(name)
    }
}

fn load(root: &Path) -> File {
    fs::read_to_string(root.join("profiles.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(root: &Path, file: &File) {
    if let Ok(text) = serde_json::to_string_pretty(file) {
        let _ = fs::write(root.join("profiles.json"), text);
    }
}

/// Name and color of a profile ("" = default).
pub fn info(root: &Path, name: &str) -> Profile {
    let file = load(root);
    if name.is_empty() {
        return Profile { name: file.default_name, color: file.default_color };
    }
    file.profiles
        .iter()
        .find(|p| p.name == name)
        .cloned()
        .unwrap_or_else(|| Profile { name: name.to_string(), color: COLORS[1].into() })
}

/// All profiles, for the profile menu. `id` is what `--profile=` takes ("" for the default).
pub fn list(root: &Path, current: &str) -> Vec<Value> {
    let file = load(root);
    let mut out = vec![json!({"id": "", "name": file.default_name, "color": file.default_color, "current": current.is_empty()})];
    for p in &file.profiles {
        out.push(json!({"id": p.name, "name": p.name, "color": p.color, "current": p.name == current}));
    }
    out
}

pub fn add(root: &Path, name: &str, color: &str) -> Result<String, String> {
    let name = clean_name(name);
    if name.is_empty() {
        return Err("Give the profile a name.".into());
    }
    let mut file = load(root);
    if name.eq_ignore_ascii_case(&file.default_name) || file.profiles.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
        return Err("There's already a profile with that name.".into());
    }
    let color = if COLORS.contains(&color) { color.to_string() } else { COLORS[(file.profiles.len() + 1) % COLORS.len()].into() };
    fs::create_dir_all(dir_for(root, &name)).map_err(|e| format!("Couldn't make the profile folder ({e})."))?;
    file.profiles.push(Profile { name: name.clone(), color });
    save(root, &file);
    Ok(name)
}

/// Renames the default profile (the others' names are their folder names) or recolors any profile.
pub fn set_default_name(root: &Path, name: &str) {
    let name = clean_name(name);
    if name.is_empty() {
        return;
    }
    let mut file = load(root);
    file.default_name = name;
    save(root, &file);
}

/// Removes a profile from the list and deletes its data folder (its cookies, history, passwords…).
pub fn remove(root: &Path, name: &str) {
    let name = clean_name(name);
    if name.is_empty() {
        return;
    }
    let mut file = load(root);
    file.profiles.retain(|p| p.name != name);
    save(root, &file);
    let _ = fs::remove_dir_all(dir_for(root, &name));
}

/// The command-line arguments that start this same profile again.
pub fn relaunch_args() -> Vec<String> {
    let name = current();
    if name.is_empty() { vec![] } else { vec![format!("--profile={name}")] }
}

/// Opens a profile in its own copy of Oxide (or brings it to the front if it's already open).
pub fn launch(name: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let mut cmd = std::process::Command::new(exe);
        let name = clean_name(name);
        if !name.is_empty() {
            cmd.arg(format!("--profile={name}"));
        }
        let _ = cmd.spawn();
    }
}
