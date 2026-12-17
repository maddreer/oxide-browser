//! Chrome themes. A Chrome theme is a folder with a manifest.json whose "theme" section lists
//! colors (frame, toolbar, tab text, …), images (frame, toolbar, new-tab background, …) and a few
//! layout properties. Oxide draws its own tab strip and toolbar in HTML, so applying a theme means
//! turning that section into CSS. Theme images are served from http://oxide.localhost/theme-image/.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use serde_json::Value;

pub struct ThemeInfo {
    /// Folder name inside the themes folder (the Web Store id for store themes).
    pub id: String,
    pub name: String,
    /// Frame and toolbar colors, for a small preview in Settings.
    pub frame: String,
    pub toolbar: String,
}

/// Is this unpacked package a theme?
pub fn is_theme(dir: &Path) -> bool {
    manifest(dir).map(|m| m.get("theme").is_some()).unwrap_or(false)
}

fn manifest(dir: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(dir.join("manifest.json")).ok()?).ok()
}

fn theme_section(dir: &Path) -> Option<Value> {
    manifest(dir)?.get("theme").cloned()
}

pub fn list(themes_dir: &Path) -> Vec<ThemeInfo> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(themes_dir) else { return out };
    for entry in entries.flatten() {
        let dir = entry.path();
        let Some(theme) = theme_section(&dir) else { continue };
        let colors = Colors::from(&theme);
        out.push(ThemeInfo {
            id: entry.file_name().to_string_lossy().into_owned(),
            name: crate::webstore::manifest_name(&dir).unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned()),
            frame: colors.frame.css(),
            toolbar: colors.toolbar.css(),
        });
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

#[derive(Clone, Copy)]
struct Rgba(u8, u8, u8, f32);

impl Rgba {
    fn css(&self) -> String {
        if self.3 >= 1.0 {
            format!("rgb({},{},{})", self.0, self.1, self.2)
        } else {
            format!("rgba({},{},{},{})", self.0, self.1, self.2, self.3)
        }
    }
    /// Perceived brightness, 0..1.
    fn luminance(&self) -> f32 {
        (0.299 * self.0 as f32 + 0.587 * self.1 as f32 + 0.114 * self.2 as f32) / 255.0
    }
    fn is_light(&self) -> bool {
        self.luminance() > 0.6
    }
}

fn parse_color(v: Option<&Value>) -> Option<Rgba> {
    let a = v?.as_array()?;
    let c = |i: usize| a.get(i).and_then(|x| x.as_f64()).map(|x| x.clamp(0.0, 255.0) as u8);
    let alpha = a.get(3).and_then(|x| x.as_f64()).map(|x| x.clamp(0.0, 1.0) as f32).unwrap_or(1.0);
    Some(Rgba(c(0)?, c(1)?, c(2)?, alpha))
}

/// The colors Oxide needs, from the theme or worked out from what the theme does give.
struct Colors {
    frame: Rgba,
    toolbar: Rgba,
    tab_text: Rgba,
    tab_background_text: Rgba,
    bookmark_text: Rgba,
    icon: Rgba,
    omnibox_background: Rgba,
    omnibox_text: Rgba,
    ntp_background: Rgba,
    ntp_text: Rgba,
    ntp_link: Rgba,
}

