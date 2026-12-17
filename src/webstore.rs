//! Installing extensions from the Chrome Web Store: find the extension id, download the .crx
//! from Google's update service, and unpack it into the extensions folder.

use std::{
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    time::Duration,
};

/// Chrome version reported to the Web Store. Extensions that need a newer Chrome are refused by the store.
const CHROME_VERSION: &str = "143.0.0.0";

fn is_extension_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// The extension id if `url` is an extension's page on the Chrome Web Store.
pub fn store_page_id(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    let on_store = host == "chromewebstore.google.com"
        || (host == "chrome.google.com" && parsed.path().starts_with("/webstore"));
    if !on_store {
        return None;
    }
    let mut segments: Vec<&str> = parsed.path_segments()?.collect();
    if !segments.contains(&"detail") {
        return None;
    }
    segments.retain(|s| !s.is_empty());
    segments.into_iter().rev().find(|s| is_extension_id(s)).map(String::from)
}

/// Accepts a Web Store link or a bare extension id.
pub fn parse_id(text: &str) -> Option<String> {
    let text = text.trim();
    if is_extension_id(text) {
        return Some(text.to_string());
    }
    if let Some(id) = store_page_id(text) {
        return Some(id);
    }
    // A link with "https://" missing, or some other form: look for any 32-letter id in it.
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .find(|part| is_extension_id(part))
        .map(String::from)
}

/// Strips the CRX header and returns the zip archive inside it.
pub fn crx_to_zip(data: &[u8]) -> Result<&[u8], String> {
    let u32_at = |i: usize| -> Result<usize, String> {
        data.get(i..i + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or_else(|| "the download is too short".to_string())
    };
    if data.starts_with(b"PK\x03\x04") {
        return Ok(data); // already a plain zip
    }
    if !data.starts_with(b"Cr24") {
        return Err("the store didn't return an extension file".into());
    }
    let start = match u32_at(4)? {
        3 => 12 + u32_at(8)?,
        2 => 16 + u32_at(8)? + u32_at(12)?,
        v => return Err(format!("unsupported extension file version {v}")),
    };
    data.get(start..).ok_or_else(|| "the extension file is damaged".to_string())
}

/// Unpacks the zip into `dest` (replacing what's there).
pub fn unpack(zip_bytes: &[u8], dest: &Path) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| e.to_string())?;
    if dest.exists() {
        fs::remove_dir_all(dest).map_err(|e| e.to_string())?;
    }
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        // enclosed_name rejects paths that would escape the folder ("../").
        let Some(relative) = file.enclosed_name() else { continue };
        let path = dest.join(relative);
        if file.is_dir() {
            fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        fs::write(&path, bytes).map_err(|e| e.to_string())?;
    }
    // The store's signature folder; Chromium refuses to load an unpacked extension that has it.
    let _ = fs::remove_dir_all(dest.join("_metadata"));
    if !dest.join("manifest.json").is_file() {
        return Err("the extension has no manifest.json".into());
    }
    Ok(())
}

/// Downloads extension `id` from the Chrome Web Store into `ext_dir/<id>`. Blocking.
pub fn download_and_unpack(id: &str, ext_dir: &Path) -> Result<PathBuf, String> {
    let url = format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&prodversion={CHROME_VERSION}\
         &acceptformat=crx2,crx3&x=id%3D{id}%26uc"
    );
    let response = ureq::get(&url)
        .timeout(Duration::from_secs(60))
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    if response.status() == 204 {
        return Err("the Web Store has no download for this extension (it may not exist or not support this browser)".into());
    }
    let mut data = Vec::new();
    response
        .into_reader()
        .take(200 * 1024 * 1024)
        .read_to_end(&mut data)
        .map_err(|e| format!("download failed: {e}"))?;
    let zip = crx_to_zip(&data)?;
    let dest = ext_dir.join(id);
    unpack(zip, &dest)?;
    // Themes are applied by Oxide itself (see themes.rs); Chrome apps can't run at all.
    if !crate::themes::is_theme(&dest) {
        if let Some(reason) = unsupported_reason(&dest) {
            let _ = fs::remove_dir_all(&dest);
            return Err(format!("Not installed: {reason}"));
        }
    }
    Ok(dest)
}

