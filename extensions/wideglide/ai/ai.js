// WideGlide AI motion (experimental): runs RIFE on the GPU (ONNX Runtime Web, WebGPU) in this hidden extension
// page. The video page sends every new source frame, shrunk to W x H, over a private MessagePort; for each pair
// of frames this sends back RIFE's motion map at the halfway point (4 channels: motion to the earlier and to the
// later frame, in pixels) and its blend mask. WideGlide's engine draws every in-between moment from those.
'use strict';
const W = 640, H = 384;               // RIFE 4.25 lite needs sizes that are multiples of 128
const N = W * H;
let port = null, session = null, busy = false, prev = null, prevId = -1;
const say = (m, transfer) => { try { port && port.postMessage(m, transfer || []); } catch (e) { /* page went away */ } };

// The model's fixed inputs: the halfway moment and RIFE's coordinate grid.
const fixed = new Float32Array(5 * N);
for (let y = 0; y < H; y++) for (let x = 0; x < W; x++) {
  const i = y * W + x;
  fixed[i] = 0.5;
  fixed[N + i] = 2 * x / (W - 1) - 1;
  fixed[2 * N + i] = 2 * y / (H - 1) - 1;
  fixed[3 * N + i] = 2 / (W - 1);
  fixed[4 * N + i] = 2 / (H - 1);
}
const input = new Float32Array(11 * N);
input.set(fixed, 6 * N);

const canvas = new OffscreenCanvas(W, H);
const ctx = canvas.getContext('2d', { willReadFrequently: true });
function pixels(bmp) {
  ctx.drawImage(bmp, 0, 0, W, H); bmp.close();
  const d = ctx.getImageData(0, 0, W, H).data, p = new Float32Array(3 * N);
  for (let i = 0, j = 0; i < N; i++, j += 4) { p[i] = d[j] / 255; p[N + i] = d[j + 1] / 255; p[2 * N + i] = d[j + 2] / 255; }
  return p;
}

async function start() {
  try {
    if (!navigator.gpu) throw new Error('WebGPU is not available');
    ort.env.wasm.numThreads = 1; ort.env.wasm.proxy = false;
    ort.env.wasm.wasmPaths = chrome.runtime.getURL('ai/');
    const t0 = performance.now();
    session = await ort.InferenceSession.create(chrome.runtime.getURL('ai/rife_flow.onnx'),
      { executionProviders: ['webgpu'], graphOptimizationLevel: 'all' });
    // One warm-up run compiles the GPU programs, so the first real frame isn't slow.
    input.fill(0, 0, 6 * N); await session.run({ input: new ort.Tensor('float32', input, [1, 11, H, W]) });
    say({ type: 'ready', ms: Math.round(performance.now() - t0) });
  } catch (e) { session = null; say({ type: 'error', message: String(e && e.message || e) }); }
}

async function frame(id, bmp) {
  const cur = pixels(bmp);
  const a = prev, aId = prevId;
  prev = cur; prevId = id;
  if (!session || !a || aId !== id - 1) return;
  if (busy) return say({ type: 'skip', id });          // still on the last pair: this one plays without AI
  // A big change between the frames is a cut: nothing to interpolate.
  let diff = 0; for (let i = 0; i < N; i += 7) diff += Math.abs(a[i] - cur[i]);
  if (diff / (N / 7) > 0.22) return say({ type: 'cut', id });
  busy = true;
  try {
    input.set(a, 0); input.set(cur, 3 * N);
    const t0 = performance.now();
    const r = await session.run({ input: new ort.Tensor('float32', input, [1, 11, H, W]) });
    const ms = performance.now() - t0;
    // Interleave for the engine: flow as RGBA, mask on its own.
    const f = r.flow.data, m = r.mask.data, flow = new Float32Array(4 * N), mask = new Float32Array(N);
    for (let i = 0, j = 0; i < N; i++, j += 4) { flow[j] = f[i]; flow[j + 1] = f[N + i]; flow[j + 2] = f[2 * N + i]; flow[j + 3] = f[3 * N + i]; mask[i] = m[i]; }
    say({ type: 'flow', id, w: W, h: H, flow, mask, ms: Math.round(ms) }, [flow.buffer, mask.buffer]);
  } catch (e) { say({ type: 'error', message: String(e && e.message || e) }); }
  finally { busy = false; }
}

addEventListener('message', e => {
  if (!e.data || e.data.type !== 'wideglide-ai' || !e.ports[0] || port) return;
  port = e.ports[0];
  port.onmessage = ev => { const m = ev.data; if (m && m.type === 'frame') frame(m.id, m.bmp); };
  start();
});
