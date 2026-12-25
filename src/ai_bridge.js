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
  let buf = null, info = null, busy = 0, ctx = null;

  // Oxide answers through here.
  Object.defineProperty(window, '__oxideAiHost', {
    value: m => {
      if (!m) return;
      if (m.op === 'state') { tell({ op: 'state', state: m.state, text: m.text }); return; }
      if (m.op === 'flow' && buf && info) {
        // The motion map can be smaller than the frame (half size at large sizes).
        const fw = info.fw || info.w, fh = info.fh || info.h, n = fw * fh;
        const flow = new Uint16Array(buf.slice(info.flow, info.flow + n * 8));
        const mask = new Uint16Array(buf.slice(info.mask, info.mask + n * 2));
        busy = 0;
        tell({ op: 'flow', id: m.id, w: fw, h: fh, flow, mask, ms: m.ms }, [flow.buffer, mask.buffer]);
        return;
      }
      if (m.op === 'took') { busy = 0; tell({ op: 'took', id: m.id }); return; }
      if (m.op === 'skip' || m.op === 'cut') { busy = 0; tell({ op: m.op, id: m.id }); }
    },
  });

  {
    webview.addEventListener('sharedbufferreceived', e => {
      let data = e.additionalData;
      if (typeof data === 'string') { try { data = JSON.parse(data); } catch (err) { return; } }
      if (!data || data.oxideAi !== 1) return;
      buf = e.getBuffer(); info = data; busy = 0; ctx = null;
      tell({ op: 'native', w: data.w, h: data.h, backend: data.backend, ms: data.ms });
    });
  }

  window.addEventListener('message', e => {
    const m = e.data;
    if (e.source !== window || !m || m.type !== 'oxide-ai-page') return;
    if (m.op === 'hello') send({ t: 'ai', a: 'hello' });
    else if (m.op === 'bye') { buf = null; info = null; send({ t: 'ai', a: 'bye' }); }
    else if (m.op === 'frame') frame(m.id, m.bmp, m.vw, m.vh, m.fps);
  });

  function frame(id, bmp, vw, vh, fps) {
    // One frame at a time; a stuck one is given up after a second.
    if (!buf || !info || (busy && performance.now() - busy < 1000)) { if (bmp && bmp.close) bmp.close(); tell({ op: 'skip', id }); return; }
    try {
      if (!ctx) ctx = new OffscreenCanvas(info.w, info.h).getContext('2d', { willReadFrequently: true });
      ctx.drawImage(bmp, 0, 0, info.w, info.h);
      bmp.close();
      const px = ctx.getImageData(0, 0, info.w, info.h).data;
      new Uint8Array(buf, info.input, px.length).set(px);
    } catch (err) { tell({ op: 'skip', id }); return; }
    busy = performance.now();
    send({ t: 'ai', a: 'frame', id, vw: vw | 0, vh: vh | 0, fps: +fps || 0 });
  }
})();
