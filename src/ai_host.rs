//! Oxide's side of the experimental native AI motion: picks the engine for this PC's graphics card, downloads
//! TensorRT for RTX when the card supports it, runs RIFE on a worker thread, and passes frames and motion maps
//! to pages through shared memory (see `ai_native.rs` and `ai_bridge.js`).

#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::mpsc;

use serde_json::{json, Value};

use crate::ai_native::{self, Job, Level, Reply};
use crate::{builtin, App, UserEvent};

/// Where the native engine stands. Shown in Settings and sent to pages.
#[derive(Clone, Default)]
pub enum AiStatus {
    /// Not looked at yet (AI motion hasn't been used since Oxide started).
    #[default]
    Idle,
    /// Looking at the graphics card (on a background thread: NVIDIA's driver library can take a second to open).
    Checking,
    /// This PC runs AI motion on WebGPU (the reason, for Settings).
    WebGpu(String),
    /// Downloading TensorRT for RTX (percent, card name).
    Downloading(u8, String),
    /// Starting the engine (card name). The first start on a PC compiles RIFE for the card.
    Preparing(String),
    /// Running (engine, card name, milliseconds a frame).
    Ready(&'static str, String, f32),
    /// Couldn't start; AI motion runs on WebGPU.
    Failed(String),
}

#[derive(Default)]
pub struct AiState {
    pub status: AiStatus,
    pub jobs: Option<mpsc::Sender<Job>>,
    pub gpu: Option<ai_native::Gpu>,
    /// The toolbar pill shows "ready" or a failure until then.
    pub pill_until: Option<std::time::Instant>,
    /// For the details panel: the latest stats (and when they came), where ONNX Runtime placed the model, how
    /// long the first run took, and when the stats were last written to oxide.log.
    pub stats: Option<(std::time::Instant, ai_native::Stats)>,
    pub placement: String,
    pub warm_ms: f32,
    pub logged: Option<std::time::Instant>,
    /// The size the engine works at now, the one being compiled, and whether it can change size at all.
    pub size: (usize, usize),
    pub target: Option<(usize, usize)>,
    pub resizable: bool,
    /// The playing video's size and frame rate (from the page that sent the latest frame).
    pub video: Option<(u32, u32)>,
    pub src_fps: f32,
    /// From the page: ms from sending a frame to Oxide having copied it, and ms the page spends copying one.
    pub handoff: (f32, f32),
    /// How the page copies frames (webgl, videoframe or canvas).
    pub copy_path: String,
    /// Auto: the level it's at, when it last changed, and a level it stepped down from (not tried again for a minute).
    pub auto_level: Option<Level>,
    pub auto_changed: Option<std::time::Instant>,
    pub auto_no_up: Option<(Level, std::time::Instant)>,
}

impl AiState {
    /// The level the setting asks for now (Auto: the level it has chosen).
    pub fn level(&self, setting: &str) -> Level {
        Level::from_name(setting).unwrap_or(self.auto_level.unwrap_or(Level::High))
    }
}

impl AiStatus {
    /// (state for WideGlide, sentence for Settings)
    pub fn describe(&self) -> (&'static str, String) {
        match self {
            AiStatus::Idle => ("idle", "Looks at your graphics card when AI motion is first used.".into()),
            AiStatus::Checking => ("preparing", "Looking at your graphics card…".into()),
            AiStatus::WebGpu(why) => ("webgpu", format!("{why}.")),
            AiStatus::Downloading(p, gpu) => (
                "preparing",
                format!(
                    "Downloading NVIDIA TensorRT for RTX for your {gpu}: {p}% of about 120 MB (once only). \
                     Until it's ready, AI motion runs on WebGPU."
                ),
            ),
            AiStatus::Preparing(gpu) => (
                "preparing",
                format!("Preparing TensorRT for RTX on your {gpu}. The first time takes a little while; AI motion runs on WebGPU meanwhile."),
            ),
            AiStatus::Ready(engine, gpu, ms) => ("ready", format!("Running on {engine} on your {gpu} ({ms:.1} ms a frame).")),
            AiStatus::Failed(e) => {
                // The full message (with ONNX Runtime's log) is in oxide.log; Settings gets its start.
                let short: String = e.split(" [ONNX Runtime:").next().unwrap_or(e).chars().take(200).collect();
                ("webgpu", format!("TensorRT for RTX could not start ({short}), so AI motion runs on WebGPU."))
            }
        }
    }
}

/// A page frame's key for the engine: the tab's id, then the frame's number (0: the top frame).
fn key(tab: u32, frame: u32) -> u64 {
    ((tab as u64) << 32) | frame as u64
}

impl Reply {
    pub fn tab(&self) -> Option<u32> {
        match self {
            Reply::Flow { key, .. } | Reply::Skip { key, .. } | Reply::Cut { key, .. } => Some((key >> 32) as u32),
            Reply::Ready { .. } | Reply::Failed(_) | Reply::Stats(_) | Reply::Resized { .. } | Reply::ResizeFailed { .. } => None,
        }
    }
}

/// Where things sit in a page's shared buffer. Two of everything: the page fills one frame slot while Oxide still
/// has the other on its way, and Oxide writes one answer while the page may still be reading the one before, so
/// a hand-off that takes longer than a video frame never costs a frame.
struct Layout {
    input: usize,
    flow: usize,
    mask: usize,
}

impl Layout {
    fn input_at(&self, slot: usize) -> usize {
        (slot & 1) * self.input
    }
    fn flow_at(&self, slot: usize) -> usize {
        2 * self.input + (slot & 1) * (self.flow + self.mask)
    }
    fn mask_at(&self, slot: usize) -> usize {
        self.flow_at(slot) + self.flow
    }
    fn total(&self) -> usize {
        2 * (self.input + self.flow + self.mask)
    }
}

fn layout((w, h): (usize, usize)) -> Layout {
    let (fw, fh) = ai_native::flow_size((w, h));
    Layout { input: w * h * 4, flow: fw * fh * 8, mask: fw * fh * 2 }
}

impl App {
    /// A message from a page's AI bridge, in the top frame (0) or an iframe.
    pub(crate) fn ai_page(&mut self, tab: u32, frame: u32, msg: &Value) {
        let Some(index) = self.tab_index(tab) else { return };
        match msg.get("a").and_then(Value::as_str).unwrap_or("") {
            "hello" => {
                if !self.shared.store.lock().unwrap().settings.ai_motion {
                    self.ai_tell(index, frame, json!({"op": "state", "state": "webgpu", "text": ""}));
                    return;
                }
                self.tabs[index].ai_waiting.insert(frame);
                self.ai_start();
                self.ai_answer(index, frame);
            }
            "bye" => {
                self.tabs[index].ai_waiting.remove(&frame);
                self.ai_drop_frame(index, frame);
            }
            "frame" => {
                let id = msg.get("id").and_then(Value::as_u64).unwrap_or(0) as u32;
                let mut video_changed = false;
                let jobs = {
                    let mut ai = self.shared.ai.lock().unwrap();
                    let (vw, vh) = (msg.get("vw").and_then(Value::as_u64).unwrap_or(0), msg.get("vh").and_then(Value::as_u64).unwrap_or(0));
                    if vw > 0 && vh > 0 && ai.video != Some((vw as u32, vh as u32)) {
                        ai.video = Some((vw as u32, vh as u32));
                        video_changed = true;
                    }
                    if let Some(fps) = msg.get("fps").and_then(Value::as_f64).filter(|f| *f > 1.0 && *f < 500.0) {
                        ai.src_fps = fps as f32;
                    }
                    let num = |k: &str| msg.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    ai.handoff = (num("rt"), num("cp"));
                    if let Some(p) = msg.get("path").and_then(Value::as_str).filter(|p| *p != ai.copy_path) {
                        ai.copy_path = p.to_string();
                    }
                    ai.jobs.clone()
                };
                // On Full, a video of another size needs RIFE at another size.
                if video_changed {
                    self.ai_apply_level();
                }
                let slot = msg.get("slot").and_then(Value::as_u64).unwrap_or(0) as usize;
                #[cfg(windows)]
                if let (Some((buf, size)), Some(jobs)) = (self.tabs[index].ai_bufs.get(&frame), jobs.as_ref()) {
                    let l = layout(*size);
                    let at = l.input_at(slot);
                    let rgba = ai_native::par_to_vec(&buf.bytes()[at..at + l.input]);
                    if jobs.send(Job::Frame { key: key(tab, frame), id, rgba }).is_ok() {
                        // The page's frame slot is free again (the frame was copied). The pill stays up while
                        // frames come, even when the AI is behind or resizing.
                        self.ai_tell(index, frame, json!({"op": "took", "id": id, "slot": slot}));
                        self.ai_mark_live(index, None);
                        return;
                    }
                }
                let _ = jobs;
                self.ai_tell(index, frame, json!({"op": "took", "id": id, "slot": slot}));
                self.ai_tell(index, frame, json!({"op": "skip", "id": id}));
            }
            _ => {}
        }
    }

