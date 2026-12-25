// Oxide's side of the experimental native AI motion, in every frame of a page (embedded players too: each
// frame talks to Oxide on its own, so a player's frames never pass through the page around it). WideGlide (in the frame's
// extension world) sends video frames here with window.postMessage; this copies them into memory shared with
// Oxide, where RIFE runs with TensorRT for RTX, and hands the motion map and blend mask back to WideGlide.
// Messages to WideGlide have type 'oxide-ai'; WideGlide's to here have type 'oxide-ai-page'.
(() => {
  const webview = window.chrome && window.chrome.webview;
  if (window.__oxideAiBridge || !webview) return;
  Object.defineProperty(window, '__oxideAiBridge', { value: true });
  // The top frame's messages reach Oxide like its other page messages; an iframe's reach it as that frame's.
  const send = msg => { try { webview.postMessage(JSON.stringify(msg)); } catch (e) { /* no Oxide */ } };
  const tell = (msg, transfer) => window.postMessage(Object.assign({ type: 'oxide-ai' }, msg), '*', transfer || []);
  // Two frame slots: the next frame goes in while Oxide still has the last one on its way.
  let buf = null, info = null, ctx = null;
  const sent = [0, 0];
  let rt = 0; // average time from sending a frame to Oxide having copied it (ms)
  const free = () => tell({ op: 'free' });

  // Oxide answers through here.
  Object.defineProperty(window, '__oxideAiHost', {
    value: m => {
      if (!m) return;
      if (m.op === 'state') { tell({ op: 'state', state: m.state, text: m.text }); return; }
      if (m.op === 'took') {
        const s = m.slot & 1;
        if (sent[s]) { const d = performance.now() - sent[s]; rt = rt ? rt * .9 + d * .1 : d; }
        sent[s] = 0; free(); return;
      }
      if (m.op === 'flow' && buf && info) {
        // The motion map can be smaller than the frame (half size at large sizes); answers alternate between two places.
        const s = m.slot & 1, fw = info.fw || info.w, fh = info.fh || info.h, n = fw * fh;
        const fo = info.flow[s], mo = info.mask[s];
        const flow = new Uint16Array(buf.slice(fo, fo + n * 8));
        const mask = new Uint16Array(buf.slice(mo, mo + n * 2));
        tell({ op: 'flow', id: m.id, w: fw, h: fh, flow, mask, ms: m.ms }, [flow.buffer, mask.buffer]);
        return;
      }
      if (m.op === 'skip' || m.op === 'cut') tell({ op: m.op, id: m.id });
    },
  });

  webview.addEventListener('sharedbufferreceived', e => {
    let data = e.additionalData;
    if (typeof data === 'string') { try { data = JSON.parse(data); } catch (err) { return; } }
    if (!data || data.oxideAi !== 2) return;
    buf = e.getBuffer(); info = data; ctx = null; sent[0] = sent[1] = 0;
    tell({ op: 'native', w: data.w, h: data.h, backend: data.backend, ms: data.ms });
  });

  window.addEventListener('message', e => {
    const m = e.data;
    if (e.source !== window || !m || m.type !== 'oxide-ai-page') return;
    if (m.op === 'hello') send({ t: 'ai', a: 'hello' });
    else if (m.op === 'bye') { buf = null; info = null; send({ t: 'ai', a: 'bye' }); }
    else if (m.op === 'frame') frame(m.id, m.bmp, m.vw, m.vh, m.fps);
  });

  // Copying a frame into the shared memory: the GPU reads it back on its own (VideoFrame.copyTo), so the page's
  // thread isn't held up the way getImageData holds it (10 ms a 1280x768 frame). Older engines: getImageData.
  let gpuCopy = typeof VideoFrame === 'function' && typeof VideoFrame.prototype.copyTo === 'function';
  let canvas = null, ctx2 = null;
  async function copyIn(bmp, dst) {
    if (gpuCopy && bmp.width === info.w && bmp.height === info.h) {
      // The picture is already the right size (WideGlide asks for it so): straight from it, no canvas in between
      // (a canvas has to finish drawing before it can be read, which holds this thread up).
      try {
        const vf = new VideoFrame(bmp, { timestamp: 0 });
        try { await vf.copyTo(dst, { format: 'RGBA' }); } finally { vf.close(); }
        return;
      } catch (err) { /* try through a canvas */ }
    }
    if (gpuCopy) {
      try {
        if (!canvas || canvas.width !== info.w || canvas.height !== info.h) { canvas = new OffscreenCanvas(info.w, info.h); ctx2 = canvas.getContext('2d', { alpha: false }); }
        ctx2.drawImage(bmp, 0, 0, info.w, info.h);
        const vf = new VideoFrame(canvas, { timestamp: 0 });
        try { await vf.copyTo(dst, { format: 'RGBA' }); } finally { vf.close(); }
        return;
      } catch (err) { gpuCopy = false; }
    }
    if (!ctx) ctx = new OffscreenCanvas(info.w, info.h).getContext('2d', { willReadFrequently: true });
    ctx.drawImage(bmp, 0, 0, info.w, info.h);
    dst.set(ctx.getImageData(0, 0, info.w, info.h).data);
  }

  async function frame(id, bmp, vw, vh, fps) {
    const now = performance.now();
    // A slot whose frame was never taken is given up after a second.
    for (const s of [0, 1]) if (sent[s] && now - sent[s] > 1000) sent[s] = 0;
    const s = !sent[id & 1] ? id & 1 : !sent[(id + 1) & 1] ? (id + 1) & 1 : -1;
    if (!buf || !info || s < 0) { if (bmp && bmp.close) bmp.close(); tell({ op: 'skip', id }); free(); return; }
    sent[s] = now; // the slot is in use from here on
    const b = buf, i = info;
    let cp = 0;
    try {
      const t = performance.now();
      const p = copyIn(bmp, new Uint8Array(b, i.input[s], i.w * i.h * 4));
      cp = performance.now() - t; // time this thread was held
      await p;
    } catch (err) { sent[s] = 0; tell({ op: 'skip', id }); free(); return; }
    finally { if (bmp.close) bmp.close(); }
    if (b !== buf) { sent[s] = 0; free(); return; } // new memory came meanwhile
    sent[s] = performance.now();
    send({ t: 'ai', a: 'frame', id, slot: s, vw: vw | 0, vh: vh | 0, fps: +fps || 0, rt: Math.round(rt * 10) / 10, cp: Math.round(cp * 10) / 10 });
  }
})();
