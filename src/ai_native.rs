//! Experimental AI motion, run natively: WideGlide's in-between frames come from RIFE (an AI frame-interpolation
//! model) running in ONNX Runtime with NVIDIA's TensorRT for RTX, on GeForce RTX 30-series cards and newer.
//!
//! Nothing here is part of the installer. When AI motion is switched on, Oxide looks at the graphics card
//! (through nvml.dll, which comes with NVIDIA's driver) and, only on a card TensorRT for RTX supports, downloads
//! the runtime once from PyPI (Microsoft's ONNX Runtime and NVIDIA's TensorRT for RTX plug-in), checks every
//! file against the SHA-256 written below, and keeps it in `%LOCALAPPDATA%\OxideBrowser\ai`. Every other card
//! keeps WideGlide's WebGPU version of AI motion, so there is nothing for anyone to choose.
//!
//! Pages talk to the engine through a WebView2 shared buffer (see `ai_bridge.js`): the page writes a frame,
//! the engine works out the motion between it and the frame before, and the page gets back the motion map and
//! blend mask that WideGlide's GPU draws the in-between frames from.

#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Instant;

use sha2::{Digest, Sha256};

/// Size RIFE works at natively (both multiples of 128, as RIFE needs). Video frames are scaled to this.
pub const W: usize = 1280;
pub const H: usize = 768;

/// The execution provider, as the plug-in names it ("NvTensorRTRTX"; its Python wrapper says
/// "NvTensorRTRTXExecutionProvider"): any name with this in it.
const EP: &str = "NvTensorRTRTX";

/// The runtime's folder name: a new version gets a new folder.
pub const PACK: &str = "trtrtx-0.5.1-ort-1.32.0";

/// One file to download, and the files to take out of it (path inside the zip, name to save as).
struct Download {
    url: &'static str,
    sha256: &'static str,
    files: &'static [(&'static str, &'static str)],
}

/// What the runtime is made of: Microsoft's ONNX Runtime (MIT) and NVIDIA's TensorRT for RTX plug-in for it.
/// Both are the official wheels on PyPI; only the DLLs are kept.
const DOWNLOADS: &[Download] = &[
    Download {
        url: "https://files.pythonhosted.org/packages/a9/3e/27039badc39a1b01628b6b40b1ff1bf4a886e6dfb2f311c483606b7c86f7/onnxruntime-1.32.0-cp312-cp312-win_amd64.whl",
        sha256: "efe7456952c243a05a53d5b8732953625144642c2f3989094277f6217f0c0c40",
        files: &[("onnxruntime/capi/onnxruntime.dll", "onnxruntime.dll")],
    },
    Download {
        url: "https://files.pythonhosted.org/packages/95/f0/9e95f800336a33d74161a2a03c5130928c1150d77a4438e759952bc6c5d1/onnxruntime_ep_nv_tensorrt_rtx_cu13-0.5.1-py3-none-win_amd64.whl",
        sha256: "0c07ab437d27711f92bd7caa57f7a23659d6e71124743ccfe5463f5cdc8c708a",
        files: &[
            ("onnxruntime_ep_nv_tensorrt_rtx/onnxruntime_providers_nv_tensorrt_rtx.dll", "onnxruntime_providers_nv_tensorrt_rtx.dll"),
            ("onnxruntime_ep_nv_tensorrt_rtx/tensorrt_rtx_1_8.dll", "tensorrt_rtx_1_8.dll"),
            ("onnxruntime_ep_nv_tensorrt_rtx/tensorrt_onnxparser_rtx_1_8.dll", "tensorrt_onnxparser_rtx_1_8.dll"),
            ("onnxruntime_ep_nv_tensorrt_rtx/cudart64_13.dll", "cudart64_13.dll"),
            ("onnxruntime_ep_nv_tensorrt_rtx/tensorrt_plugins.dll", "tensorrt_plugins.dll"),
            ("onnxruntime_ep_nv_tensorrt_rtx/TRTRTX_README.txt", "TRTRTX_README.txt"),
        ],
    },
];

/// Where the runtime is kept: `ai` in Oxide's main data folder, shared by every profile.
pub fn pack_dir(root: &Path) -> PathBuf {
    root.join("ai").join(PACK)
}

/// True once the runtime is downloaded and complete.
pub fn pack_ready(dir: &Path) -> bool {
    dir.join("ok").is_file()
        && DOWNLOADS.iter().flat_map(|d| d.files.iter()).all(|(_, name)| dir.join(name).is_file())
}

/// Total size of the downloads, for progress.
fn download_total() -> u64 {
    // From PyPI (16.7 MB and 104.7 MB); only used to show progress before the sizes are known.
    16_700_000 + 104_700_000
}

/// Downloads the runtime into `dir` (through a temporary folder, so a half-finished one is never used).
/// `progress(done, total)` is called as bytes arrive.
pub fn install_pack(dir: &Path, progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    let parent = dir.parent().ok_or("bad folder")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let tmp = parent.join(format!("{PACK}.partial"));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let total = download_total();
    let mut done = 0u64;
    for d in DOWNLOADS {
        let whl = tmp.join("download.whl");
        download_checked(d.url, d.sha256, &whl, &mut |n| {
            done += n;
            progress(done.min(total), total);
        })?;
        let file = fs::File::open(&whl).map_err(|e| e.to_string())?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("bad download: {e}"))?;
        for (inner, name) in d.files {
            let mut entry = zip.by_name(inner).map_err(|e| format!("{inner} missing: {e}"))?;
            let mut out = fs::File::create(tmp.join(name)).map_err(|e| e.to_string())?;
            std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
        }
        let _ = fs::remove_file(&whl);
    }
    fs::write(tmp.join("ok"), PACK).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(dir);
    fs::rename(&tmp, dir).map_err(|e| e.to_string())?;
    // Older runtimes are no longer needed.
    if let Ok(list) = fs::read_dir(parent) {
        for e in list.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("trtrtx-") && name != PACK {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }
    Ok(())
}

