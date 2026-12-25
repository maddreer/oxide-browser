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

  // Copying a frame into the shared memory without holding up the page's thread (it also plays the video).
  // First choice: WebGL reads the picture back into a GPU-side buffer on its own (readPixels into a pixel buffer,
  // then a fence), and only the final copy out of it runs here (a few ms for a 1440p frame). Then VideoFrame.copyTo,
  // then getImageData (which waits for the GPU right here: 10 ms and more a frame).
  let glc = null, glFails = 0;
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  function glSetup() {
    const c = new OffscreenCanvas(1, 1);
    const gl = c.getContext('webgl2', { antialias: false, depth: false, stencil: false, alpha: true, preserveDrawingBuffer: false, powerPreference: 'high-performance' });
    if (!gl) return null;
    const fbo = gl.createFramebuffer(), pbos = [gl.createBuffer(), gl.createBuffer()], texs = [gl.createTexture(), gl.createTexture()];
    for (const t of texs) {
      gl.bindTexture(gl.TEXTURE_2D, t);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    }
    return { gl, fbo, pbos, texs, w: 0, h: 0 };
  }
  // Returns the ms this thread was held.
  async function copyGL(bmp, dst, slot) {
    if (!glc) glc = glSetup();
    if (!glc) throw new Error('no webgl2');
    const { gl, fbo, pbos, texs } = glc, w = info.w, h = info.h, n = w * h * 4;
    let t = performance.now();
    if (glc.w !== w || glc.h !== h) {
      for (const b of pbos) { gl.bindBuffer(gl.PIXEL_PACK_BUFFER, b); gl.bufferData(gl.PIXEL_PACK_BUFFER, n, gl.STREAM_READ); }
      glc.w = w; glc.h = h; glc.alloc = [false, false];
    }
    gl.bindTexture(gl.TEXTURE_2D, texs[slot]);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, bmp);
    gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texs[slot], 0);
    gl.bindBuffer(gl.PIXEL_PACK_BUFFER, pbos[slot]);
    gl.readPixels(0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, 0);
    gl.bindBuffer(gl.PIXEL_PACK_BUFFER, null);
    const fence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
    gl.flush();
    let held = performance.now() - t;
    // Wait for the GPU without blocking.
    const start = performance.now();
    for (;;) {
      const r = gl.clientWaitSync(fence, 0, 0);
      if (r === gl.ALREADY_SIGNALED || r === gl.CONDITION_SATISFIED) break;
      if (r === gl.WAIT_FAILED || performance.now() - start > 2000) { gl.deleteSync(fence); throw new Error('readback failed'); }
      await sleep(1);
    }
    gl.deleteSync(fence);
    t = performance.now();
    gl.bindBuffer(gl.PIXEL_PACK_BUFFER, pbos[slot]);
    gl.getBufferSubData(gl.PIXEL_PACK_BUFFER, 0, dst, 0, n);
    gl.bindBuffer(gl.PIXEL_PACK_BUFFER, null);
    held += performance.now() - t;
    return held;
  }
  let vfOk = typeof VideoFrame === 'function' && typeof VideoFrame.prototype.copyTo === 'function';
  async function copyIn(bmp, dst, slot) {
    // Returns [ms this thread was held, how it was copied].
    if (glFails < 3 && bmp.width === info.w && bmp.height === info.h) {
      try { const held = await copyGL(bmp, dst, slot); glFails = 0; return [held, 'webgl']; } catch (err) { glFails++; if (glc && glc.gl.isContextLost()) glc = null; }
    }
    let t = performance.now();
    if (vfOk && bmp.width === info.w && bmp.height === info.h) {
      try {
        const vf = new VideoFrame(bmp, { timestamp: 0 });
        const p = vf.copyTo(dst, { format: 'RGBA' });
        const held = performance.now() - t;
        try { await p; } finally { vf.close(); }
        return [held, 'videoframe'];
      } catch (err) { vfOk = false; t = performance.now(); }
    }
    if (!ctx) ctx = new OffscreenCanvas(info.w, info.h).getContext('2d', { willReadFrequently: true });
    ctx.drawImage(bmp, 0, 0, info.w, info.h);
    dst.set(ctx.getImageData(0, 0, info.w, info.h).data);
    return [performance.now() - t, 'canvas'];
  }

  async function frame(id, bmp, vw, vh, fps) {
    const now = performance.now();
    // A slot whose frame was never taken is given up after a second.
    for (const s of [0, 1]) if (sent[s] && now - sent[s] > 1000) sent[s] = 0;
    const s = !sent[id & 1] ? id & 1 : !sent[(id + 1) & 1] ? (id + 1) & 1 : -1;
    if (!buf || !info || s < 0) { if (bmp && bmp.close) bmp.close(); tell({ op: 'skip', id }); free(); return; }
    sent[s] = now; // the slot is in use from here on
    const b = buf, i = info;
    let cp = 0, path = '';
    try {
      [cp, path] = await copyIn(bmp, new Uint8Array(b, i.input[s], i.w * i.h * 4), s);
    } catch (err) { sent[s] = 0; tell({ op: 'skip', id }); free(); return; }
    finally { if (bmp.close) bmp.close(); }
    if (b !== buf) { sent[s] = 0; free(); return; } // new memory came meanwhile
    sent[s] = performance.now();
    send({ t: 'ai', a: 'frame', id, slot: s, vw: vw | 0, vh: vh | 0, fps: +fps || 0, rt: Math.round(rt * 10) / 10, cp: Math.round(cp * 10) / 10, path });
  }
})();
