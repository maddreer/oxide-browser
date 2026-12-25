//! Oxide's side of the experimental native AI motion: picks the engine for this PC's graphics card, downloads
//! TensorRT for RTX when the card supports it, runs RIFE on a worker thread, and passes frames and motion maps
//! to pages through shared memory (see `ai_native.rs` and `ai_bridge.js`).

#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::mpsc;

use serde_json::{json, Value};

use crate::ai_native::{self, Job, Reply};
use crate::{builtin, App, UserEvent};

/// Where the native engine stands. Shown in Settings and sent to pages.
#[derive(Clone, Default)]
pub enum AiStatus {
    /// Not looked at yet (AI motion hasn't been used since Oxide started).
    #[default]
    Idle,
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
}

impl AiStatus {
    /// (state for WideGlide, sentence for Settings)
    pub fn describe(&self) -> (&'static str, String) {
        match self {
            AiStatus::Idle => ("idle", "Looks at your graphics card when AI motion is first used.".into()),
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

impl Reply {
    pub fn tab(&self) -> Option<u32> {
        match self {
            Reply::Flow { tab, .. } | Reply::Skip { tab, .. } | Reply::Cut { tab, .. } => Some(*tab),
            Reply::Ready { .. } | Reply::Failed(_) => None,
        }
    }
}

/// Bytes the shared buffer holds: the frame (RGBA), then the motion map (RGBA half floats), then the mask.
const FRAME_BYTES: usize = ai_native::W * ai_native::H * 4;
const FLOW_BYTES: usize = ai_native::W * ai_native::H * 8;
const MASK_BYTES: usize = ai_native::W * ai_native::H * 2;

impl App {
    /// A message from a page's AI bridge.
    pub(crate) fn ai_page(&mut self, tab: u32, msg: &Value) {
        let Some(index) = self.tab_index(tab) else { return };
        match msg.get("a").and_then(Value::as_str).unwrap_or("") {
            "hello" => {
                if !self.shared.store.lock().unwrap().settings.ai_motion {
                    self.ai_tell(index, json!({"op": "state", "state": "webgpu", "text": ""}));
                    return;
                }
                self.tabs[index].ai_waiting = true;
                self.ai_start();
                self.ai_answer(index);
            }
            "bye" => {
                self.tabs[index].ai_waiting = false;
                self.ai_drop_tab(index);
            }
            "frame" => {
                let id = msg.get("id").and_then(Value::as_u64).unwrap_or(0) as u32;
                let jobs = self.shared.ai.lock().unwrap().jobs.clone();
                #[cfg(windows)]
                if let (Some(buf), Some(jobs)) = (self.tabs[index].ai_buf.as_ref(), jobs.as_ref()) {
                    let rgba = buf.bytes()[..FRAME_BYTES].to_vec();
                    if jobs.send(Job::Frame { tab, id, rgba }).is_ok() {
                        return;
                    }
                }
                let _ = jobs;
                self.ai_tell(index, json!({"op": "skip", "id": id}));
            }
            _ => {}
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
        let gpu = ai_native::detect_gpu();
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
        let model = builtin::wideglide_folder(&self.shared.data_dir).join("ai").join("rife_flow_fp16.onnx");
        if !model.is_file() {
            self.shared.ai.lock().unwrap().status = AiStatus::Failed("WideGlide's model file is missing".into());
            self.ai_answer_all();
            return;
        }
        let proxy = self.proxy.clone();
        let jobs = ai_native::spawn(pack, model, cache, move |reply| {
            let _ = proxy.send_event(UserEvent::Ai(reply));
        });
        self.shared.ai.lock().unwrap().jobs = Some(jobs);
    }

    /// Something from the engine. Replies about a tab arrive with that tab's window current.
    pub(crate) fn ai_reply(&mut self, reply: Reply) {
        match reply {
            Reply::Ready { backend, ms } => {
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
            Reply::Flow { tab, id, flow, mask, ms } => {
                let Some(index) = self.tab_index(tab) else { return };
                #[cfg(windows)]
                if let Some(buf) = self.tabs[index].ai_buf.as_mut() {
                    let bytes = buf.bytes_mut();
                    let as_bytes = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
                    if flow.len() * 2 == FLOW_BYTES && mask.len() * 2 == MASK_BYTES {
                        bytes[FRAME_BYTES..FRAME_BYTES + FLOW_BYTES].copy_from_slice(&as_bytes(&flow));
                        bytes[FRAME_BYTES + FLOW_BYTES..FRAME_BYTES + FLOW_BYTES + MASK_BYTES].copy_from_slice(&as_bytes(&mask));
                        self.ai_tell(index, json!({"op": "flow", "id": id, "ms": (ms * 10.0).round() / 10.0}));
                        return;
                    }
                }
                let _ = (flow, mask, ms);
                self.ai_tell(index, json!({"op": "skip", "id": id}));
            }
            Reply::Skip { tab, id } | Reply::Cut { tab, id } => {
                if let Some(index) = self.tab_index(tab) {
                    self.ai_tell(index, json!({"op": "skip", "id": id}));
                }
            }
        }
    }

    /// Tells every waiting page, in every window, where the engine stands.
    fn ai_answer_all(&mut self) {
        self.for_all_windows(|app| {
            for index in 0..app.tabs.len() {
                if app.tabs[index].ai_waiting {
                    app.ai_answer(index);
                }
            }
        });
    }

    /// Gives a waiting page the shared memory once the engine is ready, or tells it where things stand.
    fn ai_answer(&mut self, index: usize) {
        let status = self.shared.ai.lock().unwrap().status.clone();
        if let AiStatus::Ready(engine, _, ms) = status {
            #[cfg(windows)]
            {
                let info = json!({
                    "oxideAi": 1, "w": ai_native::W, "h": ai_native::H,
                    "input": 0, "flow": FRAME_BYTES, "mask": FRAME_BYTES + FLOW_BYTES,
                    "backend": engine, "ms": ms,
                });
                let tab = self.tabs[index].id;
                let _ = self.shared.ai.lock().unwrap().jobs.as_ref().map(|j| j.send(Job::Forget { tab }));
                self.tabs[index].ai_buf = None;
                match crate::win::post_shared_buffer(&self.tabs[index].webview, FRAME_BYTES + FLOW_BYTES + MASK_BYTES, &info.to_string()) {
                    Ok(buf) => {
                        self.tabs[index].ai_buf = Some(buf);
                        self.tabs[index].ai_waiting = false;
                        return;
                    }
                    Err(e) => {
                        builtin::log(&self.shared.data_dir, &format!("AI motion: no shared memory for a page: {e}"));
                        self.ai_tell(index, json!({"op": "state", "state": "webgpu", "text": format!("Shared memory failed: {e}")}));
                        return;
                    }
                }
            }
            #[cfg(not(windows))]
            let _ = (engine, ms);
        }
        let (state, text) = status.describe();
        self.ai_tell(index, json!({"op": "state", "state": state, "text": text}));
    }

    /// Lets a page go: its shared memory is closed and the engine forgets its last frame.
    pub(crate) fn ai_drop_tab(&mut self, index: usize) {
        #[cfg(windows)]
        if self.tabs[index].ai_buf.take().is_some() {
            let tab = self.tabs[index].id;
            let _ = self.shared.ai.lock().unwrap().jobs.as_ref().map(|j| j.send(Job::Forget { tab }));
        }
        let _ = index;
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
                    app.tabs[index].ai_waiting = false;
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

    /// What the toolbar pill shows (null: hidden).
    pub(crate) fn ai_pill(&self) -> Value {
        let ai = self.shared.ai.lock().unwrap();
        let recent = ai.pill_until.map_or(false, |t| std::time::Instant::now() < t);
        let gpu = ai.gpu.as_ref().map(|g| g.name.clone()).unwrap_or_default();
        match &ai.status {
            AiStatus::Downloading(p, _) => json!({
                "text": format!("AI motion {p}%"), "pct": p, "kind": "busy",
                "title": format!("Downloading NVIDIA TensorRT for RTX for your {gpu} (about 120 MB, once only). AI motion runs on WebGPU until it's ready. Click for Settings."),
            }),
            AiStatus::Preparing(_) => json!({
                "text": "AI motion: setting up", "pct": -1, "kind": "busy",
                "title": format!("Preparing TensorRT for RTX on your {gpu}. The first time takes a little while."),
            }),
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

    fn ai_tell(&self, index: usize, msg: Value) {
        let _ = self.tabs[index].webview.evaluate_script(&format!("window.__oxideAiHost&&window.__oxideAiHost({msg})"));
    }
}