    /// An iframe went away.
    pub(crate) fn ai_frame_gone(&mut self, tab: u32, frame: u32) {
        if let Some(index) = self.tab_index(tab) {
            self.tabs[index].ai_waiting.remove(&frame);
            self.ai_drop_frame(index, frame);
        }
    }

    /// Looks at the graphics card the first time, then downloads or starts the engine as needed.
    pub(crate) fn ai_start(&mut self) {
        let status = self.shared.ai.lock().unwrap().status.clone();
        match status {
            AiStatus::Idle => {}
            // Try again after a failure only when the setting is switched off and on.
            _ => return,
        }
        // The card is looked at on a background thread, so nothing in Oxide (or a playing video) waits for it.
        self.shared.ai.lock().unwrap().status = AiStatus::Checking;
        self.ai_push_pill();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = proxy.send_event(UserEvent::AiDetected(ai_native::detect_gpu()));
        });
    }

    /// The graphics card has been looked at: download or start the engine as needed.
    pub(crate) fn ai_detected(&mut self, gpu: Option<ai_native::Gpu>) {
        if !matches!(self.shared.ai.lock().unwrap().status, AiStatus::Checking) {
            return; // switched off meanwhile
        }
        let next = match &gpu {
            None => AiStatus::WebGpu("No NVIDIA RTX graphics card was found, so AI motion runs on WebGPU".into()),
            Some(g) if !g.supported() => AiStatus::WebGpu(g.why_not()),
            Some(g) => {
                let dir = ai_native::pack_dir(&self.shared.root_dir);
                if ai_native::pack_ready(&dir) {
                    AiStatus::Preparing(g.name.clone())
                } else {
                    AiStatus::Downloading(0, g.name.clone())
                }
            }
        };
        {
            let mut ai = self.shared.ai.lock().unwrap();
            ai.gpu = gpu.clone();
            ai.status = next.clone();
        }
        builtin::log(&self.shared.data_dir, &format!("AI motion: {}", next.describe().1));
        self.ai_push_pill();
        match next {
            AiStatus::Preparing(_) => self.ai_spawn(),
            AiStatus::Downloading(_, name) => {
                let shared = self.shared.clone();
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let dir = ai_native::pack_dir(&shared.root_dir);
                    let last = std::cell::Cell::new(255u8);
                    let result = ai_native::install_pack(&dir, &|done, total| {
                        let p = (done * 100 / total.max(1)).min(99) as u8;
                        if p != last.get() {
                            last.set(p);
                            shared.ai.lock().unwrap().status = AiStatus::Downloading(p, name.clone());
                            let _ = proxy.send_event(UserEvent::AiProgress);
                        }
                    });
                    let status = match &result {
                        Ok(()) => AiStatus::Preparing(name.clone()),
                        Err(e) => AiStatus::Failed(e.clone()),
                    };
                    builtin::log(&shared.data_dir, &format!("AI motion: {}", status.describe().1));
                    shared.ai.lock().unwrap().status = status;
                    let _ = proxy.send_event(UserEvent::AiPackDone(result.is_ok()));
                });
            }
            _ => {}
        }
    }

    /// The download finished.
    pub(crate) fn ai_pack_done(&mut self, ok: bool) {
        if !ok {
            self.ai_flash_pill();
        }
        self.ai_push_pill();
        if ok && self.shared.store.lock().unwrap().settings.ai_motion {
            self.ai_spawn();
        } else {
            self.ai_answer_all();
        }
    }

    fn ai_spawn(&mut self) {
        let pack = ai_native::pack_dir(&self.shared.root_dir);
        let cache = self.shared.root_dir.join("ai").join("cache");
        let folder = builtin::wideglide_folder(&self.shared.data_dir).join("ai");
        let (model, fallback) = (folder.join("rife_native_any.onnx"), folder.join("rife_native.onnx"));
        let size = {
            let setting = self.shared.store.lock().unwrap().settings.ai_res.clone();
            let ai = self.shared.ai.lock().unwrap();
            ai.level(&setting).size(ai.video)
        };
        if !model.is_file() {
            self.shared.ai.lock().unwrap().status = AiStatus::Failed("WideGlide's model file is missing".into());
            self.ai_answer_all();
            return;
        }
        let proxy = self.proxy.clone();
        let jobs = ai_native::spawn(pack, model, fallback, cache, size, move |reply| {
            let _ = proxy.send_event(UserEvent::Ai(reply));
        });
        self.shared.ai.lock().unwrap().jobs = Some(jobs);
    }

    /// Something from the engine. Replies about a tab arrive with that tab's window current.
    pub(crate) fn ai_reply(&mut self, reply: Reply) {
        match reply {
            Reply::Resized { size, placement } => {
                builtin::log(&self.shared.data_dir, &format!("AI motion: now working at {}x{} ({placement})", size.0, size.1));
                {
                    let mut ai = self.shared.ai.lock().unwrap();
                    ai.size = size;
                    ai.placement = placement;
                    if ai.target == Some(size) {
                        ai.target = None;
                    }
                }
                // Every page using the engine gets memory for the new size.
                self.for_all_windows(|app| {
                    for index in 0..app.tabs.len() {
                        #[cfg(windows)]
                        {
                            let frames: Vec<u32> = app.tabs[index].ai_bufs.keys().copied().collect();
                            for frame in frames {
                                app.ai_answer(index, frame);
                            }
                        }
                        let _ = index;
                    }
                });
                self.ai_push_details();
            }
            Reply::ResizeFailed { size, error } => {
                builtin::log(&self.shared.data_dir, &format!("AI motion: couldn't change to {}x{}: {error}", size.0, size.1));
                let mut ai = self.shared.ai.lock().unwrap();
                ai.target = None;
                // Auto doesn't try that size again for a while.
                if let Some(l) = ai.auto_level {
                    ai.auto_no_up = Some((l, std::time::Instant::now()));
                }
                drop(ai);
                self.ai_push_details();
            }
            Reply::Stats(stats) => {
                self.ai_auto(&stats);
                let now = std::time::Instant::now();
                let write = {
                    let mut ai = self.shared.ai.lock().unwrap();
                    ai.stats = Some((now, stats.clone()));
                    let due = ai.logged.map_or(true, |t| now.duration_since(t).as_secs() >= 30);
                    if due {
                        ai.logged = Some(now);
                    }
                    due
                };
                if write {
                    let ((rt, cp), how) = { let ai = self.shared.ai.lock().unwrap(); (ai.handoff, ai.copy_path.clone()) };
                    builtin::log(&self.shared.data_dir, &format!("AI motion: {}; page: copy {cp:.1} ms ({how}), hand-off to Oxide {rt:.1} ms", stats.line()));
                }
                self.ai_push_details();
            }
            Reply::Ready { backend, ms, placement, size, resizable } => {
                builtin::log(&self.shared.data_dir, &format!("AI motion: model placement: {placement}"));
                {
                    let mut ai = self.shared.ai.lock().unwrap();
                    ai.placement = placement;
                    ai.warm_ms = ms;
                    ai.size = size;
                    ai.resizable = resizable;
                    ai.target = None;
                    ai.auto_changed = Some(std::time::Instant::now());
                }
                // The video's size may be known only now (Full).
                self.ai_apply_level();
                // Switched off while it was starting.
                if self.shared.ai.lock().unwrap().jobs.is_none() {
                    return;
                }
                let gpu = self.shared.ai.lock().unwrap().gpu.as_ref().map(|g| g.name.clone()).unwrap_or_default();
                let status = AiStatus::Ready(backend, gpu, ms);
                builtin::log(&self.shared.data_dir, &format!("AI motion: {}", status.describe().1));
                self.shared.ai.lock().unwrap().status = status;
                self.ai_flash_pill();
                self.ai_push_pill();
                self.ai_answer_all();
            }
            Reply::Failed(e) => {
                builtin::log(&self.shared.data_dir, &format!("AI motion: TensorRT for RTX failed: {e}"));
                let status = AiStatus::Failed(e);
                builtin::log(&self.shared.data_dir, &format!("AI motion: {}", status.describe().1));
                {
                    let mut ai = self.shared.ai.lock().unwrap();
                    ai.status = status;
                    ai.jobs = None;
                }
                self.ai_flash_pill();
                self.ai_push_pill();
                self.ai_answer_all();
            }
            Reply::Flow { key, id, flow, mask, ms } => {
                let (tab, frame) = ((key >> 32) as u32, key as u32);
                let Some(index) = self.tab_index(tab) else { return };
                #[cfg(windows)]
                if let Some((buf, size)) = self.tabs[index].ai_bufs.get_mut(&frame) {
                    let l = layout(*size);
                    let slot = (id & 1) as usize;
                    let (fb, mb) = (l.flow_at(slot), l.mask_at(slot));
                    let bytes = buf.bytes_mut();
                    // Half floats as the page reads them (little-endian, as on every Windows PC): a straight copy.
                    let as_bytes = |v: &[u16]| unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2) };
                    if flow.len() * 2 == l.flow && mask.len() * 2 == l.mask {
                        ai_native::par_copy(&mut bytes[fb..fb + l.flow], as_bytes(&flow));
                        ai_native::par_copy(&mut bytes[mb..mb + l.mask], as_bytes(&mask));
                        self.ai_tell(index, frame, json!({"op": "flow", "id": id, "slot": slot, "ms": (ms * 10.0).round() / 10.0}));
                        self.ai_mark_live(index, Some(ms));
                        return;
                    }
                }
                let _ = (flow, mask, ms);
                self.ai_tell(index, frame, json!({"op": "skip", "id": id}));
            }
            Reply::Skip { key, id } | Reply::Cut { key, id } => {
                if let Some(index) = self.tab_index((key >> 32) as u32) {
                    self.ai_tell(index, key as u32, json!({"op": "skip", "id": id}));
                }
            }
        }
    }

    /// Tells every waiting page, in every window, where the engine stands.
    fn ai_answer_all(&mut self) {
        self.for_all_windows(|app| {
            for index in 0..app.tabs.len() {
                let waiting: Vec<u32> = app.tabs[index].ai_waiting.iter().copied().collect();
                for frame in waiting {
                    app.ai_answer(index, frame);
                }
            }
        });
    }

    /// Gives a waiting page frame the shared memory once the engine is ready, or tells it where things stand.
    fn ai_answer(&mut self, index: usize, frame: u32) {
        let status = self.shared.ai.lock().unwrap().status.clone();
        if let AiStatus::Ready(engine, _, ms) = status {
            #[cfg(windows)]
            {
                let dims = self.shared.ai.lock().unwrap().size;
                let l = layout(dims);
                let (fw, fh) = ai_native::flow_size(dims);
                let info = json!({
                    "oxideAi": 2, "w": dims.0, "h": dims.1, "fw": fw, "fh": fh,
                    "input": [l.input_at(0), l.input_at(1)], "flow": [l.flow_at(0), l.flow_at(1)], "mask": [l.mask_at(0), l.mask_at(1)],
                    "backend": engine, "ms": ms,
                });
                self.ai_drop_frame(index, frame);
                let size = l.total();
                let tab = &self.tabs[index];
                let made = if frame == 0 {
                    crate::win::post_shared_buffer(&tab.webview, size, &info.to_string())
                } else {
                    match self.tab_frames.get(&tab.id) {
                        Some(frames) => frames.post_shared_buffer(&tab.webview, frame, size, &info.to_string()),
                        None => Err("the frame is gone".into()),
                    }
                };
                match made {
                    Ok(buf) => {
                        self.tabs[index].ai_bufs.insert(frame, (buf, dims));
                        self.tabs[index].ai_waiting.remove(&frame);
                        return;
                    }
                    Err(e) => {
                        builtin::log(&self.shared.data_dir, &format!("AI motion: no shared memory for a page: {e}"));
                        self.ai_tell(index, frame, json!({"op": "state", "state": "webgpu", "text": format!("Shared memory failed: {e}")}));
                        return;
                    }
                }
            }
            #[cfg(not(windows))]
            let _ = (engine, ms);
        }
        let (state, text) = status.describe();
        self.ai_tell(index, frame, json!({"op": "state", "state": state, "text": text}));
    }

    /// Lets a page frame go: its shared memory is closed and the engine forgets its last frame.
    pub(crate) fn ai_drop_frame(&mut self, index: usize, frame: u32) {
        #[cfg(windows)]
        if self.tabs[index].ai_bufs.remove(&frame).is_some() {
            let k = key(self.tabs[index].id, frame);
            let _ = self.shared.ai.lock().unwrap().jobs.as_ref().map(|j| j.send(Job::Forget { key: k }));
        }
        let _ = (index, frame);
    }

    /// Lets every frame of a page go (it's navigating away or closing).
    pub(crate) fn ai_drop_tab(&mut self, index: usize) {
        self.tabs[index].ai_waiting.clear();
        #[cfg(windows)]
        {
            let frames: Vec<u32> = self.tabs[index].ai_bufs.keys().copied().collect();
            for frame in frames {
                self.ai_drop_frame(index, frame);
            }
        }
    }

    /// AI motion switched on or off in Settings.
    pub(crate) fn ai_setting(&mut self, on: bool) {
        if on {
            // A failed or WebGPU-only result is looked at again.
            {
                let mut ai = self.shared.ai.lock().unwrap();
                if matches!(ai.status, AiStatus::Failed(_) | AiStatus::WebGpu(_)) {
                    ai.status = AiStatus::Idle;
                }
            }
            self.ai_start();
        } else {
            self.for_all_windows(|app| {
                for index in 0..app.tabs.len() {
                    app.ai_drop_tab(index);
                }
            });
            // Stopping the engine frees the graphics card's memory; it starts again when needed.
            let mut ai = self.shared.ai.lock().unwrap();
            ai.jobs = None;
            if !matches!(ai.status, AiStatus::Downloading(..)) {
                ai.status = AiStatus::Idle;
            }
            ai.pill_until = None;
            drop(ai);
            self.ai_push_pill();
        }
    }

    /// A motion map went to a tab: the live pill shows on its window while frames keep coming (it's sent at
    /// most twice a second, and hides by itself when they stop).
    fn ai_mark_live(&mut self, index: usize, ms: Option<f32>) {
        let now = std::time::Instant::now();
        let tab = &mut self.tabs[index];
        let (avg, flow_at) = match (ms, tab.ai_live) {
            (Some(ms), Some((_, a, Some(_)))) => (a * 0.9 + ms * 0.1, Some(now)),
            (Some(ms), _) => (ms, Some(now)),
            (None, Some((_, a, f))) => (a, f),
            (None, None) => (0.0, None),
        };
        tab.ai_live = Some((now, avg, flow_at));
        if index == self.active && tab.ai_pushed.map_or(true, |t| now.duration_since(t).as_millis() >= 500) {
            tab.ai_pushed = Some(now);
            let js = format!("window.rbAi && (window.__aiLast = JSON.stringify({0}), rbAi({0}))", self.ai_pill());
            let _ = self.toolbar.evaluate_script(&js);
        }
    }

    /// What the toolbar pill shows (null: hidden).
    pub(crate) fn ai_pill(&self) -> Value {
        let ai = self.shared.ai.lock().unwrap();
        let recent = ai.pill_until.map_or(false, |t| std::time::Instant::now() < t);
        // Frames are flowing in this window's tab right now.
        let live = self
            .tabs
            .get(self.active)
            .and_then(|t| t.ai_live)
            .filter(|(t, _, _)| t.elapsed().as_millis() < 4000)
            .map(|(_, ms, f)| (ms, f.map_or(false, |f| f.elapsed().as_millis() < 2000)));
        let gpu = ai.gpu.as_ref().map(|g| g.name.clone()).unwrap_or_default();
        match &ai.status {
            AiStatus::Downloading(p, _) => json!({
                "text": format!("AI motion {p}%"), "pct": p, "kind": "busy",
                "title": format!("Downloading NVIDIA TensorRT for RTX for your {gpu} (about 120 MB, once only). AI motion runs on WebGPU until it's ready. Click for Settings."),
            }),
            AiStatus::Checking => json!({
                "text": "AI motion: setting up", "pct": -1, "kind": "busy", "title": "Looking at your graphics card.",
            }),
            AiStatus::Preparing(_) => json!({
                "text": "AI motion: setting up", "pct": -1, "kind": "busy",
                "title": format!("Preparing TensorRT for RTX on your {gpu}. The first time takes a little while."),
            }),
            AiStatus::Ready(engine, _, _) if live.is_some() => {
                let (run_ms, mapping) = live.unwrap_or((0.0, false));
                // What a map really costs (pairs overlap on the card), once the engine has measured it.
                let ms = ai.stats.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 5).map_or(run_ms, |(_, s)| s.per_map());
                if mapping {
                    json!({
                        "text": format!("AI motion \u{25CF} {ms:.0} ms"), "pct": -1, "kind": "live",
                        "title": format!("WideGlide is drawing this video's in-between frames with RIFE on {engine} on your {gpu} ({ms:.1} ms a frame). Click for details."),
                    })
                } else {
                    json!({
                        "text": "AI motion \u{25CF} catching up", "pct": -1, "kind": "live",
                        "title": format!("RIFE on {engine} isn't keeping up with this video right now (or is switching size); WideGlide's own smoothing fills in meanwhile. Click for details."),
                    })
                }
            }
            AiStatus::Ready(engine, _, ms) if recent => json!({
                "text": "AI motion ready", "pct": -1, "kind": "done",
                "title": format!("Running on {engine} ({ms:.1} ms a frame)."),
            }),
            AiStatus::Failed(e) if recent => json!({
                "text": "AI motion: using WebGPU", "pct": -1, "kind": "fail",
                "title": format!("TensorRT for RTX could not start: {e}"),
            }),
            _ => Value::Null,
        }
    }

    /// Auto: about every two seconds while frames flow, steps the size down if the engine falls behind the
    /// video, or up a level if the next one fits comfortably.
    fn ai_auto(&mut self, st: &ai_native::Stats) {
        if self.shared.store.lock().unwrap().settings.ai_res != "auto" {
            return;
        }
        let now = std::time::Instant::now();
        let next = {
            let mut ai = self.shared.ai.lock().unwrap();
            if !ai.resizable || ai.target.is_some() || ai.auto_changed.map_or(false, |t| now.duration_since(t).as_secs() < 6) {
                return;
            }
            let cur = ai.auto_level.unwrap_or(Level::High);
            let fps = if ai.src_fps > 1.0 { ai.src_fps } else { 30.0 };
            // What a map costs has to fit between video frames, with a little room to spare.
            let budget = 1000.0 / fps * 0.85;
            let skipped = st.skips as f32 / (st.frames + st.skips).max(1) as f32;
            let px = |l: Level| { let (w, h) = l.size(ai.video); (w * h) as f32 };
            // The ladder Auto climbs: smallest to largest, never larger than the video itself (Full), and no two
            // steps the same size (Full is High's size for a 720p video).
            let mut ladder: Vec<Level> = Level::ALL.iter().copied().filter(|l| px(*l) <= px(Level::Full)).collect();
            ladder.sort_by(|a, b| px(*a).total_cmp(&px(*b)));
            ladder.dedup_by(|a, b| px(*a) == px(*b));
            let blocked = |l: Level, ai: &AiState| ai.auto_no_up.map_or(false, |(b, t)| b == l && now.duration_since(t).as_secs() < 60);
            let mut next = None;
            match ladder.iter().position(|l| px(*l) == px(cur)) {
                // Larger than the video (High for a small video): down to the video's own size.
                None => next = ladder.last().copied(),
                Some(idx) => {
                    if (st.per_map() > budget || skipped > 0.15) && idx > 0 {
                        ai.auto_no_up = Some((cur, now));
                        next = Some(ladder[idx - 1]);
                    } else if idx + 1 < ladder.len() {
                        let up = ladder[idx + 1];
                        let cost = st.per_map() * px(up) / px(cur).max(1.0);
                        if cost < budget * 0.75 && !blocked(up, &ai) {
                            next = Some(up);
                        }
                    }
                }
            }
            if let Some(l) = next {
                ai.auto_level = Some(l);
                ai.auto_changed = Some(now);
            }
            next
        };
        if let Some(l) = next {
            builtin::log(&self.shared.data_dir, &format!("AI motion: Auto picks {} ({:.1} ms a map now)", l.name(), st.per_map()));
            self.ai_apply_level();
        }
    }

    /// Asks the engine for the size the setting (or Auto) wants now, if it isn't working at it already.
    pub(crate) fn ai_apply_level(&mut self) {
        let setting = self.shared.store.lock().unwrap().settings.ai_res.clone();
        let mut ai = self.shared.ai.lock().unwrap();
        let size = ai.level(&setting).size(ai.video);
        if !ai.resizable || ai.target == Some(size) || (size == ai.size && ai.target.is_none()) {
            return;
        }
        if let Some(jobs) = &ai.jobs {
            if jobs.send(Job::Resize { w: size.0, h: size.1 }).is_ok() {
                ai.target = (size != ai.size).then_some(size);
            }
        }
    }

    /// The resolution chosen in the details panel.
    pub(crate) fn ai_set_res(&mut self, res: &str) {
        if res != "auto" && Level::from_name(res).is_none() {
            return;
        }
        {
            let mut st = self.shared.store.lock().unwrap();
            st.settings.ai_res = res.to_string();
            st.save_settings();
        }
        if res == "auto" {
            let mut ai = self.shared.ai.lock().unwrap();
            ai.auto_changed = Some(std::time::Instant::now());
            ai.auto_no_up = None;
        }
        self.ai_apply_level();
        self.ai_push_details();
    }

    /// Everything the toolbar's AI motion details panel shows ("stats for nerds").
    pub(crate) fn ai_details(&self) -> Value {
        let ai = self.shared.ai.lock().unwrap();
        let (state, text) = ai.status.describe();
        let gpu = ai.gpu.as_ref();
        let fresh = ai.stats.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 5).map(|(_, s)| s.clone());
        let last = ai.stats.as_ref().map(|(_, s)| s.clone()).or_else(|| Some(ai_native::Stats { load: ai_native::gpu_load(), vram: ai_native::gpu_memory(), ..Default::default() }));
        // Page frames using the engine right now, across every window.
        #[cfg(windows)]
        let (frames, shared): (usize, usize) = self
            .tabs
            .iter()
            .chain(self.others.iter().flat_map(|w| w.tabs.iter()))
            .flat_map(|t| t.ai_bufs.values())
            .fold((0, 0), |(n, b), (_, size)| {
                (n + 1, b + layout(*size).total())
            });
        #[cfg(not(windows))]
        let (frames, shared) = (0usize, 0usize);
        let setting = self.shared.store.lock().unwrap().settings.ai_res.clone();
        let level = ai.level(&setting);
        let stats = |s: &ai_native::Stats| json!({
            "prep": s.prep, "inputs": s.inputs, "model": s.model, "out": s.out, "total": s.per_map(), "run": s.total(), "runners": s.runners,
            "fps": s.fps, "frames": s.frames, "skips": s.skips, "cuts": s.cuts,
            "load": s.load.map(|(g, _)| g), "memLoad": s.load.map(|(_, m)| m),
            "vramUsed": s.vram.map(|(u, _)| u), "vramTotal": s.vram.map(|(_, t)| t),
        });
        json!({
            "state": state,
            "status": text,
            "engine": match ai.status { AiStatus::Ready(..) | AiStatus::Preparing(_) => format!("NVIDIA TensorRT for RTX 1.8 (ONNX Runtime plug-in 0.5.1) on ONNX Runtime 1.32.0"), _ => "WebGPU in WideGlide (ONNX Runtime Web)".into() },
            "gpu": gpu.map(|g| g.name.clone()),
            "cc": gpu.map(|g| format!("{}.{}", g.cc.0, g.cc.1)),
            "cuda": gpu.map(|g| format!("{}.{}", g.cuda_driver / 1000, (g.cuda_driver % 1000) / 10)),
            "model": format!(
                "RIFE 4.25 lite, half precision, {}x{}{}, two TensorRT engines (two pairs at once)",
                ai.size.0, ai.size.1,
                if ai.size.0 * ai.size.1 > 1920 * 1152 { ", coarse grid (scale ½) as players use for 1440p and 4K, half-size motion map" } else if ai.size.0 * ai.size.1 > 1280 * 768 { ", half-size motion map" } else { "" }
            ),
            "placement": ai.placement.clone(),
            "warm": ai.warm_ms,
            "live": fresh.as_ref().map(stats),
            "last": last.as_ref().map(stats),
            "frames": frames,
            "sharedMb": shared as f64 / 1_048_576.0,
            "res": setting,
            "level": level.name(),
            "size": [ai.size.0, ai.size.1],
            "target": ai.target.map(|(w, h)| vec![w, h]),
            "resizable": ai.resizable,
            "srcFps": ai.src_fps,
            "handoff": ai.handoff.0, "pageCopy": ai.handoff.1, "copyPath": ai.copy_path,
            "video": ai.video.map(|(w, h)| vec![w, h]),
            "levels": Level::ALL.iter().map(|l| { let (w, h) = l.size(ai.video); json!({"name": l.name(), "w": w, "h": h}) }).collect::<Vec<_>>(),
            "pack": ai_native::pack_dir(&self.shared.root_dir).to_string_lossy(),
            "cache": self.shared.root_dir.join("ai").join("cache").to_string_lossy(),
        })
    }

    /// Updates the details panel wherever it's open.
    pub(crate) fn ai_push_details(&mut self) {
        let details = self.ai_details();
        let js = format!("window.rbPopupData && window.rbPopupData({details})");
        self.for_all_windows(|app| {
            if app.popup_shown && app.popup_kind == "ai" {
                if let Some(view) = &app.popup {
                    let _ = view.evaluate_script(&js);
                }
            }
        });
    }

    /// Shows the pill's "ready" or failure for a few seconds.
    fn ai_flash_pill(&self) {
        self.shared.ai.lock().unwrap().pill_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(6));
    }

    /// Sends the pill to every window's toolbar.
    pub(crate) fn ai_push_pill(&mut self) {
        let js = format!("window.rbAi && (window.__aiLast = JSON.stringify({0}), rbAi({0}))", self.ai_pill());
        self.for_all_windows(|app| {
            let _ = app.toolbar.evaluate_script(&js);
        });
    }

    /// Sends a message to a page frame's AI bridge.
    fn ai_tell(&self, index: usize, frame: u32, msg: Value) {
        let js = format!("window.__oxideAiHost&&window.__oxideAiHost({msg})");
        if frame == 0 {
            let _ = self.tabs[index].webview.evaluate_script(&js);
        } else {
            #[cfg(windows)]
            if let Some(frames) = self.tab_frames.get(&self.tabs[index].id) {
                frames.eval(frame, &js);
            }
        }
    }
}