/// Why this package can't run in Oxide, if it can't: Chrome themes and Chrome apps aren't extensions,
/// and WebView2 crashes or refuses to load them.
pub fn unsupported_reason(dir: &Path) -> Option<&'static str> {
    let manifest: serde_json::Value = serde_json::from_str(&fs::read_to_string(dir.join("manifest.json")).ok()?).ok()?;
    if manifest.get("theme").is_some() {
        Some("it's a Chrome theme, and Oxide can't use Chrome themes")
    } else if manifest.get("app").is_some() {
        Some("it's a Chrome app, not an extension, so it can't run in Oxide")
    } else {
        None
    }
}

/// The extension's display name from its manifest (resolving "__MSG_name__" from its locales).
pub fn manifest_name(dir: &Path) -> Option<String> {
    let manifest: serde_json::Value = serde_json::from_str(&fs::read_to_string(dir.join("manifest.json")).ok()?).ok()?;
    let name = manifest.get("name")?.as_str()?.to_string();
    let Some(key) = name.strip_prefix("__MSG_").and_then(|n| n.strip_suffix("__")) else {
        return Some(name);
    };
    let locale = manifest.get("default_locale").and_then(|v| v.as_str()).unwrap_or("en");
    for loc in [locale, "en", "en_US"] {
        let path = dir.join("_locales").join(loc).join("messages.json");
        if let Ok(text) = fs::read_to_string(path) {
            if let Ok(messages) = serde_json::from_str::<serde_json::Value>(&text) {
                // Message keys are case-insensitive.
                if let Some(obj) = messages.as_object() {
                    for (k, v) in obj {
                        if k.eq_ignore_ascii_case(key) {
                            if let Some(m) = v.get("message").and_then(|m| m.as_str()) {
                                return Some(m.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const ID: &str = "cjpalhdlnbpafiamejdnhcphjbkeiagm";

    #[test]
    fn ids() {
        assert_eq!(store_page_id(&format!("https://chromewebstore.google.com/detail/ublock-origin/{ID}")).as_deref(), Some(ID));
        assert_eq!(store_page_id(&format!("https://chromewebstore.google.com/detail/{ID}?hl=en")).as_deref(), Some(ID));
        assert_eq!(store_page_id(&format!("https://chrome.google.com/webstore/detail/x/{ID}")).as_deref(), Some(ID));
        assert_eq!(store_page_id("https://chromewebstore.google.com/category/extensions"), None);
        assert_eq!(store_page_id(&format!("https://example.com/detail/{ID}")), None);
        assert_eq!(parse_id(ID).as_deref(), Some(ID));
        assert_eq!(parse_id(&format!("chromewebstore.google.com/detail/foo/{ID}")).as_deref(), Some(ID));
        assert_eq!(parse_id("hello"), None);
    }

    #[test]
    fn crx3_unpacks() {
        // Build a small zip with a manifest, _metadata and a ../ entry that must be skipped.
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("manifest.json", opts).unwrap();
            z.write_all(br#"{"name":"__MSG_extName__","default_locale":"en","manifest_version":3,"version":"1"}"#).unwrap();
            z.start_file("_locales/en/messages.json", opts).unwrap();
            z.write_all(br#"{"extname":{"message":"Test Blocker"}}"#).unwrap();
            z.start_file("_metadata/verified_contents.json", opts).unwrap();
            z.write_all(b"{}").unwrap();
            z.start_file("../evil.txt", opts).unwrap();
            z.write_all(b"x").unwrap();
            z.finish().unwrap();
        }
        let zip_bytes = buf.into_inner();
        let header = vec![7u8; 10];
        let mut crx = b"Cr24".to_vec();
        crx.extend(3u32.to_le_bytes());
        crx.extend((header.len() as u32).to_le_bytes());
        crx.extend(&header);
        crx.extend(&zip_bytes);

        let dir = std::env::temp_dir().join("rb-crx-test").join("ext");
        unpack(crx_to_zip(&crx).unwrap(), &dir).unwrap();
        assert!(dir.join("manifest.json").is_file());
        assert!(!dir.join("_metadata").exists());
        assert!(!dir.parent().unwrap().join("evil.txt").exists());
        assert_eq!(manifest_name(&dir).as_deref(), Some("Test Blocker"));
        assert!(crx_to_zip(b"<html>").is_err());
    }
}
