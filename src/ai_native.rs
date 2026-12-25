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

// ---------------------------------------------------------------------------------------------------------
// The engine

/// What the engine does with one frame.
pub enum Outcome {
    /// The motion between the page's previous frame and this one: `flow` is RGBA half floats (motion to the
    /// earlier frame in R,G and to this one in B,A, in pixels of the W x H map), `mask` one half float a pixel.
    Flow { flow: Vec<u16>, mask: Vec<u16>, ms: f32 },
    /// The first frame, or one after a gap: kept for the next one.
    Skip,
    /// A scene change: no in-between frames across it.
    Cut,
}

pub struct Engine {
    session: ort::session::Session,
    w: usize,
    h: usize,
    /// The model's input [1, 11, H, W]: earlier frame RGB, later frame RGB, the moment (0.5), the
    /// horizontal and vertical position grids, and the size of a pixel on each axis.
    input: Vec<f32>,
    /// Each page's previous frame (RGB planes, 0..1) and its number.
    prev: HashMap<u64, (u32, Vec<f32>)>,
    pub backend: &'static str,
}

/// Where the engine runs.
pub enum Backend<'a> {
    /// TensorRT for RTX, from the downloaded runtime folder; compiled kernels are kept in `cache`.
    TensorRtRtx { pack: &'a Path, cache: &'a Path },
    /// The CPU, from an ONNX Runtime library file (for tests).
    Cpu { dylib: &'a Path },
}