impl Colors {
    fn from(theme: &Value) -> Self {
        let colors = theme.get("colors");
        let get = |key: &str| parse_color(colors.and_then(|c| c.get(key)));
        let has_frame_image = theme.pointer("/images/theme_frame").is_some();

        let frame = get("frame").unwrap_or(if has_frame_image { Rgba(40, 40, 46, 1.0) } else { Rgba(18, 19, 23, 1.0) });
        let toolbar = get("toolbar").unwrap_or(Rgba(27, 28, 33, 1.0));
        let on = |bg: Rgba| if bg.is_light() { Rgba(32, 33, 36, 1.0) } else { Rgba(232, 234, 237, 1.0) };
        let tab_text = get("tab_text").unwrap_or(on(toolbar));
        let tab_background_text = get("tab_background_text").or(get("tab_text")).unwrap_or(on(frame));
        let bookmark_text = get("bookmark_text").unwrap_or(tab_text);
        let icon = get("toolbar_button_icon").unwrap_or(if toolbar.is_light() { Rgba(60, 64, 67, 1.0) } else { Rgba(210, 212, 220, 1.0) });
        let omnibox_background = get("omnibox_background").unwrap_or(if toolbar.is_light() {
            Rgba(241, 243, 244, 1.0)
        } else {
            Rgba(
                (toolbar.0 as f32 * 0.6) as u8,
                (toolbar.1 as f32 * 0.6) as u8,
                (toolbar.2 as f32 * 0.6) as u8,
                1.0,
            )
        });
        let omnibox_text = get("omnibox_text").unwrap_or(on(omnibox_background));
        let ntp_background = get("ntp_background").unwrap_or(Rgba(23, 24, 28, 1.0));
        let ntp_text = get("ntp_text").unwrap_or(on(ntp_background));
        let ntp_link = get("ntp_link").unwrap_or(ntp_text);
        Colors {
            frame,
            toolbar,
            tab_text,
            tab_background_text,
            bookmark_text,
            icon,
            omnibox_background,
            omnibox_text,
            ntp_background,
            ntp_text,
            ntp_link,
        }
    }
}

/// URL of one of the theme's images, if the theme has it and the file exists.
fn image_url(dir: &Path, theme: &Value, key: &str, version: &str) -> Option<String> {
    let rel = theme.pointer(&format!("/images/{key}"))?.as_str()?;
    safe_path(dir, rel)?;
    Some(format!(
        "url(\"{}theme-image/{}?v={version}\")",
        crate::pages::INTERNAL_PREFIX,
        rel.replace('\\', "/").replace('"', "")
    ))
}

/// Resolves a path from the manifest inside the theme folder; refuses anything that would leave it.
pub fn safe_path(dir: &Path, rel: &str) -> Option<PathBuf> {
    let rel = Path::new(rel.trim_start_matches(['/', '\\']));
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let path = dir.join(rel);
    path.is_file().then_some(path)
}