/// Downloads `url` to `path`, refusing it unless its SHA-256 is `sha256`.
fn download_checked(url: &str, sha256: &str, path: &Path, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
    let resp = ureq::get(url)
        .timeout(std::time::Duration::from_secs(600))
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let mut reader = resp.into_reader();
    let mut out = fs::File::create(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("download failed: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        progress(n as u64);
    }
    let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != sha256 {
        let _ = fs::remove_file(path);
        return Err("a downloaded file did not match its checksum, so it was thrown away".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------
// The graphics card

/// An NVIDIA card, as the driver describes it.
#[derive(Clone, Debug)]
pub struct Gpu {
    pub name: String,
    /// CUDA compute capability (8.6 for an RTX 30, 12.0 for an RTX 50, ...).
    pub cc: (i32, i32),
    /// The newest CUDA the driver supports, as 1000 * major + 10 * minor (13000 = CUDA 13.0).
    pub cuda_driver: i32,
}

impl Gpu {
    /// TensorRT for RTX needs an RTX 30 (Ampere) or newer, with a driver new enough for CUDA 13.
    pub fn supported(&self) -> bool {
        self.cc.0 >= 8 && self.cuda_driver >= 13000
    }
    /// Why this card can't use it, in a few words.
    pub fn why_not(&self) -> String {
        if self.cc.0 < 8 {
            format!("{} is older than an RTX 30, so AI motion uses WebGPU", self.name)
        } else {
            "the NVIDIA driver is too old for TensorRT for RTX (update it for CUDA 13), so AI motion uses WebGPU".into()
        }
    }
}

/// The best NVIDIA card in this PC, or None (no NVIDIA card, or no NVIDIA driver).
#[cfg(windows)]
pub fn detect_gpu() -> Option<Gpu> {
    use windows::core::{s, w};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    type Init = unsafe extern "C" fn() -> i32;
    type Count = unsafe extern "C" fn(*mut u32) -> i32;
    type Handle = unsafe extern "C" fn(u32, *mut *mut std::ffi::c_void) -> i32;
    type Name = unsafe extern "C" fn(*mut std::ffi::c_void, *mut u8, u32) -> i32;
    type Cc = unsafe extern "C" fn(*mut std::ffi::c_void, *mut i32, *mut i32) -> i32;
    type Driver = unsafe extern "C" fn(*mut i32) -> i32;
    unsafe {
        // Only from System32, where NVIDIA's driver puts it.
        let lib = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let f = |name| GetProcAddress(lib, name);
        let init: Init = std::mem::transmute(f(s!("nvmlInit_v2"))?);
        let count: Count = std::mem::transmute(f(s!("nvmlDeviceGetCount_v2"))?);
        let handle: Handle = std::mem::transmute(f(s!("nvmlDeviceGetHandleByIndex_v2"))?);
        let name: Name = std::mem::transmute(f(s!("nvmlDeviceGetName"))?);
        let cc: Cc = std::mem::transmute(f(s!("nvmlDeviceGetCudaComputeCapability"))?);
        let driver: Driver = std::mem::transmute(f(s!("nvmlSystemGetCudaDriverVersion_v2")).or_else(|| f(s!("nvmlSystemGetCudaDriverVersion")))?);
        let shutdown: Option<Init> = f(s!("nvmlShutdown")).map(|p| std::mem::transmute::<_, Init>(p));
        if init() != 0 {
            return None;
        }
        let mut cuda = 0;
        let _ = driver(&mut cuda);
        let mut n = 0u32;
        let mut best: Option<Gpu> = None;
        if count(&mut n) == 0 {
            for i in 0..n {
                let mut dev = std::ptr::null_mut();
                if handle(i, &mut dev) != 0 {
                    continue;
                }
                let mut buf = [0u8; 96];
                let label = if name(dev, buf.as_mut_ptr(), buf.len() as u32) == 0 {
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    String::from_utf8_lossy(&buf[..end]).into_owned()
                } else {
                    "NVIDIA graphics card".into()
                };
                let (mut major, mut minor) = (0, 0);
                let _ = cc(dev, &mut major, &mut minor);
                let gpu = Gpu { name: label, cc: (major, minor), cuda_driver: cuda };
                if best.as_ref().map_or(true, |b| gpu.cc > b.cc) {
                    best = Some(gpu);
                }
            }
        }
        if let Some(stop) = shutdown {
            stop();
        }
        best
    }
}

#[cfg(not(windows))]
pub fn detect_gpu() -> Option<Gpu> {
    None
}

/// NVIDIA's driver library, opened once and kept: opening it takes up to seconds, reading from it microseconds.
#[cfg(windows)]
struct Nvml {
    dev: usize,
    rates: unsafe extern "C" fn(*mut std::ffi::c_void, *mut [u32; 2]) -> i32,
    memory: unsafe extern "C" fn(*mut std::ffi::c_void, *mut [u64; 3]) -> i32,
}

#[cfg(windows)]
fn nvml() -> Option<&'static Nvml> {
    static NVML: std::sync::OnceLock<Option<Nvml>> = std::sync::OnceLock::new();
    NVML.get_or_init(|| unsafe {
        use windows::core::{s, w};
        use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
        type Init = unsafe extern "C" fn() -> i32;
        type Handle = unsafe extern "C" fn(u32, *mut *mut std::ffi::c_void) -> i32;
        let lib = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let init: Init = std::mem::transmute(GetProcAddress(lib, s!("nvmlInit_v2"))?);
        let handle: Handle = std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetHandleByIndex_v2"))?);
        let rates = std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetUtilizationRates"))?);
        let memory = std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetMemoryInfo"))?);
        if init() != 0 {
            return None;
        }
        let mut dev = std::ptr::null_mut();
        if handle(0, &mut dev) != 0 {
            return None;
        }
        Some(Nvml { dev: dev as usize, rates, memory })
    })
    .as_ref()
}

/// How busy the first NVIDIA card is: percent of time running GPU work, and memory traffic.
#[cfg(windows)]
pub fn gpu_load() -> Option<(u32, u32)> {
    let n = nvml()?;
    let mut u = [0u32; 2];
    (unsafe { (n.rates)(n.dev as *mut _, &mut u) } == 0).then_some((u[0], u[1]))
}

/// The first NVIDIA card's video memory: (used, total) bytes.
#[cfg(windows)]
pub fn gpu_memory() -> Option<(u64, u64)> {
    let n = nvml()?;
    let mut m = [0u64; 3]; // total, free, used
    (unsafe { (n.memory)(n.dev as *mut _, &mut m) } == 0).then_some((m[2], m[0]))
}

#[cfg(not(windows))]
pub fn gpu_memory() -> Option<(u64, u64)> {
    None
}

#[cfg(not(windows))]
pub fn gpu_load() -> Option<(u32, u32)> {
    None
}

// ---------------------------------------------------------------------------------------------------------
// Sizes

/// The size of the motion map RIFE sends back for a working size: above High it comes back at half size (four
/// times less to move; RIFE's motion is smooth, so it differs from the full-size map by about 0.01 pixel).
pub fn flow_size((w, h): (usize, usize)) -> (usize, usize) {
    if w * h > W * H { (w / 2, h / 2) } else { (w, h) }
}

/// How large a picture RIFE works at. Larger finds finer motion and costs more GPU time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Low,
    Medium,
    High,
    /// The video's own size (rounded up to what RIFE needs).
    Full,
}

impl Level {
    pub const ALL: [Level; 4] = [Level::Low, Level::Medium, Level::High, Level::Full];
    pub fn name(self) -> &'static str {
        match self {
            Level::Low => "low",
            Level::Medium => "medium",
            Level::High => "high",
            Level::Full => "full",
        }
    }
    pub fn from_name(s: &str) -> Option<Level> {
        Level::ALL.into_iter().find(|l| l.name() == s)
    }
    /// The size for this level; `video` is the playing video's size, for Full.
    pub fn size(self, video: Option<(u32, u32)>) -> (usize, usize) {
        match self {
            Level::Low => (640, 384),
            Level::Medium => (1024, 640),
            Level::High => (W, H),
            Level::Full => {
                let (vw, vh) = video.filter(|&(w, h)| w > 0 && h > 0).unwrap_or((1920, 1080));
                // RIFE needs multiples of 128; never smaller than Low, never larger than 4K.
                let up = |v: u32| (v as usize).div_ceil(128) * 128;
                (up(vw).clamp(640, 3840), up(vh).clamp(384, 2176))
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------
// The engine

/// What the engine does with one frame.
pub enum Outcome {
    /// The motion between the page's previous frame and this one: `flow` is RGBA half floats (motion to the
    /// earlier frame in R,G and to this one in B,A, in pixels of the map), `mask` one half float a pixel.
    Flow { flow: Vec<u16>, mask: Vec<u16>, ms: f32 },
    /// The first frame, one after a gap, or one at another size: kept for the next one.
    Skip,
    /// A scene change: no in-between frames across it.
    Cut,
}

/// Where the engine runs.
pub enum Backend<'a> {
    /// TensorRT for RTX, from the downloaded runtime folder; compiled kernels are kept in `cache`.
    TensorRtRtx { pack: &'a Path, cache: &'a Path },
    /// The CPU, from an ONNX Runtime library file (for tests).
    Cpu { dylib: &'a Path },
}

/// ONNX Runtime with TensorRT for RTX, loaded once; it makes a session (a compiled RIFE) for each size.
pub struct Runtime {
    env: ort::environment::Environment,
    /// TensorRT for RTX's name as it reports itself (None: the CPU, for tests).
    ep: Option<String>,
    cache: PathBuf,
    /// ONNX Runtime's recent messages, and the ones about where it placed the model.
    log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    placed: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    pub backend: &'static str,
}

impl Runtime {
    pub fn new(backend: Backend) -> Result<Runtime, String> {
        let err = |e: &dyn std::fmt::Display| e.to_string();
        let log: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let placed: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let (sink, placed_sink) = (log.clone(), placed.clone());
        let logger: ort::logging::LoggerFunction = std::sync::Arc::new(move |level, _cat, _id, _loc, msg: &str| {
            let low = msg.to_ascii_lowercase();
            if low.contains("placed on") || low.contains("node placements") || low.contains("assigned to") || low.contains("fallback")
                || low.contains("not supported") || low.contains("unsupported") || (low.contains("nvtensorrtrtx") && level >= ort::logging::LogLevel::Warning)
            {
                let mut p = placed_sink.lock().unwrap();
                if p.len() < 25 {
                    p.push(msg.chars().take(400).collect());
                }
            }
            if level >= ort::logging::LogLevel::Info {
                let mut l = sink.lock().unwrap();
                if l.len() >= 40 {
                    l.remove(0);
                }
                l.push(msg.chars().take(300).collect());
            }
        });
        match backend {
            Backend::TensorRtRtx { pack, cache } => {
                #[cfg(windows)]
                unsafe {
                    // The plug-in loads TensorRT and CUDA from its own folder.
                    use windows::core::HSTRING;
                    let _ = windows::Win32::System::LibraryLoader::SetDllDirectoryW(&HSTRING::from(pack.as_os_str()));
                }
                let env = ort::init_from(pack.join("onnxruntime.dll"))
                    .map_err(|e| err(&e))?
                    .with_name("oxide-ai")
                    .with_logger(logger)
                    .build()
                    .map_err(|e| err(&e))?;
                let rt = Runtime { env, ep: None, cache: cache.to_path_buf(), log, placed, backend: "TensorRT for RTX" };
                rt.env
                    .register_ep_library("NvTensorRTRTX", pack.join("onnxruntime_providers_nv_tensorrt_rtx.dll"))
                    .map_err(|e| rt.explain(format!("TensorRT for RTX did not load: {e}")))?;
                let ep = rt
                    .env
                    .devices()
                    .find(|d| d.ep().map_or(false, |n| n.contains(EP)) && d.hardware_device().ty() == ort::memory::DeviceType::GPU)
                    .and_then(|d| d.ep().ok().map(str::to_string));
                let Some(ep) = ep else {
                    let seen: Vec<String> = rt
                        .env
                        .devices()
                        .map(|d| format!("{} on {:?} {}", d.ep().unwrap_or("?"), d.hardware_device().ty(), d.hardware_device().vendor().unwrap_or("?")))
                        .collect();
                    return Err(rt.explain(format!("TensorRT for RTX found no graphics card it supports (devices: {})", seen.join(", "))));
                };
                let _ = fs::create_dir_all(cache);
                Ok(Runtime { ep: Some(ep), ..rt })
            }
            Backend::Cpu { dylib } => {
                let env = ort::init_from(dylib).map_err(|e| err(&e))?.build().map_err(|e| err(&e))?;
                Ok(Runtime { env, ep: None, cache: PathBuf::new(), log, placed, backend: "CPU" })
            }
        }
    }

    fn explain(&self, what: String) -> String {
        let l = self.log.lock().unwrap();
        if l.is_empty() { what } else { format!("{what} [ONNX Runtime: {}]", l.join(" | ")) }
    }

    /// Compiles RIFE for one size. `fixed` is a model whose size is built in (the fallback). Returns the session
    /// and where ONNX Runtime placed the model; refuses one with any part on the CPU (it would take seconds a frame).
    fn session(&self, model: &Path, w: usize, h: usize, fixed: bool) -> Result<(ort::session::Session, String), String> {
        let err = |e: &dyn std::fmt::Display| e.to_string();
        let mut builder = ort::session::Session::builder(&self.env).map_err(|e| err(&e))?;
        if let Some(ep) = &self.ep {
            self.placed.lock().unwrap().clear();
            let devices: Vec<_> = self.env.devices().filter(|d| d.ep().map_or(false, |n| n == ep) && d.hardware_device().ty() == ort::memory::DeviceType::GPU).take(1).collect();
            let mut opts: Vec<(String, String)> = vec![
                (format!("{ep}.nv_runtime_cache_path"), self.cache.to_string_lossy().into_owned()),
                (format!("{ep}.enable_cuda_graph"), "0".into()),
            ];
            if !fixed {
                // One size per session: min = opt = max.
                let shapes = format!("a:1x{h}x{w}x4,b:1x{h}x{w}x4,gx:1x1x1x{w},gy:1x1x{h}x1,px:1x1x1x1,py:1x1x1x1");
                for k in ["min", "opt", "max"] {
                    opts.push((format!("{ep}.nv_profile_{k}_shapes"), shapes.clone()));
                }
            }
            builder = builder
                .with_log_level(ort::logging::LogLevel::Verbose)
                .map_err(|e| err(&e))?
                .with_devices(devices, Some(&opts))
                .map_err(|e| err(&e))?;
        }
        let session = builder.commit_from_file(model).map_err(|e| self.explain(format!("TensorRT for RTX could not prepare RIFE: {e}")))?;
        if self.ep.is_none() {
            return Ok((session, "CPU (test)".into()));
        }
        let p = self.placed.lock().unwrap();
        let placement = if p.is_empty() { "ONNX Runtime didn't report where it placed the model".into() } else { p.join(" | ") };
        if placement.contains("CPUExecutionProvider") {
            return Err(format!("TensorRT for RTX didn't take the whole model, so it would run on the CPU ({placement})"));
        }
        Ok((session, placement))
    }
}

/// The grid inputs for one size: horizontal and vertical positions (-1..1) and the size of a pixel.
struct Grids {
    gx: Vec<f32>,
    gy: Vec<f32>,
    px: [f32; 1],
    py: [f32; 1],
}

impl Grids {
    fn new(w: usize, h: usize) -> Grids {
        Grids {
            gx: (0..w).map(|x| 2.0 * x as f32 / (w - 1) as f32 - 1.0).collect(),
            gy: (0..h).map(|y| 2.0 * y as f32 / (h - 1) as f32 - 1.0).collect(),
            px: [2.0 / (w - 1) as f32],
            py: [2.0 / (h - 1) as f32],
        }
    }
}

/// A session being compiled for a new size, on its own thread.
type Pending = mpsc::Receiver<Result<(ort::session::Session, String, usize, usize), String>>;

pub struct Engine {
    rt: std::sync::Arc<Runtime>,
    model: PathBuf,
    /// The model takes any size (true), or has 1280 x 768 built in (the fallback).
    resizable: bool,
    session: ort::session::Session,
    pub w: usize,
    pub h: usize,
    grids: Grids,
    pending: Option<Pending>,
    /// Each page's previous frame (RGBA bytes, as the page sent it) and its number.
    prev: HashMap<u64, (u32, Vec<u8>)>,
    pub backend: &'static str,
    /// Where ONNX Runtime put the model's parts, as it reported it.
    pub placement: String,
    /// Time spent per frame, summed: getting the frame ready, copying it in, the model itself, the answer out.
    stats: [f64; 4],
    stats_n: u32,
    /// Pairs skipped (a gap, the first frame, another size) and scene cuts since the last stats, and since when.
    skips: u32,
    cuts: u32,
    since: Instant,
}

/// What the engine has been doing lately (for the toolbar's details panel and oxide.log).
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// Average milliseconds a frame: frame in (CPU), inputs (CPU), model (upload + RIFE + download), answer out (CPU).
    pub prep: f32,
    pub inputs: f32,
    pub model: f32,
    pub out: f32,
    /// In-between maps made per second, and pairs skipped / scene cuts in the same time.
    pub fps: f32,
    pub frames: u32,
    pub skips: u32,
    pub cuts: u32,
    /// The size RIFE ran at.
    pub size: (usize, usize),
    /// The GPU's load (percent busy, memory traffic) and video memory (used, total bytes), from its driver.
    pub load: Option<(u32, u32)>,
    pub vram: Option<(u64, u64)>,
}

impl Stats {
    pub fn total(&self) -> f32 {
        self.prep + self.inputs + self.model + self.out
    }
    pub fn line(&self) -> String {
        let load = self.load.map_or("unknown".into(), |(g, m)| format!("{g}% (memory {m}%)"));
        format!(
            "{:.1} ms a frame at {}x{}: frame in {:.1} ms (CPU), inputs {:.1} ms (CPU), model {:.1} ms (upload + RIFE on the \
             GPU + download), answer out {:.1} ms (CPU); {:.1} maps a second, {} skipped, {} cuts; GPU busy {load}",
            self.total(), self.size.0, self.size.1, self.prep, self.inputs, self.model, self.out, self.fps, self.skips, self.cuts
        )
    }
}

impl Engine {
    /// Compiles RIFE at `w` x `h` from `model` (any size); if TensorRT refuses it, from `fallback` (1280 x 768).
    pub fn new(rt: std::sync::Arc<Runtime>, model: &Path, fallback: Option<&Path>, w: usize, h: usize) -> Result<Engine, String> {
        let (session, placement, resizable, w, h) = match rt.session(model, w, h, false) {
            Ok((s, p)) => (s, p, true, w, h),
            Err(e) => match fallback {
                Some(f) => {
                    let (s, p) = rt.session(f, W, H, true).map_err(|e2| format!("{e}; the fixed-size model failed too: {e2}"))?;
                    (s, format!("{p} (the model for every size was refused: {e}; using the fixed 1280x768 one)"), false, W, H)
                }
                None => return Err(e),
            },
        };
        Ok(Engine {
            backend: rt.backend,
            rt,
            model: model.to_path_buf(),
            resizable,
            session,
            w,
            h,
            grids: Grids::new(w, h),
            pending: None,
            prev: HashMap::new(),
            placement,
            stats: [0.0; 4],
            stats_n: 0,
            skips: 0,
            cuts: 0,
            since: Instant::now(),
        })
    }

    /// Starts compiling RIFE at a new size; the current size keeps working until it's ready (see `poll_resize`).
    /// False if this engine can't change size (the fixed-size fallback).
    pub fn start_resize(&mut self, w: usize, h: usize) -> bool {
        if !self.resizable {
            return false;
        }
        let (tx, rx) = mpsc::channel();
        let (rt, model) = (self.rt.clone(), self.model.clone());
        std::thread::Builder::new()
            .name("oxide-ai-compile".into())
            .spawn(move || {
                let _ = tx.send(rt.session(&model, w, h, false).map(|(s, p)| (s, p, w, h)));
            })
            .ok();
        self.pending = Some(rx);
        true
    }

    /// A new size that has finished compiling: swaps it in. Returns its size, or the error.
    pub fn poll_resize(&mut self) -> Option<Result<(usize, usize), String>> {
        let got = self.pending.as_ref()?.try_recv();
        match got {
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                Some(Err("compiling the new size stopped".into()))
            }
            Ok(result) => {
                self.pending = None;
                Some(result.map(|(session, placement, w, h)| {
                    self.session = session;
                    self.placement = placement;
                    self.w = w;
                    self.h = h;
                    self.grids = Grids::new(w, h);
                    self.prev.clear();
                    (w, h)
                }))
            }
        }
    }

    pub fn resizing(&self) -> bool {
        self.pending.is_some()
    }

    /// Runs once on a blank pair (the first run is the slow one), returning how long a run takes.
    pub fn warm_up(&mut self) -> Result<f32, String> {
        let blank = vec![0u8; 4 * self.w * self.h];
        self.run(&blank, &blank)?;
        let t = Instant::now();
        self.run(&blank, &blank)?;
        Ok(t.elapsed().as_secs_f32() * 1000.0)
    }

    /// About every two seconds while working: where the time went, and how busy the graphics card was.
    pub fn take_stats(&mut self) -> Option<Stats> {
        let secs = self.since.elapsed().as_secs_f32();
        if secs < 2.0 || self.stats_n == 0 {
            return None;
        }
        let n = self.stats_n as f64;
        let [prep, inputs, model, out] = self.stats.map(|x| (x / n) as f32);
        let stats = Stats {
            prep, inputs, model, out,
            fps: self.stats_n as f32 / secs,
            frames: self.stats_n,
            skips: self.skips,
            cuts: self.cuts,
            size: (self.w, self.h),
            load: gpu_load(),
            vram: gpu_memory(),
        };
        self.stats = [0.0; 4];
        self.stats_n = 0;
        self.skips = 0;
        self.cuts = 0;
        self.since = Instant::now();
        Some(stats)
    }

    /// Forgets a page's previous frame.
    pub fn forget(&mut self, key: u64) {
        self.prev.remove(&key);
    }

    /// A new frame from page `key`: `rgba` is w x h x 4 bytes, top row first. Frames must be numbered in order;
    /// a frame that doesn't follow the previous one (or is another size) only starts a new pair.
    /// Whether the page's previous frame is `id` already.
    pub fn has_prev(&self, key: u64, id: u32) -> bool {
        self.prev.get(&key).map_or(false, |(p, _)| *p == id)
    }

    /// Keeps a frame as the first of the next pair without running RIFE for it.
    pub fn keep(&mut self, key: u64, id: u32, rgba: Vec<u8>) {
        if rgba.len() == self.w * self.h * 4 {
            self.prev.insert(key, (id, rgba));
        } else {
            self.prev.remove(&key);
        }
    }

    pub fn frame(&mut self, key: u64, id: u32, rgba: Vec<u8>) -> Result<Outcome, String> {
        let t_prep = Instant::now();
        let bytes = self.w * self.h * 4;
        if rgba.len() != bytes {
            // The page still has the memory for the old size; it gets new memory once the new size is in.
            self.prev.remove(&key);
            self.skips += 1;
            return Ok(Outcome::Skip);
        }
        let cur = rgba;
        let Some((prev_id, prev)) = self.prev.remove(&key) else {
            self.prev.insert(key, (id, cur));
            self.skips += 1;
            return Ok(Outcome::Skip);
        };
        if prev_id.wrapping_add(1) != id || prev.len() != bytes {
            self.prev.insert(key, (id, cur));
            self.skips += 1;
            return Ok(Outcome::Skip);
        }
        // A cut: the average difference is large (sampled, colour channels only).
        let (mut diff, mut n) = (0u64, 0u64);
        for i in (0..bytes).step_by(28) {
            for c in 0..3 {
                diff += (cur[i + c] as i32 - prev[i + c] as i32).unsigned_abs() as u64;
            }
            n += 3;
        }
        if diff as f64 / n as f64 > 0.22 * 255.0 {
            self.prev.insert(key, (id, cur));
            self.cuts += 1;
            return Ok(Outcome::Cut);
        }
        self.stats[0] += t_prep.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        let result = self.run(&prev, &cur);
        self.prev.insert(key, (id, cur));
        let (flow, mask) = result?;
        self.stats_n += 1;
        Ok(Outcome::Flow { flow, mask, ms: t.elapsed().as_secs_f32() * 1000.0 })
    }

    /// RIFE on one pair of frames (RGBA bytes): the motion map (RGBA half floats) and the mask (half floats),
    /// both made on the GPU in the form WideGlide draws from.
    fn run(&mut self, a: &[u8], b: &[u8]) -> Result<(Vec<u16>, Vec<u16>), String> {
        let (w, h) = (self.w, self.h);
        let (fw, fh) = if self.resizable { flow_size((w, h)) } else { (w, h) };
        let plane = fw * fh;
        let (flow_name, mask_name) = if (fw, fh) == (w, h) { ("flow16", "mask16") } else { ("flowh16", "maskh16") };
        let e = |e: ort::Error| e.to_string();
        let t0 = Instant::now();
        let shape = [1usize, h, w, 4];
        let ta = ort::value::TensorRef::from_array_view((shape, a)).map_err(e)?;
        let tb = ort::value::TensorRef::from_array_view((shape, b)).map_err(e)?;
        let t1;
        let outputs = if self.resizable {
            let g = &self.grids;
            let gx = ort::value::TensorRef::from_array_view(([1usize, 1, 1, w], &g.gx[..])).map_err(e)?;
            let gy = ort::value::TensorRef::from_array_view(([1usize, 1, h, 1], &g.gy[..])).map_err(e)?;
            let px = ort::value::TensorRef::from_array_view(([1usize, 1, 1, 1], &g.px[..])).map_err(e)?;
            let py = ort::value::TensorRef::from_array_view(([1usize, 1, 1, 1], &g.py[..])).map_err(e)?;
            // Only the outputs used are fetched from the GPU.
            let options = ort::session::RunOptions::new()
                .map_err(e)?
                .with_outputs(ort::session::OutputSelector::no_default().with(flow_name).with(mask_name));
            t1 = Instant::now();
            let out = self.session.run_with_options(ort::inputs!["a" => ta, "b" => tb, "gx" => gx, "gy" => gy, "px" => px, "py" => py], &options).map_err(e)?;
            let t2 = Instant::now();
            self.stats[1] += (t1 - t0).as_secs_f64() * 1000.0;
            self.stats[2] += (t2 - t1).as_secs_f64() * 1000.0;
            let (_, f) = out[flow_name].try_extract_tensor::<half::f16>().map_err(e)?;
            let (_, m) = out[mask_name].try_extract_tensor::<half::f16>().map_err(e)?;
            if f.len() < 4 * plane || m.len() < plane {
                return Err("RIFE returned the wrong size".into());
            }
            use half::slice::HalfFloatSliceExt;
            let flow = par_to_vec::<u16>(f[..4 * plane].reinterpret_cast());
            let mask = par_to_vec::<u16>(m[..plane].reinterpret_cast());
            self.stats[3] += t2.elapsed().as_secs_f64() * 1000.0;
            return Ok((flow, mask));
        } else {
            t1 = Instant::now();
            self.session.run(ort::inputs!["a" => ta, "b" => tb]).map_err(e)?
        };
        let t2 = Instant::now();
        self.stats[1] += (t1 - t0).as_secs_f64() * 1000.0;
        self.stats[2] += (t2 - t1).as_secs_f64() * 1000.0;
        let (_, f) = outputs["flow16"].try_extract_tensor::<half::f16>().map_err(e)?;
        let (_, m) = outputs["mask16"].try_extract_tensor::<half::f16>().map_err(e)?;
        if f.len() < 4 * plane || m.len() < plane {
            return Err("RIFE returned the wrong size".into());
        }
        use half::slice::HalfFloatSliceExt;
        let flow = par_to_vec::<u16>(f[..4 * plane].reinterpret_cast());
        let mask = par_to_vec::<u16>(m[..plane].reinterpret_cast());
        self.stats[3] += t2.elapsed().as_secs_f64() * 1000.0;
        Ok((flow, mask))
    }
}

// ---------------------------------------------------------------------------------------------------------
// Copies on several cores

/// How many cores a big copy is spread over (up to 8; the 5950X has 16).
fn cores() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8))
}