impl Engine {
    pub fn new(backend: Backend, model: &Path, w: usize, h: usize) -> Result<Engine, String> {
        let err = |e: &dyn std::fmt::Display| e.to_string();
        let (session, name) = match backend {
            Backend::TensorRtRtx { pack, cache } => {
                #[cfg(windows)]
                unsafe {
                    // The plug-in loads TensorRT and CUDA from its own folder.
                    use windows::core::HSTRING;
                    let _ = windows::Win32::System::LibraryLoader::SetDllDirectoryW(&HSTRING::from(pack.as_os_str()));
                }
                // ONNX Runtime's own messages, kept to explain a failure.
                let log: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
                let sink = log.clone();
                let logger: ort::logging::LoggerFunction = std::sync::Arc::new(move |level, _cat, _id, _loc, msg: &str| {
                    if level >= ort::logging::LogLevel::Info {
                        let mut l = sink.lock().unwrap();
                        if l.len() >= 40 {
                            l.remove(0);
                        }
                        l.push(msg.chars().take(300).collect());
                    }
                });
                let explain = |what: String| {
                    let l = log.lock().unwrap();
                    if l.is_empty() { what } else { format!("{what} [ONNX Runtime: {}]", l.join(" | ")) }
                };
                let env = ort::init_from(pack.join("onnxruntime.dll"))
                    .map_err(|e| err(&e))?
                    .with_name("oxide-ai")
                    .with_logger(logger)
                    .build()
                    .map_err(|e| err(&e))?;
                env.register_ep_library("NvTensorRTRTX", pack.join("onnxruntime_providers_nv_tensorrt_rtx.dll"))
                    .map_err(|e| explain(format!("TensorRT for RTX did not load: {e}")))?;
                let devices: Vec<_> = env
                    .devices()
                    .filter(|d| d.ep().map_or(false, |n| n.contains(EP)) && d.hardware_device().ty() == ort::memory::DeviceType::GPU)
                    .take(1)
                    .collect();
                if devices.is_empty() {
                    let seen: Vec<String> = env
                        .devices()
                        .map(|d| format!("{} on {:?} {}", d.ep().unwrap_or("?"), d.hardware_device().ty(), d.hardware_device().vendor().unwrap_or("?")))
                        .collect();
                    return Err(explain(format!("TensorRT for RTX found no graphics card it supports (devices: {})", seen.join(", "))));
                }
                // Options are named after the provider exactly as it reports itself.
                let ep = devices[0].ep().unwrap_or(EP).to_string();
                let _ = fs::create_dir_all(cache);
                let shape = format!("input:1x11x{h}x{w}");
                let opts: Vec<(String, String)> = vec![
                    (format!("{ep}.nv_runtime_cache_path"), cache.to_string_lossy().into_owned()),
                    (format!("{ep}.nv_profile_min_shapes"), shape.clone()),
                    (format!("{ep}.nv_profile_opt_shapes"), shape.clone()),
                    (format!("{ep}.nv_profile_max_shapes"), shape),
                    (format!("{ep}.enable_cuda_graph"), "0".into()),
                ];
                let session = ort::session::Session::builder(&env)
                    .map_err(|e| err(&e))?
                    .with_devices(devices, Some(&opts))
                    .map_err(|e| err(&e))?
                    .commit_from_file(model)
                    .map_err(|e| explain(format!("TensorRT for RTX could not prepare RIFE: {e}")))?;
                (session, "TensorRT for RTX")
            }
            Backend::Cpu { dylib } => {
                let env = ort::init_from(dylib).map_err(|e| err(&e))?.build().map_err(|e| err(&e))?;
                let session = ort::session::Session::builder(&env)
                    .map_err(|e| err(&e))?
                    .commit_from_file(model)
                    .map_err(|e| err(&e))?;
                (session, "CPU")
            }
        };
        let plane = w * h;
        let mut input = vec![0f32; 11 * plane];
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                input[6 * plane + i] = 0.5;
                input[7 * plane + i] = 2.0 * x as f32 / (w - 1) as f32 - 1.0;
                input[8 * plane + i] = 2.0 * y as f32 / (h - 1) as f32 - 1.0;
                input[9 * plane + i] = 2.0 / (w - 1) as f32;
                input[10 * plane + i] = 2.0 / (h - 1) as f32;
            }
        }
        Ok(Engine { session, w, h, input, prev: HashMap::new(), backend: name })
    }

    /// Runs once on a blank pair (the first run is the slow one), returning how long a run takes.
    pub fn warm_up(&mut self) -> Result<f32, String> {
        let blank = vec![0f32; 3 * self.w * self.h];
        self.run(&blank.clone(), &blank)?;
        let t = Instant::now();
        self.run(&blank.clone(), &blank)?;
        Ok(t.elapsed().as_secs_f32() * 1000.0)
    }

    /// Forgets a page's previous frame.
    pub fn forget(&mut self, key: u64) {
        self.prev.remove(&key);
    }

    /// A new frame from page `key`: `rgba` is W x H x 4 bytes, top row first. Frames must be numbered in order;
    /// a frame that doesn't follow the previous one only starts a new pair.
    pub fn frame(&mut self, key: u64, id: u32, rgba: &[u8]) -> Result<Outcome, String> {
        let plane = self.w * self.h;
        if rgba.len() < plane * 4 {
            return Err("frame too small".into());
        }
        let mut cur = vec![0f32; 3 * plane];
        for (i, px) in rgba[..plane * 4].chunks_exact(4).enumerate() {
            cur[i] = px[0] as f32 / 255.0;
            cur[plane + i] = px[1] as f32 / 255.0;
            cur[2 * plane + i] = px[2] as f32 / 255.0;
        }
        let before = self.prev.insert(key, (id, cur));
        let Some((prev_id, prev)) = before else { return Ok(Outcome::Skip) };
        if prev_id.wrapping_add(1) != id {
            return Ok(Outcome::Skip);
        }
        let cur = &self.prev[&key].1;
        // A cut: the average difference is large.
        let mut diff = 0f32;
        let step = 7;
        let mut n = 0;
        for i in (0..3 * plane).step_by(step) {
            diff += (cur[i] - prev[i]).abs();
            n += 1;
        }
        if diff / n as f32 > 0.22 {
            return Ok(Outcome::Cut);
        }
        let cur = cur.clone();
        let t = Instant::now();
        let (flow, mask) = self.run(&prev, &cur)?;
        Ok(Outcome::Flow { flow, mask, ms: t.elapsed().as_secs_f32() * 1000.0 })
    }

    /// RIFE on one pair of frames (RGB planes): the motion map, interleaved, and the mask, as half floats.
    fn run(&mut self, a: &[f32], b: &[f32]) -> Result<(Vec<u16>, Vec<u16>), String> {
        let plane = self.w * self.h;
        self.input[..3 * plane].copy_from_slice(&a[..3 * plane]);
        self.input[3 * plane..6 * plane].copy_from_slice(&b[..3 * plane]);
        let shape = [1usize, 11, self.h, self.w];
        let tensor = ort::value::TensorRef::from_array_view((shape, &self.input[..])).map_err(|e| e.to_string())?;
        let outputs = self.session.run(ort::inputs!["input" => tensor]).map_err(|e| e.to_string())?;
        let (_, f) = outputs["flow"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        let (_, m) = outputs["mask"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        if f.len() < 4 * plane || m.len() < plane {
            return Err("RIFE returned the wrong size".into());
        }
        use half::slice::{HalfBitsSliceExt, HalfFloatSliceExt};
        let mut planes = vec![0u16; 4 * plane];
        planes.as_mut_slice().reinterpret_cast_mut::<half::f16>().convert_from_f32_slice(&f[..4 * plane]);
        let mut flow = vec![0u16; 4 * plane];
        for i in 0..plane {
            flow[4 * i] = planes[i];
            flow[4 * i + 1] = planes[plane + i];
            flow[4 * i + 2] = planes[2 * plane + i];
            flow[4 * i + 3] = planes[3 * plane + i];
        }
        let mut mask = vec![0u16; plane];
        mask.as_mut_slice().reinterpret_cast_mut::<half::f16>().convert_from_f32_slice(&m[..plane]);
        Ok((flow, mask))
    }
}

// ---------------------------------------------------------------------------------------------------------
// The worker thread

/// Work for the engine.
/// `key` names one page frame: the tab's id in the high 32 bits, the frame's number (0: top) in the low.
pub enum Job {
    Frame { key: u64, id: u32, rgba: Vec<u8> },
    Forget { key: u64 },
}

/// What the engine sends back.
pub enum Reply {
    /// Ready, on `gpu`, a run taking `ms`.
    Ready { backend: &'static str, ms: f32 },
    /// It couldn't start; AI motion stays on WebGPU.
    Failed(String),
    Flow { key: u64, id: u32, flow: Vec<u16>, mask: Vec<u16>, ms: f32 },
    Skip { key: u64, id: u32 },
    Cut { key: u64, id: u32 },
}

/// Starts the engine on its own thread. The first start on a PC compiles RIFE for its card (TensorRT for
/// RTX keeps the result in `cache`, so later starts are quick).
pub fn spawn(pack: PathBuf, model: PathBuf, cache: PathBuf, send: impl Fn(Reply) + Send + 'static) -> mpsc::Sender<Job> {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("oxide-ai".into())
        .spawn(move || {
            let started = Engine::new(Backend::TensorRtRtx { pack: &pack, cache: &cache }, &model, W, H)
                .and_then(|mut e| e.warm_up().map(|ms| (e, ms)));
            let mut engine = match started {
                Ok((e, ms)) => {
                    send(Reply::Ready { backend: e.backend, ms });
                    e
                }
                Err(e) => {
                    send(Reply::Failed(e));
                    return;
                }
            };
            while let Ok(job) = rx.recv() {
                // Only the newest frame of each page matters: drop older ones still waiting.
                let mut jobs = vec![job];
                while let Ok(more) = rx.try_recv() {
                    jobs.push(more);
                }
                let mut latest: HashMap<u64, (u32, Vec<u8>)> = HashMap::new();
                for job in jobs {
                    match job {
                        Job::Forget { key } => {
                            latest.remove(&key);
                            engine.forget(key);
                        }
                        Job::Frame { key, id, rgba } => {
                            if let Some((old, _)) = latest.insert(key, (id, rgba)) {
                                send(Reply::Skip { key, id: old });
                            }
                        }
                    }
                }
                for (key, (id, rgba)) in latest {
                    match engine.frame(key, id, &rgba) {
                        Ok(Outcome::Flow { flow, mask, ms }) => send(Reply::Flow { key, id, flow, mask, ms }),
                        Ok(Outcome::Skip) => send(Reply::Skip { key, id }),
                        Ok(Outcome::Cut) => send(Reply::Cut { key, id }),
                        Err(_) => send(Reply::Skip { key, id }),
                    }
                }
            }
        })
        .expect("thread");
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the engine on the CPU with ONNX Runtime from $ORT_TEST_DYLIB (skipped without it), on a picture
    /// and the same picture moved 8 pixels right and 4 down: the motion halfway must be about (-4, -2) to
    /// the earlier frame and (+4, +2) to the later one.
    #[test]
    #[ignore]
    fn rife_finds_the_motion() {
        let Some(dylib) = std::env::var_os("ORT_TEST_DYLIB") else { return };
        let model = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("extensions/wideglide/ai/rife_flow_fp16.onnx");
        let (w, h) = (384, 256);
        let mut e = Engine::new(Backend::Cpu { dylib: Path::new(&dylib) }, &model, w, h).unwrap();
        let pic = |dx: usize, dy: usize| {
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
        };
        assert!(matches!(e.frame(1, 1, &pic(0, 0)).unwrap(), Outcome::Skip));
        let Outcome::Flow { flow, mask, .. } = e.frame(1, 2, &pic(8, 4)).unwrap() else { panic!("no flow") };
        assert_eq!(flow.len(), w * h * 4);
        assert_eq!(mask.len(), w * h);
        // Average over the middle, away from the edges.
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
        let avg: Vec<f32> = sum.iter().map(|s| s / n).collect();
        eprintln!("average motion: {avg:?}");
        assert!((avg[0] + 4.0).abs() < 1.0 && (avg[1] + 2.0).abs() < 1.0, "{avg:?}");
        assert!((avg[2] - 4.0).abs() < 1.0 && (avg[3] - 2.0).abs() < 1.0, "{avg:?}");
        // A cut is spotted.
        let noise: Vec<u8> = (0..w * h * 4).map(|i| ((i * 2654435761usize) >> 13) as u8).collect();
        assert!(matches!(e.frame(1, 3, &noise).unwrap(), Outcome::Cut));
    }
}
