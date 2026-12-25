//! Extensions that come with Oxide, so nobody has to install them: WideGlide, the video enhancer
//! (extensions/wideglide in the repository, built into the browser itself).
//!
//! WebView2 drops an extension if the files in the folder it was loaded from change, so each version gets
//! its own folder that is written once and never touched again: `<data>\builtin\wideglide\<version>`.
//! At startup Oxide loads the current version's folder if it isn't loaded yet, and removes older copies.

#![cfg_attr(not(windows), allow(dead_code))]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// WideGlide's files, built into the browser.
const WIDEGLIDE_FILES: &[(&str, &[u8])] = &[
    ("manifest.json", include_bytes!("../extensions/wideglide/manifest.json")),
    ("background.js", include_bytes!("../extensions/wideglide/background.js")),
    ("engine.js", include_bytes!("../extensions/wideglide/engine.js")),
    ("main.js", include_bytes!("../extensions/wideglide/main.js")),
    ("icon16.png", include_bytes!("../extensions/wideglide/icon16.png")),
    ("icon48.png", include_bytes!("../extensions/wideglide/icon48.png")),
    ("icon128.png", include_bytes!("../extensions/wideglide/icon128.png")),
    ("README.txt", include_bytes!("../extensions/wideglide/README.txt")),
    // Experimental AI motion: RIFE (MIT, by hzwer) running in ONNX Runtime Web (MIT, Microsoft).
    ("ai/ai.html", include_bytes!("../extensions/wideglide/ai/ai.html")),
    ("ai/ai.js", include_bytes!("../extensions/wideglide/ai/ai.js")),
    ("ai/NOTICE.txt", include_bytes!("../extensions/wideglide/ai/NOTICE.txt")),
    ("ai/ort.all.min.js", include_bytes!("../extensions/wideglide/ai/ort.all.min.js")),
    ("ai/ort-wasm-simd-threaded.jsep.mjs", include_bytes!("../extensions/wideglide/ai/ort-wasm-simd-threaded.jsep.mjs")),
    // Stored in two halves (each under 25 MB); joined back into one file when the folder is written.
    ("ai/ort-wasm-simd-threaded.jsep.wasm.part1", include_bytes!("../extensions/wideglide/ai/ort-wasm-simd-threaded.jsep.wasm.part1")),
    ("ai/ort-wasm-simd-threaded.jsep.wasm.part2", include_bytes!("../extensions/wideglide/ai/ort-wasm-simd-threaded.jsep.wasm.part2")),
    ("ai/rife_flow.onnx", include_bytes!("../extensions/wideglide/ai/rife_flow.onnx")),
    // The same model in half precision for Oxide's native engine (TensorRT for RTX), for any size: it takes the two
    // frames as bytes and gives back the motion map as half floats, doing the conversions on the GPU.
    ("ai/rife_native_any.onnx", include_bytes!("../extensions/wideglide/ai/rife_native_any.onnx")),
    ("ai/rife_native_any_half.onnx", include_bytes!("../extensions/wideglide/ai/rife_native_any_half.onnx")),
    // The same with 1280 x 768 built in: the fallback if TensorRT refuses the one for every size.
    ("ai/rife_native.onnx", include_bytes!("../extensions/wideglide/ai/rife_native.onnx")),
];

/// The name WideGlide's manifest gives, as WebView2 reports it.
pub const WIDEGLIDE_NAME: &str = "WideGlide";

/// WideGlide's version, from its manifest.
pub fn wideglide_version() -> String {
    serde_json::from_slice::<serde_json::Value>(WIDEGLIDE_FILES[0].1)
        .ok()
        .and_then(|m| m.get("version").and_then(|v| v.as_str()).map(str::to_string))
        .unwrap_or_else(|| "0".into())
}

/// The folder this version of WideGlide is loaded from.
pub fn wideglide_folder(data_dir: &Path) -> PathBuf {
    data_dir.join("builtin").join("wideglide").join(wideglide_version())
}

/// Writes this version's folder, if it isn't there yet (into a temporary folder first, so a half-written
/// folder is never loaded). An existing folder is never changed.
pub fn ensure_wideglide(data_dir: &Path) -> std::io::Result<PathBuf> {
    let dir = wideglide_folder(data_dir);
    if dir.join("manifest.json").is_file() {
        return Ok(dir);
    }
    let parent = dir.parent().map(Path::to_path_buf).unwrap_or_default();
    let tmp = parent.join(format!("{}.partial", wideglide_version()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    for (name, bytes) in WIDEGLIDE_FILES {
        // "x.part1", "x.part2", ... are written one after another into "x".
        let (name, append) = match name.rsplit_once(".part") {
            Some((whole, n)) if n.parse::<u32>().is_ok() => (whole, n != "1"),
            _ => (*name, false),
        };
        let path = tmp.join(name);
        if let Some(sub) = path.parent() {
            fs::create_dir_all(sub)?;
        }
        if append {
            fs::OpenOptions::new().append(true).open(&path)?.write_all(bytes)?;
        } else {
            fs::write(path, bytes)?;
        }
    }
    fs::rename(&tmp, &dir)?;
    Ok(dir)
}

/// Adds a line to oxide.log in Oxide's data folder (and prints it), for problems that shouldn't stop the
/// browser but should be findable.
pub fn log(data_dir: &Path, msg: &str) {
    eprintln!("{msg}");
    let path = data_dir.join("oxide.log");
    // Keep the log small: start over once it passes 256 KB.
    if fs::metadata(&path).map(|m| m.len() > 256 * 1024).unwrap_or(false) {
        let _ = fs::remove_file(&path);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comes_from_the_manifest() {
        assert_eq!(wideglide_version(), "1.2.15");
    }

    #[test]
    fn writes_a_folder_once_and_never_changes_it() {
        let root = std::env::temp_dir().join(format!("oxide-builtin-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = ensure_wideglide(&root).unwrap();
        assert!(dir.ends_with("builtin/wideglide/1.2.15") || dir.ends_with("builtin\\wideglide\\1.2.15"));
        assert!(dir.join("main.js").is_file());
        assert!(dir.join("ai").join("rife_flow.onnx").is_file());
        // The two halves come back as one file, byte for byte.
        let wasm = fs::read(dir.join("ai").join("ort-wasm-simd-threaded.jsep.wasm")).unwrap();
        let mut whole = include_bytes!("../extensions/wideglide/ai/ort-wasm-simd-threaded.jsep.wasm.part1").to_vec();
        whole.extend_from_slice(include_bytes!("../extensions/wideglide/ai/ort-wasm-simd-threaded.jsep.wasm.part2"));
        assert_eq!(wasm, whole);
        assert!(!dir.join("ai").join("ort-wasm-simd-threaded.jsep.wasm.part1").exists());
        // A file changed after loading must not be rewritten (WebView2 would drop the extension).
        fs::write(dir.join("main.js"), b"changed").unwrap();
        ensure_wideglide(&root).unwrap();
        assert_eq!(fs::read(dir.join("main.js")).unwrap(), b"changed");
        let _ = fs::remove_dir_all(&root);
    }
}