/// Copies `src` into `dst` (same length), spread over several cores when it's big (frames and motion maps are
/// megabytes; one core moves them noticeably slower, and new memory is faulted in on every core at once).
pub fn par_copy<T: Copy + Send + Sync>(dst: &mut [T], src: &[T]) {
    let bytes = std::mem::size_of_val(src);
    let n = cores();
    if bytes < (2 << 20) || n < 2 {
        dst.copy_from_slice(src);
        return;
    }
    let chunk = src.len().div_ceil(n);
    std::thread::scope(|s| {
        for (d, c) in dst.chunks_mut(chunk).zip(src.chunks(chunk)) {
            s.spawn(move || d.copy_from_slice(c));
        }
    });
}

/// A copy of `src` in new memory, made by [`par_copy`].
pub fn par_to_vec<T: Copy + Send + Sync + Default>(src: &[T]) -> Vec<T> {
    let mut v = vec![T::default(); src.len()];
    par_copy(&mut v, src);
    v
}

// ---------------------------------------------------------------------------------------------------------
// The worker thread

/// Work for the engine.
/// `key` names one page frame: the tab's id in the high 32 bits, the frame's number (0: top) in the low.
pub enum Job {
    Frame { key: u64, id: u32, rgba: Vec<u8> },
    Forget { key: u64 },
    /// Work at another size (compiled in the background; the current size keeps working meanwhile).
    Resize { w: usize, h: usize },
}