pub fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).as_deref() {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// CSS for the tab strip and toolbar. Empty for the default Oxide look.
pub fn toolbar_css(dir: Option<&Path>, version: &str) -> String {
    let Some(dir) = dir else { return String::new() };
    let Some(theme) = theme_section(dir) else { return String::new() };
    let c = Colors::from(&theme);
    let img = |key: &str| image_url(dir, &theme, key, version);
    let frame_img = img("theme_frame").map(|u| format!(" {u} left top repeat")).unwrap_or_default();
    // Like Chrome, the toolbar image runs continuously behind the active tab and the toolbar.
    let toolbar_img = img("theme_toolbar").map(|u| format!(" {u} left 4px repeat fixed")).unwrap_or_default();
    let tab_img = img("theme_tab_background").map(|u| format!("background: {u} left top repeat fixed;")).unwrap_or_default();
    let hover = if c.toolbar.is_light() { "rgba(0,0,0,.08)" } else { "rgba(255,255,255,.1)" };
    let frame_hover = if c.frame.is_light() { "rgba(0,0,0,.08)" } else { "rgba(255,255,255,.12)" };
    let border = if c.toolbar.is_light() { "rgba(0,0,0,.12)" } else { "rgba(255,255,255,.08)" };
    format!(
        r#"
body {{ background: {tb}{toolbar_img}; }}
#tabs {{ background: {frame}{frame_img}; }}
.tab {{ color: {tbt}; {tab_img} }}
.tab:hover {{ background-color: {frame_hover}; }}
.tab.active {{ background: {tb}{toolbar_img}; color: {tt}; }}
#newtab, .cap {{ color: {tbt}; }}
#newtab:hover, .cap:hover {{ background: {frame_hover}; }}
.cap#wclose:hover {{ background: #c42b1c; color: #fff; }}
#nav, #bbar {{ background: {tb}{toolbar_img}; border-bottom-color: {border}; }}
.b {{ color: {icon}; }}
.b:hover:not(:disabled), #bbar a:hover {{ background: {hover}; }}
#addr {{ background: {ob}; color: {ot}; }}
#addr::placeholder {{ color: {ot}; opacity: .6; }}
#addr:focus {{ background: {ob}; }}
#bbar a, #bbar .empty {{ color: {bt}; }}
.sep {{ background: {border}; }}
"#,
        tb = c.toolbar.css(),
        frame = c.frame.css(),
        tbt = c.tab_background_text.css(),
        tt = c.tab_text.css(),
        icon = c.icon.css(),
        ob = c.omnibox_background.css(),
        ot = c.omnibox_text.css(),
        bt = c.bookmark_text.css(),
    )
}

/// CSS for the New Tab page. Empty for the default Oxide look.
pub fn ntp_css(dir: Option<&Path>, version: &str) -> String {
    let Some(dir) = dir else { return String::new() };
    let Some(theme) = theme_section(dir) else { return String::new() };
    let c = Colors::from(&theme);
    let props = theme.get("properties");
    let prop = |key: &str| props.and_then(|p| p.get(key)).and_then(|v| v.as_str()).map(|s| s.to_lowercase());
    let background = match image_url(dir, &theme, "theme_ntp_background", version) {
        Some(url) => {
            let align = prop("ntp_background_alignment").unwrap_or_else(|| "center".into());
            let repeat = prop("ntp_background_repeat").unwrap_or_else(|| "no-repeat".into());
            // Chrome doesn't scale the picture; covering the page looks better on large screens.
            let size = if repeat == "no-repeat" { "cover" } else { "auto" };
            format!("{} {url} {align} / {size} {repeat} fixed", c.ntp_background.css())
        }
        None => c.ntp_background.css(),
    };
    // The boxes on the page follow the background: dark glass on dark themes, light glass on light ones.
    let glass = if c.ntp_background.is_light() { "rgba(255,255,255,.6)" } else { "rgba(0,0,0,.45)" };
    let edge = if c.ntp_background.is_light() { "rgba(0,0,0,.12)" } else { "rgba(255,255,255,.14)" };
    format!(
        r#"
body {{ background: {background}; color: {text}; }}
.hero h1, .hero p {{ color: {text}; text-shadow: 0 1px 12px rgba(0,0,0,.35); }}
.tile, .widget {{ background: {glass}; color: {text}; border-color: {edge}; backdrop-filter: blur(8px); }}
.widget .dim {{ color: {text}; opacity: .75; }}
.tile:hover {{ background: {glass}; filter: brightness(1.15); }}
.hero input {{ background: {glass}; color: {text}; border-color: {edge}; backdrop-filter: blur(8px); }}
.hero input::placeholder {{ color: {text}; opacity: .75; }}
a {{ color: {link}; }}
"#,
        text = c.ntp_text.css(),
        link = c.ntp_link.css(),
        edge = edge,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_to_css() {
        let dir = std::env::temp_dir().join("oxide-theme-test/abc");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("images")).unwrap();
        fs::write(dir.join("images/frame.png"), b"png").unwrap();
        fs::write(
            dir.join("manifest.json"),
            r#"{"name":"Ocean","manifest_version":3,"version":"1","theme":{
                "images":{"theme_frame":"images/frame.png","theme_ntp_background":"../../etc/passwd"},
                "colors":{"frame":[10,40,90],"toolbar":[240,240,250],"tab_text":[0,0,0],"ntp_background":[0,30,60]},
                "properties":{"ntp_background_alignment":"bottom"}}}"#,
        )
        .unwrap();
        assert!(is_theme(&dir));
        let css = toolbar_css(Some(&dir), "1");
        assert!(css.contains("rgb(10,40,90)"), "{css}");
        assert!(css.contains("theme-image/images/frame.png"));
        // Light toolbar: dark icons and a light address bar.
        assert!(css.contains(".b { color: rgb(60,64,67)"));
        // An image path that leaves the theme folder is ignored.
        let ntp = ntp_css(Some(&dir), "1");
        assert!(!ntp.contains("passwd") && ntp.contains("rgb(0,30,60)"));
        assert!(safe_path(&dir, "../x").is_none() && safe_path(&dir, "images/frame.png").is_some());
        let list = list(dir.parent().unwrap());
        assert_eq!(list[0].name, "Ocean");
        assert_eq!(toolbar_css(None, "1"), "");
    }
}
