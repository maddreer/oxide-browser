//! Sites installed as apps ("Install this site as an app"). Each opens in its own window with a slim title bar,
//! its own taskbar button and icon, and has a Start menu shortcut (Oxide started with `--app=<id>`).

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct SiteApp {
    pub id: String,
    pub name: String,
    pub url: String,
}

pub fn load(dir: &Path) -> Vec<SiteApp> {
    fs::read_to_string(dir.join("apps.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save(dir: &Path, apps: &[SiteApp]) {
    if let Ok(text) = serde_json::to_string_pretty(apps) {
        let _ = fs::write(dir.join("apps.json"), text);
    }
}

pub fn find(dir: &Path, id: &str) -> Option<SiteApp> {
    load(dir).into_iter().find(|a| a.id == id)
}

/// A stable id for a site: its host with dots as dashes (mail.google.com → mail-google-com).
pub fn id_for(url: &str) -> Option<String> {
    let host = url::Url::parse(url).ok()?.host_str()?.trim_start_matches("www.").to_string();
    let id: String = host.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    (!id.is_empty()).then_some(id)
}

/// A name for the app from the page title: the last part, which is usually the site's name
/// ("Inbox (3) - you@gmail.com - Gmail" → "Gmail").
pub fn name_for(title: &str, url: &str) -> String {
    let mut t = title.to_string();
    for sep in [" | ", " \u{2013} ", " \u{2014} ", " · ", " • ", " : "] {
        t = t.replace(sep, " - ");
    }
    let last = t.rsplit(" - ").map(str::trim).find(|s| !s.is_empty()).unwrap_or("").to_string();
    let name: String = last.chars().filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')).take(40).collect();
    if name.trim().is_empty() {
        url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
            .unwrap_or_else(|| "Web app".into())
    } else {
        name.trim().to_string()
    }
}

pub fn icon_png_path(dir: &Path, id: &str) -> PathBuf {
    dir.join("apps").join(format!("{id}.png"))
}

pub fn icon_ico_path(dir: &Path, id: &str) -> PathBuf {
    dir.join("apps").join(format!("{id}.ico"))
}

/// The Start menu shortcut for an app.
pub fn shortcut_path(name: &str) -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft\\Windows\\Start Menu\\Programs\\Oxide Apps")
            .join(format!("{name}.lnk")),
    )
}

/// The site's icon as a PNG (128 px), from Google's favicon service. Runs on a background thread.
pub fn fetch_icon(url: &str) -> Option<Vec<u8>> {
    let host = url::Url::parse(url).ok()?.host_str()?.to_string();
    let resp = ureq::get(&format!("https://www.google.com/s2/favicons?domain={host}&sz=128"))
        .timeout(std::time::Duration::from_secs(10))
        .call()
        .ok()?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut resp.into_reader().take(2_000_000), &mut bytes).ok()?;
    bytes.starts_with(b"\x89PNG").then_some(bytes)
}

use std::io::Read as _;

/// Decodes a PNG to RGBA pixels (for a window icon).
pub fn png_to_rgba(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut decoder = png::Decoder::new(bytes);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    let px = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks(2).flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        _ => return None,
    };
    (rgba.len() == (w * h * 4) as usize).then_some((rgba, w, h))
}

/// An .ico file holding the PNG as it is (Windows Vista and later read PNG icons).
pub fn ico_from_png(png: &[u8], size: u32) -> Vec<u8> {
    let dim = if size >= 256 { 0u8 } else { size as u8 };
    let mut out = Vec::with_capacity(22 + png.len());
    out.extend_from_slice(&[0, 0, 1, 0, 1, 0]); // reserved, type 1 (icon), 1 image
    out.extend_from_slice(&[dim, dim, 0, 0]); // width, height, colors, reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
    out.extend_from_slice(&(png.len() as u32).to_le_bytes());
    out.extend_from_slice(&22u32.to_le_bytes()); // where the image starts
    out.extend_from_slice(png);
    out
}