/// What the engine sends back.
pub enum Reply {
    /// Ready at `size`, a run taking `ms`.
    Ready { backend: &'static str, ms: f32, placement: String, size: (usize, usize), resizable: bool },
    /// What the engine has been doing lately (about every two seconds while it works).
    Stats(Stats),
    /// It couldn't start; AI motion stays on WebGPU.
    Failed(String),
    /// Now working at a new size (pages need memory for it), or the new size couldn't be compiled.
    Resized { size: (usize, usize), placement: String },
    ResizeFailed { size: (usize, usize), error: String },
    Flow { key: u64, id: u32, flow: Vec<u16>, mask: Vec<u16>, ms: f32 },
    Skip { key: u64, id: u32 },
    Cut { key: u64, id: u32 },
}

/// Starts the engine on its own thread at `size`. The first start on a PC compiles RIFE for its card (TensorRT
/// for RTX keeps compiled kernels in `cache`, so later starts, and sizes it has seen, are quick).
pub fn spawn(pack: PathBuf, model: PathBuf, fallback: PathBuf, cache: PathBuf, size: (usize, usize), send: impl Fn(Reply) + Send + 'static) -> mpsc::Sender<Job> {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("oxide-ai".into())
        .spawn(move || {
            let started = Runtime::new(Backend::TensorRtRtx { pack: &pack, cache: &cache })
                .and_then(|rt| Engine::new(std::sync::Arc::new(rt), &model, Some(&fallback), size.0, size.1))
                .and_then(|mut e| e.warm_up().map(|ms| (e, ms)));
            let mut engine = match started {
                Ok((e, ms)) => {
                    send(Reply::Ready { backend: e.backend, ms, placement: e.placement.clone(), size: (e.w, e.h), resizable: e.resizable });
                    e
                }
                Err(e) => {
                    send(Reply::Failed(e));
                    return;
                }
            };
            let mut wanted: Option<(usize, usize)> = None;
            loop {
                // A new size finished compiling?
                if let Some(done) = engine.poll_resize() {
                    match done {
                        Ok(size) => send(Reply::Resized { size, placement: engine.placement.clone() }),
                        Err(error) => send(Reply::ResizeFailed { size: wanted.unwrap_or((engine.w, engine.h)), error }),
                    }
                }
                // Start the newest size asked for, once nothing else is compiling.
                if let Some((w, h)) = wanted {
                    if !engine.resizing() {
                        wanted = None;
                        if (w, h) != (engine.w, engine.h) && !engine.start_resize(w, h) {
                            send(Reply::ResizeFailed { size: (w, h), error: "this engine has its size built in".into() });
                        }
                    }
                }
                let job = match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                    Ok(job) => job,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                // When the engine is behind, only the newest pair of each page matters: the newest frame and the
                // one just before it (kept as the pair's first frame, without running RIFE for it).
                let mut jobs = vec![job];
                while let Ok(more) = rx.try_recv() {
                    jobs.push(more);
                }
                let mut latest: HashMap<u64, Vec<(u32, Vec<u8>)>> = HashMap::new();
                for job in jobs {
                    match job {
                        Job::Forget { key } => {
                            latest.remove(&key);
                            engine.forget(key);
                        }
                        Job::Resize { w, h } => wanted = Some((w, h)),
                        Job::Frame { key, id, rgba } => {
                            let list = latest.entry(key).or_default();
                            list.push((id, rgba));
                            if list.len() > 2 {
                                let (old, _) = list.remove(0);
                                engine.skips += 1;
                                send(Reply::Skip { key, id: old });
                            }
                        }
                    }
                }
                for (key, mut list) in latest {
                    let Some((id, rgba)) = list.pop() else { continue };
                    if let Some((first, first_rgba)) = list.pop() {
                        if first.wrapping_add(1) == id && !engine.has_prev(key, first) {
                            engine.keep(key, first, first_rgba);
                            send(Reply::Skip { key, id: first });
                        } else {
                            match engine.frame(key, first, first_rgba) {
                                Ok(Outcome::Flow { flow, mask, ms }) => send(Reply::Flow { key, id: first, flow, mask, ms }),
                                Ok(Outcome::Cut) => send(Reply::Cut { key, id: first }),
                                _ => send(Reply::Skip { key, id: first }),
                            }
                        }
                    }
                    match engine.frame(key, id, rgba) {
                        Ok(Outcome::Flow { flow, mask, ms }) => send(Reply::Flow { key, id, flow, mask, ms }),
                        Ok(Outcome::Skip) => send(Reply::Skip { key, id }),
                        Ok(Outcome::Cut) => send(Reply::Cut { key, id }),
                        Err(_) => send(Reply::Skip { key, id }),
                    }
                }
                if let Some(stats) = engine.take_stats() {
                    send(Reply::Stats(stats));
                }
            }
        })
        .expect("thread");
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pic(w: usize, h: usize, dx: usize, dy: usize) -> Vec<u8> {
        let mut v = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let (sx, sy) = ((x + w - dx) % w, (y + h - dy) % h);
                let i = (y * w + x) * 4;
                // Smooth blobs, so there's texture to follow.
                let v0 = ((sx as f32 * 0.11).sin() * (sy as f32 * 0.07).cos() * 0.5 + 0.5) * 255.0;
                let v1 = ((sx as f32 * 0.05 + sy as f32 * 0.03).sin() * 0.5 + 0.5) * 255.0;
                v[i] = v0 as u8;
                v[i + 1] = v1 as u8;
                v[i + 2] = ((v0 + v1) * 0.5) as u8;
                v[i + 3] = 255;
            }
        }
        v
    }

    fn average_motion(flow: &[u16], w: usize, h: usize) -> Vec<f32> {
        let mut sum = [0f32; 4];
        let mut n = 0f32;
        for y in h / 4..3 * h / 4 {
            for x in w / 4..3 * w / 4 {
                for c in 0..4 {
                    sum[c] += half::f16::from_bits(flow[(y * w + x) * 4 + c]).to_f32();
                }
                n += 1.0;
            }
        }
        sum.iter().map(|s| s / n).collect()
    }

    /// Runs the engine on the CPU with ONNX Runtime from $ORT_TEST_DYLIB (skipped without it), on a picture
    /// and the same picture moved 8 pixels right and 4 down: the motion halfway must be about (-4, -2) to
    /// the earlier frame and (+4, +2) to the later one. Then again after changing size (Low), and the fixed-size
    /// fallback model too.
    #[test]
    #[ignore]
    fn rife_finds_the_motion() {
        let Some(dylib) = std::env::var_os("ORT_TEST_DYLIB") else { return };
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("extensions/wideglide/ai");
        let rt = std::sync::Arc::new(Runtime::new(Backend::Cpu { dylib: Path::new(&dylib) }).unwrap());
        let (w, h) = Level::Medium.size(None);
        let mut e = Engine::new(rt.clone(), &dir.join("rife_native_any.onnx"), None, w, h).unwrap();
        assert!(e.resizable);
        assert!(matches!(e.frame(1, 1, pic(w, h, 0, 0)).unwrap(), Outcome::Skip));
        let Outcome::Flow { flow, mask, .. } = e.frame(1, 2, pic(w, h, 8, 4)).unwrap() else { panic!("no flow") };
        assert_eq!((flow.len(), mask.len()), (w * h * 4, w * h));
        let avg = average_motion(&flow, w, h);
        eprintln!("medium: {avg:?}");
        assert!((avg[0] + 4.0).abs() < 1.0 && (avg[1] + 2.0).abs() < 1.0 && (avg[2] - 4.0).abs() < 1.0 && (avg[3] - 2.0).abs() < 1.0, "{avg:?}");
        // A cut is spotted.
        let noise: Vec<u8> = (0..w * h * 4).map(|i| ((i * 2654435761usize) >> 13) as u8).collect();
        assert!(matches!(e.frame(1, 3, noise).unwrap(), Outcome::Cut));
        // Another size, compiled in the background while the current one keeps working.
        let (lw, lh) = Level::Low.size(None);
        assert!(e.start_resize(lw, lh));
        let done = loop {
            if let Some(d) = e.poll_resize() {
                break d;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(done.unwrap(), (lw, lh));
        // A frame at the old size is only skipped.
        assert!(matches!(e.frame(1, 4, pic(w, h, 0, 0)).unwrap(), Outcome::Skip));
        assert!(matches!(e.frame(1, 5, pic(lw, lh, 0, 0)).unwrap(), Outcome::Skip));
        let Outcome::Flow { flow, .. } = e.frame(1, 6, pic(lw, lh, 8, 4)).unwrap() else { panic!("no flow at low") };
        let avg = average_motion(&flow, lw, lh);
        eprintln!("low: {avg:?}");
        assert!((avg[0] + 4.0).abs() < 1.5 && (avg[2] - 4.0).abs() < 1.5, "{avg:?}");
        // Above High the motion map comes back at half size, in half-size pixels.
        let (bw, bh) = (1536, 896);
        assert!(e.start_resize(bw, bh));
        let done = loop {
            if let Some(d) = e.poll_resize() {
                break d;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(done.unwrap(), (bw, bh));
        assert_eq!(flow_size((bw, bh)), (768, 448));
        let _ = e.frame(1, 7, pic(bw, bh, 0, 0)).unwrap();
        let Outcome::Flow { flow, mask, .. } = e.frame(1, 8, pic(bw, bh, 8, 4)).unwrap() else { panic!("no flow at 1536x896") };
        assert_eq!((flow.len(), mask.len()), (768 * 448 * 4, 768 * 448));
        let avg = average_motion(&flow, 768, 448);
        eprintln!("1536x896, half-size map: {avg:?}");
        assert!((avg[0] + 2.0).abs() < 1.0 && (avg[2] - 2.0).abs() < 1.0, "{avg:?}");
        // The fixed-size model (the fallback) still works.
        let mut f = Engine::new(rt, &dir.join("rife_native.onnx"), None, W, H).unwrap();
        f.resizable = false;
        assert!(!f.start_resize(640, 384));
        let _ = f.frame(2, 1, pic(W, H, 0, 0)).unwrap();
        assert!(matches!(f.frame(2, 2, pic(W, H, 8, 4)).unwrap(), Outcome::Flow { .. }));
    }

    #[test]
    fn full_level_follows_the_video() {
        assert_eq!(Level::Full.size(Some((1920, 1080))), (1920, 1152));
        assert_eq!(Level::Full.size(Some((3840, 2160))), (3840, 2176));
        assert_eq!(Level::Full.size(Some((854, 480))), (896, 512));
        assert_eq!(Level::Full.size(Some((320, 240))), (640, 384));
        assert_eq!(Level::Full.size(None), (1920, 1152));
        assert_eq!(Level::from_name("medium"), Some(Level::Medium));
    }
}
