// WideGlide content script: finds the video, places it, runs the effects and draws the panel.
'use strict';
(() => {
  if (window.__wideglide) return; window.__wideglide = true;
  const DEF = { mode: 'off', shape: 'auto', autoBars: true, windowed: false, zoom: 100, panX: 0, panY: 0,
    fluid: false, fluidAmt: 100, glow: false, glowAmt: 60, pulse: false,
    light: 0, shadows: 0, contrast: 0, vib: 0, sharp: 0, pop: 0 };
  const PIC = { light: 0, shadows: 0, contrast: 0, vib: 0, sharp: 0, pop: 0 };
  const PRESETS = {
    Neutral: { ...PIC, fluid: false, glow: false, pulse: false },
    Movie: { ...PIC, shadows: 10, contrast: 5, vib: 8, sharp: 15, pop: 20, fluid: true, fluidAmt: 60, glow: true, glowAmt: 50, pulse: false },
    Sport: { ...PIC, light: 5, vib: 20, sharp: 35, fluid: true, fluidAmt: 100, glow: false, pulse: false },
    Game: { ...PIC, shadows: 35, vib: 15, sharp: 30, fluid: false, glow: false, pulse: false },
    Music: { ...PIC, vib: 25, pop: 30, fluid: false, glow: true, glowAmt: 90, pulse: true } };
  const PLAYERS = '.html5-video-player,[data-uia="player"],.webPlayerSDKContainer,.btm-media-client-element,.video-js,.jwplayer,.plyr,.shaka-video-container';
  const KEY = 'site:' + location.hostname;
  let S = { ...DEF }, video = null, geo = null, engine = null, glWhy = '', bars = null, raf = 0, hz = 60;
  const clamp = (x, a, b) => Math.min(b, Math.max(a, x));

  // ---------- settings ----------
  let saveT = 0;
  // The saved settings can arrive late (right after WideGlide is installed or updated). Changes made before
  // they arrive are kept on top of them, and nothing is saved until they have arrived, so neither undoes the other.
  let loaded = false; const early = {};
  const save = () => { if (!loaded) return; clearTimeout(saveT); saveT = setTimeout(() => { try { chrome.storage.local.set({ [KEY]: S }); } catch (e) { /* extension was reloaded */ } }, 250); };
  chrome.storage.local.get(['default', KEY]).then(r => {
    S = { ...DEF, ...r.default, ...r[KEY], ...early }; loaded = true;
    if (Object.keys(early).length) save();
    refresh(); tick();
  }).catch(() => {});
  function set(patch) { Object.assign(S, patch); if (!loaded) Object.assign(early, patch); save(); refresh(); tick(); }
  // When WideGlide is updated or removed, this copy of its script is cut off from it (and a new copy may be
  // running): it puts the page back and stops, so there are never two panels on top of each other.
  let dead = false;
  const alive = () => { try { return !!chrome.runtime.id; } catch (e) { return false; } };
  function retire() {
    dead = true; clearInterval(ticker);
    try { detach(); } catch (e) { /* already gone */ }
    if (host) host.remove();
  }

  // ---------- choosing the video ----------
  const area = v => { const r = v.getBoundingClientRect(); return Math.max(0, Math.min(r.right, innerWidth) - Math.max(r.left, 0)) * Math.max(0, Math.min(r.bottom, innerHeight) - Math.max(r.top, 0)); };
  function pick() {
    let best = null, score = 0;
    for (const v of document.querySelectorAll('video')) {
      if (!v.videoWidth || v.offsetWidth < 320 || v.offsetHeight < 160) continue;
      const s = area(v) * (v.paused ? 1 : 4) * (v === video ? 1.5 : 1); if (s > score) { score = s; best = v; }
    }
    return best;
  }
  function attach(v) {
    if (v === video) return; detach(); video = v; if (!v) return;
    bars = null; glWhy = ''; frameLoop(v); v.addEventListener('emptied', onSource); v.addEventListener('loadedmetadata', onSource); v.addEventListener('seeked', onSeek);
  }
  function detach() {
    if (!video) return; const v = video; video = null; clearStyles(v); killGL(); killGlow(); killAudio();
    v.removeEventListener('emptied', onSource); v.removeEventListener('loadedmetadata', onSource); v.removeEventListener('seeked', onSeek);
  }
  function onSource() { glWhy = ''; bars = null; barVote = 0; killAudio(); if (engine) engine.count = 0; tick(); }
  function onSeek() { clockOff = null; if (engine) engine.count = Math.min(engine.count, 1); }

  // ---------- geometry ----------
  const PROPS = ['scale', 'translate', 'clip-path', 'transition', 'filter'];
  function clearStyles(v) { if (v._wg) { for (const p of PROPS) v._wg[p] ? v.style.setProperty(p, v._wg[p][0], v._wg[p][1]) : v.style.removeProperty(p); delete v._wg; } }
  function style(v, p, val) {
    if (!v._wg) { v._wg = {}; for (const q of PROPS) { const o = v.style.getPropertyValue(q); if (o) v._wg[q] = [o, v.style.getPropertyPriority(q)]; } }
    v.style.setProperty(p, val, 'important');
  }
  // Real full screen, or a video that already takes up most of an F11 / full-window page.
  const isFS = () => { const f = document.fullscreenElement; if (f) return f.contains(video); if (!video) return false;
    return Math.abs(innerWidth - screen.width) < 4 && Math.abs(innerHeight - screen.height) < 4 && video.offsetWidth * video.offsetHeight > .6 * innerWidth * innerHeight; };
  const needsGL = () => (S.fluid && S.fluidAmt > 0) || S.shadows || S.vib || S.sharp || S.pop || zoomMode() === 'elastic';
  const zoomMode = () => (S.windowed || isFS()) ? S.mode : 'off';
  const glBlocked = () => { if (video.mediaKeys) return 'This stream is copy-protected, so GPU effects are off. Zoom, stretch, light and contrast still work.';
    if (document.fullscreenElement === video) return 'This player goes full screen in a way that hides GPU effects and glow.'; return glWhy; };

  function layout() {
    const v = video; if (!v) return;
    clearStyles(v); style(v, 'transition', 'none');
    const b = v.getBoundingClientRect(); if (b.width < 2 || b.height < 2) return;
    const cs = getComputedStyle(v), vr = v.videoWidth / v.videoHeight, br = b.width / b.height;
    let cw = b.width, ch = b.height;                                    // the frame inside the element
    const contain = cs.objectFit === 'contain' || cs.objectFit === 'scale-down';
    if (contain ? br > vr : cs.objectFit === 'cover' && br < vr) cw = ch * vr; else if (contain || cs.objectFit === 'cover') ch = cw / vr;
    const cx = b.left + b.width / 2, cy = b.top + b.height / 2;
    let T = { x: b.left, y: b.top, w: b.width, h: b.height };           // the space we may fill
    if (isFS()) T = { x: 0, y: 0, w: innerWidth, h: innerHeight };
    else { const p = v.closest(PLAYERS); if (p) { const r = p.getBoundingClientRect(); if (r.width >= b.width - 2 && r.height >= b.height - 2 && r.height > 50) T = { x: r.left, y: r.top, w: r.width, h: r.height }; } }
    let act = [0, 0, 1, 1];                                            // the real picture inside the frame
    if (S.shape !== 'auto') { const R = +S.shape; if (R > vr) { const h = vr / R; act = [0, (1 - h) / 2, 1, h]; } else { const w = R / vr; act = [(1 - w) / 2, 0, w, 1]; } }
    else if (S.autoBars && bars) act = bars;
    const aw = cw * act[2], ah = ch * act[3], mode = zoomMode();
    let sx = 1, sy = 1, bend = [1, 1], elastic = 0, offx = 0, offy = 0;
    const gl = needsGL() && !glBlocked();
    if (mode !== 'off') {
      const kx = T.w / aw, ky = T.h / ah, z = S.zoom / 100;
      if (mode === 'fit') sx = sy = Math.min(kx, ky) * z;
      else if (mode === 'stretch') { sx = kx * z; sy = ky * z; }
      else if (mode === 'elastic' && gl) { const s = Math.min(kx, ky); sx = kx; sy = ky; elastic = 1; const f = k => Math.min(1.4, 1 + (k - 1) * .75); bend = [f(kx / s), f(ky / s)]; }
      else sx = sy = Math.max(kx, ky) * z;
      offx = S.panX / 100 * Math.max(0, (aw * sx - T.w) / 2); offy = S.panY / 100 * Math.max(0, (ah * sy - T.h) / 2);
    }
    let nx = cx, ny = cy;
    if (mode !== 'off') { nx = T.x + T.w / 2 + offx - (act[0] + act[2] / 2 - .5) * cw * sx; ny = T.y + T.h / 2 + offy - (act[1] + act[3] / 2 - .5) * ch * sy; }
    const m = cs.transform && cs.transform !== 'none' ? new DOMMatrixReadOnly(cs.transform) : { e: 0, f: 0 };
    if (mode !== 'off') { style(v, 'scale', `${sx} ${sy}`); style(v, 'translate', `${nx - cx + m.e * (1 - sx)}px ${ny - cy + m.f * (1 - sy)}px`); }
    // Keep the enlarged picture inside the player, and cut baked-in bars away so the glow shows there.
    const L = nx - b.width * sx / 2, U = ny - b.height * sy / 2, trim = S.glow || elastic;
    const vis = { l: T.x, t: T.y, r: T.x + T.w, b: T.y + T.h };
    if (trim && !elastic) { const X = nx - cw * sx / 2, Y = ny - ch * sy / 2; vis.l = Math.max(vis.l, X + act[0] * cw * sx); vis.t = Math.max(vis.t, Y + act[1] * ch * sy); vis.r = Math.min(vis.r, X + (act[0] + act[2]) * cw * sx); vis.b = Math.min(vis.b, Y + (act[1] + act[3]) * ch * sy); }
    const ins = [(vis.t - U) / sy, (L + b.width * sx - vis.r) / sx, (U + b.height * sy - vis.b) / sy, (vis.l - L) / sx].map(x => Math.max(0, x));
    if (ins.some(x => x > .5)) style(v, 'clip-path', `inset(${ins.map(x => x.toFixed(2) + 'px').join(' ')})`);
    if (!gl && (S.light || S.contrast)) style(v, 'filter', `brightness(${1 + S.light / 200}) contrast(${1 + S.contrast / 200})`);
    if (v._wg && mode === 'off' && !['clip-path', 'filter'].some(q => v.style.getPropertyPriority(q))) clearStyles(v);
    const dpr = devicePixelRatio || 1;
    geo = { T, gl, dpr, bend, elastic, act: trim || S.shape !== 'auto' || mode !== 'off' ? act : [0, 0, 1, 1],
      rect: [(nx - cw * sx / 2 - T.x) * dpr, (ny - ch * sy / 2 - T.y) * dpr, cw * sx * dpr, ch * sy * dpr], z: cs.zIndex };
  }
  function place(el, T) { // absolute inside the video's parent, corrected by measuring
    for (const [k, x] of [['width', T.w], ['height', T.h]]) { const q = x + 'px'; if (el.style[k] !== q) el.style[k] = q; }
    const r = el.getBoundingClientRect(), dx = T.x - r.left, dy = T.y - r.top;
    if (Math.abs(dx) > .3) el.style.left = (parseFloat(el.style.left) || 0) + dx + 'px';
    if (Math.abs(dy) > .3) el.style.top = (parseFloat(el.style.top) || 0) + dy + 'px';
  }
  const layerCSS = 'position:absolute;left:0;top:0;margin:0;padding:0;border:0;max-width:none;max-height:none;min-width:0;min-height:0;pointer-events:none;transform:none;';

  // ---------- GPU picture ----------
  function killGL() { if (engine) { engine.destroy(); engine = null; } killAI(); }

  // ---------- AI motion (experimental; switched on in Oxide's Settings > Experimental) ----------
  // RIFE runs on the GPU in a hidden WideGlide page (ai/ai.html); it gets each new frame and sends back the
  // motion map that the engine draws the in-between frames from. Oxide marks pages with data-oxide-ai-motion.
  let ai = null, aiFailed = '';
  // Oxide can run RIFE natively (TensorRT for RTX on NVIDIA RTX cards) through a bridge Oxide puts in every frame.
  // native.state: 'unknown' (not asked), 'asking', 'ready', 'preparing' (setting up: use WebGPU meanwhile),
  // 'none' (no native engine here: use WebGPU).
  const native = { state: 'unknown', text: '', w: 0, h: 0, backend: '', ms: 0 };
  addEventListener('message', e => {
    const m = e.data;
    if (e.source !== window || !m || m.type !== 'oxide-ai') return;
    if (m.op === 'state') { native.state = m.state === 'preparing' || m.state === 'idle' ? 'preparing' : 'none'; native.text = m.text || ''; }
    else if (m.op === 'native') Object.assign(native, { state: 'ready', w: m.w, h: m.h, backend: m.backend, ms: m.ms, text: '' });
    else if (ai && ai.native) {
      if (m.op === 'free') ai.inflight = Math.max(0, ai.inflight - 1);
      if (m.op === 'flow') { ai.ms = ai.ms ? ai.ms * .9 + m.ms * .1 : m.ms; if (engine && engine.ai === ai) engine.aiResult(m.id, m.w, m.h, m.flow, m.mask); }
    }
  });
  function askNative() {
    // Oxide's bridge is in every frame, so embedded players use the native engine too.
    native.state = 'asking';
    window.postMessage({ type: 'oxide-ai-page', op: 'hello' }, '*');
    setTimeout(() => { if (native.state === 'asking') native.state = 'none'; }, 1500);
  }
  function makeNativeAI() {
    const h = { native: true, ready: true, ms: 0, inflight: 0, lastSend: 0, frame: { isConnected: true },
      get state() { return `AI motion on (${native.backend}`; },
      send(src, id) {
        // One frame on its way at a time (a big frame takes a while to copy): a page that falls behind skips
        // frames instead of piling up 4K pictures until it locks up. A lost answer is given up after a second.
        // Two on their way at most (Oxide keeps two slots), so a page that falls behind skips frames instead.
        const now = performance.now(); if (now - h.lastSend > 1000) h.inflight = 0;
        if (h.inflight >= 2) return; h.inflight++; h.lastSend = now;
        // The video's own size and frame rate go along: Oxide picks the size RIFE works at from them.
        const vw = src.videoWidth || 0, vh = src.videoHeight || 0, fps = srcDt ? (src.playbackRate || 1) / srcDt : 0;
        createImageBitmap(src, { resizeWidth: native.w, resizeHeight: native.h, resizeQuality: 'low' })
          .then(bmp => window.postMessage({ type: 'oxide-ai-page', op: 'frame', id, bmp, vw, vh, fps }, '*', [bmp])).catch(() => { h.inflight = Math.max(0, h.inflight - 1); });
      },
      destroy() { window.postMessage({ type: 'oxide-ai-page', op: 'bye' }, '*'); native.state = 'unknown'; } };
    return h;
  }
  const aiWanted = () => document.documentElement.dataset.oxideAiMotion === '1' && S.fluid && S.fluidAmt > 0;
  function killAI() { if (ai) { if (engine) engine.setAI(null); ai.destroy(); ai = null; } }
  function makeAI() {
    const frame = document.createElement('iframe'), ch = new MessageChannel();
    frame.src = chrome.runtime.getURL('ai/ai.html');
    frame.setAttribute('aria-hidden', 'true'); frame.tabIndex = -1;
    frame.style.cssText = 'position:fixed;left:-20px;top:-20px;width:1px;height:1px;opacity:0;pointer-events:none;border:0;';
    const h = { ready: false, state: 'AI motion: starting…', ms: 0, frame,
      send(src, id) {
        if (!h.ready) return;
        createImageBitmap(src, { resizeWidth: 640, resizeHeight: 384, resizeQuality: 'low' })
          .then(bmp => ch.port1.postMessage({ type: 'frame', id, bmp }, [bmp])).catch(() => {});
      },
      destroy() { try { ch.port1.close(); } catch (e) { /* already closed */ } frame.remove(); } };
    ch.port1.onmessage = e => {
      const m = e.data; if (!m || ai !== h) return;
      if (m.type === 'ready') { h.ready = true; h.state = 'AI motion on'; }
      else if (m.type === 'flow') { h.ms = h.ms ? h.ms * .9 + m.ms * .1 : m.ms; if (engine && engine.ai === h) engine.aiResult(m.id, m.w, m.h, m.flow, m.mask); }
      else if (m.type === 'error') { aiFailed = 'AI motion could not run: ' + m.message; killAI(); }
    };
    frame.addEventListener('load', () => { try { frame.contentWindow.postMessage({ type: 'wideglide-ai' }, '*', [ch.port2]); } catch (e) { aiFailed = 'AI motion could not start.'; killAI(); } });
    (document.body || document.documentElement).appendChild(frame);
    return h;
  }
  function syncAI() {
    if (!engine) return;
    const want = aiWanted() && engine.hasFloat;
    if (!want) { if (ai) killAI(); return; }
    if (native.state === 'unknown') askNative();
    if (native.state === 'ready') {
      if (!ai || !ai.native) { if (ai) killAI(); ai = makeNativeAI(); engine.setAI(ai); }
    } else if (ai && ai.native) {
      killAI();
    } else if (native.state === 'none' && !aiFailed && (!ai || !ai.frame.isConnected)) {
      // No native engine on this PC: AI motion runs on WebGPU here.
      if (ai) killAI(); ai = makeAI(); engine.setAI(ai);
    }
    // While Oxide's native engine is getting ready ('preparing', a few seconds), normal smooth motion carries on:
    // loading the WebGPU version meanwhile (a large runtime and model, compiled on the page's thread) would make
    // the video stutter, just to be replaced moments later.
  }
  function ensureGL() {
    if (engine) { if (engine.canvas.previousElementSibling !== video) video.after(engine.canvas); return true; }
    const c = document.createElement('canvas'); c.style.cssText = layerCSS + 'display:block;visibility:hidden;';
    try { engine = new WGEngine(c); } catch (e) { glWhy = 'This browser has no GPU drawing (WebGL2) available. Turn on hardware acceleration.'; return false; }
    c.addEventListener('webglcontextlost', () => { if (engine && engine.canvas === c) { c.remove(); engine = null; } });
    video.after(c); clockOff = null; grab(performance.now(), video.currentTime); return true;
  }
  let clockOff = null, srcDt = 0, lastMedia = -1;
  function grab(when, media) {
    if (!engine || !video || video.readyState < 2) return;
    try { engine.push(video, video.videoWidth, video.videoHeight, media, S.fluid && S.fluidAmt > 0 && !video.paused); }
    catch (e) { glWhy = e.name === 'SecurityError' ? 'This site blocks reading its video, so GPU effects are off. Zoom, stretch, light and contrast still work.' : 'The GPU effects failed on this video: ' + e.message; killGL(); tick(); return; }
    const rate = video.playbackRate || 1, off = when - media * 1000 / rate;
    clockOff = clockOff === null || Math.abs(off - clockOff) > 60 ? off : clockOff + (off - clockOff) * .08;
    const d = media - lastMedia; if (d > .004 && d < .2) srcDt = srcDt && Math.abs(d - srcDt) < .02 ? srcDt * .9 + d * .1 : d; lastMedia = media;
  }
  function frameLoop(v) {
    if (!v.requestVideoFrameCallback) return;
    const cb = (now, m) => { if (v !== video) return; try { grab(m.expectedDisplayTime, m.mediaTime); dirtyGlow = true; } finally { v.requestVideoFrameCallback(cb); } };
    v.requestVideoFrameCallback(cb);
  }
  function drawGL(now) {
    const c = engine.canvas, g = geo, w = Math.round(g.T.w * g.dpr), h = Math.round(g.T.h * g.dpr);
    if (c.width !== w || c.height !== h) { c.width = w; c.height = h; }
    syncAI();
    let t = engine.ai ? 2 : 1;
    // Shown one source frame late (two with AI motion), so the in-between is known.
    if (engine.canInterp() && !video.paused && clockOff !== null) {
      const rate = video.playbackRate || 1, { a, b, start } = engine.timing();
      t = clamp((now - clockOff - start * 1000 / rate) / ((b - a) * 1000 / rate), 0, 1) * S.fluidAmt / 100;
    }
    engine.render(t, { rect: g.rect, act: g.act, bend: g.bend, elastic: g.elastic, light: S.light / 200, contrast: S.contrast / 200,
      shadows: S.shadows / 100, vib: S.vib / 100, sharp: S.sharp / 100, pop: S.pop / 100 });
    if (engine.count) c.style.visibility = 'visible';
  }

  // ---------- glow ----------
  let glow = null, dirtyGlow = false, lastGlow = 0, level = 0;
  function killGlow() { if (glow) { glow.box.remove(); glow = null; } }
  function ensureGlow() {
    if (glow) { if (glow.box.nextElementSibling !== video) video.before(glow.box); return; }
    const box = document.createElement('div'), c = document.createElement('canvas'); c.width = 64; c.height = 36;
    box.style.cssText = layerCSS + 'overflow:hidden;background:#000;'; c.style.cssText = 'position:absolute;left:-10%;top:-10%;width:120%;height:120%;max-width:none;max-height:none;';
    box.append(c); video.before(box); glow = { box, c, x: c.getContext('2d') }; dirtyGlow = true;
  }
  function drawGlow(now) {
    if (dirtyGlow && now - lastGlow > 40 && video.readyState >= 2) {
      const a = geo.act, W = video.videoWidth, H = video.videoHeight; glow.x.globalAlpha = lastGlow ? .3 : 1; lastGlow = now; dirtyGlow = false;
      try { glow.x.drawImage(video, a[0] * W, a[1] * H, a[2] * W, a[3] * H, 0, 0, 64, 36); } catch (e) { /* frame not ready */ }
    }
    let p = 1; if (S.pulse) { p = .55 + .75 * pulse(); }
    const k = S.glowAmt / 100, blur = Math.round(geo.T.h * .045);
    glow.c.style.filter = `blur(${blur}px) saturate(1.4) brightness(${(k * 1.2 * p).toFixed(3)})`;
  }
  let audio = null;
  function killAudio() { if (audio) { audio.src && audio.src.disconnect(); audio.ctx.close().catch(() => {}); audio = null; } }
  // Listens to a copy of the sound. The real audio path is never touched.
  function pulse() {
    if (!audio && !video.mediaKeys && !video.paused && video.captureStream) {
      try {
        const st = video.captureStream(), tr = st.getAudioTracks(); st.getVideoTracks().forEach(t => t.stop());
        const ctx = new AudioContext(), an = ctx.createAnalyser(); an.fftSize = 512; an.smoothingTimeConstant = .5; audio = { ctx, an, buf: new Uint8Array(256), avg: 60 };
        if (tr.length) { audio.src = ctx.createMediaStreamSource(new MediaStream(tr)); audio.src.connect(an); }
      } catch (e) { audio = { ctx: { close: async () => {}, state: 'x', resume() {} }, an: null }; }
    }
    if (!audio || !audio.an) return .6;
    if (audio.ctx.state === 'suspended' && navigator.userActivation && navigator.userActivation.isActive) audio.ctx.resume();
    audio.an.getByteFrequencyData(audio.buf); let s = 0; for (let i = 0; i < 6; i++) s += audio.buf[i]; s /= 6;
    audio.avg += (s - audio.avg) * .01; const x = clamp((s - audio.avg * .7) / 110, 0, 1); level += (x - level) * (x > level ? .5 : .1); return level;
  }

  // ---------- black bars baked into the picture ----------
  const probe = document.createElement('canvas'); probe.width = 120; probe.height = 180; let px = null, barVote = 0, barNext = null;
  function detectBars() {
    if (!S.autoBars || S.shape !== 'auto' || video.mediaKeys || video.paused || video.readyState < 2 || (zoomMode() === 'off' && !S.glow)) return;
    px = px || probe.getContext('2d', { willReadFrequently: true }); let d;
    try { px.drawImage(video, 0, 0, 120, 180); d = px.getImageData(0, 0, 120, 180).data; } catch (e) { return resetProbe(); }
    const row = new Uint8Array(180), col = new Uint8Array(120); let max = 0;
    for (let y = 0, i = 0; y < 180; y++) for (let x = 0; x < 120; x++, i += 4) { const l = Math.max(d[i], d[i + 1], d[i + 2]); if (l > row[y]) row[y] = l; if (l > col[x]) col[x] = l; if (l > max) max = l; }
    if (max < 50) return;                                              // dark scene: say nothing
    const edge = (a, n) => { let s = 0, e = 0; while (s < n / 2 && a[s] < 20) s++; while (e < n / 2 && a[n - 1 - e] < 20) e++; const m = Math.min(s, e); return m / n < .03 || m / n > .3 ? 0 : (m + .3) / n; };
    const y = edge(row, 180), x = edge(col, 120), cy = bars ? bars[1] : 0, cx = bars ? bars[0] : 0;
    const apply = () => { bars = x || y ? [x, y, 1 - 2 * x, 1 - 2 * y] : null; barVote = 0; barNext = null; };
    if (y < cy - .008 || x < cx - .008) apply();                         // picture reached into a bar: show it at once
    else if (y > cy + .008 || x > cx + .008) { if (barNext && Math.abs(barNext[0] - x) < .012 && Math.abs(barNext[1] - y) < .012) { if (++barVote >= 3) apply(); } else { barNext = [x, y]; barVote = 1; } }
    else barVote = 0;
  }
  function resetProbe() { probe.width = 120; }

  // ---------- main loop ----------
  function tick() {
    if (dead) return;
    if (!alive()) { retire(); return; }
    attach(pick()); if (!video) { geo = null; hidePill(); syncHost(); return; }
    detectBars(); layout(); if (!geo) return;
    const blocked = glBlocked();
    if (geo.gl && !ensureGL()) layout(); if (!geo.gl) killGL();
    if (S.glow && document.fullscreenElement !== video) ensureGlow(); else killGlow();
    if (!S.pulse || !S.glow) killAudio();
    for (const [el] of [[engine && engine.canvas], [glow && glow.box]]) if (el) { if (geo.z !== 'auto') el.style.zIndex = geo.z; place(el, geo.T); }
    syncHost(); placeBar(); if ((engine || glow) && !raf) raf = requestAnimationFrame(loop); status(blocked);
  }
  let prev = 0; const gaps = [];
  function loop(now) {
    raf = 0; if (prev) { gaps.push(now - prev); if (gaps.length > 60) { gaps.sort((a, b) => a - b); hz = Math.round(1000 / gaps[30]); gaps.length = 0; } } prev = now;
    if (!video || !geo || !(engine || glow)) { prev = 0; return; }
    raf = requestAnimationFrame(loop);
    try { if (engine) drawGL(now); if (glow) drawGlow(now); } catch (e) { glWhy = 'The GPU effects failed: ' + e.message; killGL(); }
  }
  const ticker = setInterval(tick, 500); addEventListener('resize', tick); document.addEventListener('fullscreenchange', () => { tick(); setTimeout(tick, 150); });
  document.addEventListener('play', () => setTimeout(tick, 30), true);

  // ---------- panel ----------
  const h = (tag, props = {}, ...kids) => { const e = document.createElement(tag); for (const k in props) k in e ? e[k] = props[k] : e.setAttribute(k, props[k]); e.append(...kids); return e; };
  const CSS = `:host{all:initial} *{box-sizing:border-box;font:13px/1.35 "Segoe UI",system-ui,sans-serif}
  .wrap{position:fixed;transform:translateX(-50%);display:flex;flex-direction:column;align-items:center;gap:8px;color:#ecebe4;opacity:0;visibility:hidden;transition:opacity .18s,visibility .18s;pointer-events:none}
  .wrap.on{opacity:1;visibility:visible} .wrap.on>*{pointer-events:auto}
  .bar,.drop{background:#1d1f1cf2;border:1px solid #474b43;box-shadow:0 8px 30px #0009}
  .bar{display:flex;gap:2px;padding:4px;border-radius:12px;max-width:100%} .bar button{background:none;border-color:transparent;white-space:nowrap;display:flex;align-items:center;gap:6px;padding:7px 11px}
  .bar button:hover{background:#3d4238} .bar button[aria-expanded=true]{background:#474d40} .bar svg{width:17px;height:17px;flex:none;fill:none;stroke:currentColor;stroke-width:1.8;stroke-linecap:round;stroke-linejoin:round}
  .bar button.live svg{color:#d9e88c} .bar button.quick[aria-pressed=true]{background:#d9e88c} .bar button.quick[aria-pressed=true] svg{color:#1a1c17}
  .slim .bar span{display:none}
  .drop{width:380px;max-width:100%;overflow:auto;border-radius:12px;padding:14px 16px;display:none;scrollbar-width:thin;scrollbar-color:#666 transparent} .drop.on{display:block}
  .drop section{display:none} .drop section.on{display:block} .row{display:flex;gap:6px;flex-wrap:wrap;margin-bottom:8px}
  button,select{color:inherit;background:#30342d;border:1px solid #4b5046;border-radius:7px;padding:6px 10px;cursor:pointer} button:hover{background:#3d4238}
  button[aria-pressed=true]{background:#d9e88c;color:#1a1c17;border-color:#d9e88c;font-weight:600} button:focus-visible,select:focus-visible,input:focus-visible{outline:2px solid #fff;outline-offset:2px}
  label{display:grid;grid-template-columns:104px 1fr 38px;align-items:center;gap:8px;min-height:30px} label.c{display:flex;cursor:pointer} label output{text-align:right;color:#b9bbb0;font-variant-numeric:tabular-nums}
  input{accent-color:#d9e88c;margin:0;min-width:0} input[type=checkbox]{width:16px;height:16px} .note{color:#c3c5ba;margin:8px 0 0;font-size:12px} .warn{color:#ffc78a}`;
  let host, wrap, bar, drop, stat, controls = [], barT = 0, tab = null, lastTab = 'Screen';
  function build() {
    host = h('div'); host.id = 'wideglide-host'; host.style.cssText = 'position:fixed;left:0;top:0;width:0;height:0;z-index:2147483647;';
    const root = host.attachShadow({ mode: 'open' }), sheet = new CSSStyleSheet(); sheet.replaceSync(CSS); root.adoptedStyleSheets = [sheet];
    const bind = (el, f) => { controls.push(f); return el; };
    const choice = (key, items) => h('div', { className: 'row' }, ...items.map(([v, name, tip]) => { const b = h('button', { textContent: name, title: tip || '', onclick: () => set({ [key]: v }) }); return bind(b, () => b.setAttribute('aria-pressed', S[key] === v)); }));
    // The box is flipped by WideGlide itself (not left to the browser), so a click another script cancels can't
    // leave the box and the setting disagreeing.
    const check = (key, name) => {
      const i = h('input', { type: 'checkbox', onclick: e => { e.preventDefault(); const v = !S[key]; setTimeout(() => set({ [key]: v }), 0); } });
      controls.push(() => { i.checked = S[key]; }); return h('label', { className: 'c' }, i, name); };
    const slide = (key, name, min, max) => { const o = h('output'), i = h('input', { type: 'range', min, max, oninput: () => set({ [key]: +i.value }), title: 'Double-click to reset' }); i.ondblclick = () => set({ [key]: DEF[key] });
      controls.push(() => { i.value = S[key]; o.textContent = S[key]; }); return h('label', {}, name, i, o); };
    const shape = h('select', { onchange: () => set({ shape: shape.value }) }, ...[['auto', 'Automatic'], ['1.3333', '4:3'], ['1.6', '16:10'], ['1.7778', '16:9'], ['2', '18:9'], ['2.3704', '21:9'], ['3.5556', '32:9']].map(([value, textContent]) => h('option', { value, textContent })));
    controls.push(() => { shape.value = S.shape; });
    stat = h('p', { className: 'note' });
    const all = h('button', { textContent: 'Use on every site', onclick: async () => { const k = Object.keys(await chrome.storage.local.get(null)).filter(x => x.startsWith('site:')); await chrome.storage.local.remove(k); await chrome.storage.local.set({ default: S }); all.textContent = 'Saved for every site'; setTimeout(() => { all.textContent = 'Use on every site'; }, 1500); } });
    const preset = n => { const b = h('button', { textContent: n, onclick: () => set(PRESETS[n]) }); return bind(b, () => b.setAttribute('aria-pressed', Object.keys(PRESETS[n]).every(k => PRESETS[n][k] === S[k]))); };
    const TABS = {
      Screen: ['M3 5h18v14H3zM7 9v6M17 9v6M10 12H7M14 12h3', () => S.mode !== 'off', choice('mode', [['off', 'Normal', 'Leave the video alone'], ['fit', 'Fit', 'Whole picture, as large as possible'], ['fill', 'Fill', 'Fill the screen, crop the overflow'], ['elastic', 'Elastic', 'Fill without cropping, stretching mostly the edges'], ['stretch', 'Stretch', 'Fill by stretching everything']]),
        h('label', {}, 'Picture shape', shape), slide('zoom', 'Fine zoom', 50, 200), slide('panX', 'Move sideways', -100, 100), slide('panY', 'Move up/down', -100, 100), check('autoBars', 'Find black bars inside the video'), check('windowed', 'Also when not full screen')],
      Motion: ['M3 8h11M3 12h7M3 16h11M15 7l5 5-5 5', () => S.fluid, check('fluid', 'Create in-between frames'), slide('fluidAmt', 'Smoothness', 0, 100)],
      Glow: ['M8 9h8v6H8zM12 2v3M12 19v3M2 12h3M19 12h3M5 5l2 2M17 17l2 2M19 5l-2 2M7 17l-2 2', () => S.glow, check('glow', 'Light the empty space around the video'), slide('glowAmt', 'Brightness', 0, 100), check('pulse', 'Pulse with the sound')],
      Picture: ['M4 7h9M17 7h3M4 17h3M11 17h9M15 5v4M9 15v4', () => Object.keys(PIC).some(k => S[k]), slide('light', 'Light', -100, 100), slide('contrast', 'Contrast', -100, 100), slide('shadows', 'Shadows', -100, 100), slide('vib', 'Vibrance', -100, 100), slide('sharp', 'Sharpness', 0, 100), slide('pop', 'HDR boost', 0, 100)],
      Presets: ['M12 4l2.4 5 5.6.8-4 3.9.9 5.5-4.9-2.6-4.9 2.6.9-5.5-4-3.9 5.6-.8z', () => false, h('div', { className: 'row' }, ...Object.keys(PRESETS).map(preset)), h('p', { className: 'note', textContent: 'Changes are remembered for this site.' }), h('div', { className: 'row', style: 'margin-top:8px' }, all, h('button', { textContent: 'Reset this site', onclick: () => set({ ...DEF }) })),
        h('p', { className: 'note', textContent: 'Alt+Shift+Z fill, X this menu, F smooth motion, G glow' })] };
    const icon = d => { const n = 'http://www.w3.org/2000/svg', g = document.createElementNS(n, 'svg'), p = document.createElementNS(n, 'path'); g.setAttribute('viewBox', '0 0 24 24'); g.setAttribute('aria-hidden', 'true'); p.setAttribute('d', d); g.append(p); return g; };
    const quick = h('button', { className: 'quick', title: 'Fill the screen on/off. Scroll to fine-tune the zoom.', 'aria-label': 'Fill the screen', onclick: () => set({ mode: S.mode === 'fill' ? 'off' : 'fill' }) }, icon('M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5'), h('span', { textContent: 'Fill' }));
    bind(quick, () => quick.setAttribute('aria-pressed', S.mode === 'fill'));
    quick.addEventListener('wheel', e => { e.preventDefault(); set({ mode: S.mode === 'off' ? 'fill' : S.mode, zoom: clamp(S.zoom - Math.sign(e.deltaY) * 2, 50, 200) }); }, { passive: false });
    bar = h('div', { className: 'bar', role: 'toolbar', 'aria-label': 'WideGlide video controls' }, quick); drop = h('div', { className: 'drop' });
    for (const n in TABS) {
      const [d, live, ...kids] = TABS[n], sec = h('section', { 'aria-label': n }, ...kids);
      const b = h('button', { 'aria-label': n, title: n, onclick: () => show(tab === n ? null : n) }, icon(d), h('span', { textContent: n }));
      controls.push(() => { b.classList.toggle('live', !!live()); b.setAttribute('aria-expanded', tab === n); sec.classList.toggle('on', tab === n); }); bar.append(b); drop.append(sec);
    }
    drop.append(stat); wrap = h('div', { className: 'wrap' }, bar, drop); root.append(wrap);
    for (const t of ['keydown', 'keyup', 'keypress', 'click', 'dblclick', 'mousedown', 'mouseup', 'pointerdown', 'pointerup', 'wheel', 'touchstart']) host.addEventListener(t, e => e.stopPropagation());
  }
  const open = () => !!tab;
  function show(n) { tab = n; if (n) lastTab = n; drop.classList.toggle('on', !!n); refresh(); tick(); wake(); }
  // The bar sits at the top centre of the video and follows it.
  function placeBar() {
    if (!wrap || !geo) return; const T = geo.T, top = Math.max(8, T.y + 12), w = Math.min(T.w, innerWidth) - 16;
    if (T.y + T.h < 90 || T.y > innerHeight - 60) { wrap.classList.remove('on'); return; }
    wrap.style.left = clamp(T.x + T.w / 2, w / 2, innerWidth - w / 2) + 'px'; wrap.style.top = top + 'px'; wrap.style.width = w + 'px';
    wrap.classList.toggle('slim', w < 600); drop.style.maxHeight = Math.max(160, innerHeight - top - 64) + 'px';
  }
  function wake() {
    if (!host) { build(); refresh(); } syncHost(); wrap.classList.add('on'); placeBar(); clearTimeout(barT);
    barT = setTimeout(function hide() { if (open() || bar.matches(':hover')) barT = setTimeout(hide, 1000); else hidePill(); }, 2200);
  }
  function syncHost() { if (!host) return; const fs = document.fullscreenElement, home = fs && fs.tagName !== 'VIDEO' && fs.tagName !== 'IFRAME' ? fs : document.documentElement; if (host.parentNode !== home) home.append(host); }
  function refresh() { controls.forEach(f => f()); }
  function toggle() { if (!host) { build(); refresh(); } show(tab ? null : lastTab); }
  function status(blocked) {
    if (!open()) return; let s = `${video.videoWidth}\u00d7${video.videoHeight}`, warn = false;
    if (blocked && needsGL()) { s = blocked; warn = true; }
    else if (S.fluid) { const f = srcDt ? Math.round(1 / srcDt * (video.playbackRate || 1)) : 0; if (engine && !engine.hasFloat) { s = 'This graphics card cannot run smooth motion.'; warn = true; } else if (f) s += f >= hz * .9 ? `, already ${f} fps on a ${hz} Hz screen` : `, ${f} fps smoothed to ${hz} Hz`;
      if (ai && ai.native) s += `. ${ai.state}${ai.ms ? `, ${ai.ms.toFixed(1)} ms a frame` : ''})`;
      else if (ai) s += `. ${ai.state}${ai.ms ? ` (RIFE on WebGPU, ${Math.round(ai.ms)} ms a frame)` : ''}`;
      if (!(ai && ai.native) && native.state === 'preparing' && native.text) s += '. Native: ' + native.text;
      else if (aiFailed && document.documentElement.dataset.oxideAiMotion === '1') { s += '. ' + aiFailed; warn = true; } }
    if (S.mode !== 'off' && zoomMode() === 'off') s += '. Screen mode starts in full screen.';
    stat.textContent = s; stat.classList.toggle('warn', warn);
  }
  function hidePill() { if (!wrap) return; wrap.classList.remove('on'); if (tab) { tab = null; drop.classList.remove('on'); refresh(); } }
  const over = e => { const T = geo && geo.T; return T && e.clientX >= T.x && e.clientX <= T.x + T.w && e.clientY >= T.y && e.clientY <= T.y + T.h; };
  addEventListener('mousemove', e => { if (dead) return; if (video && video.offsetWidth >= 320 && over(e)) wake(); }, { passive: true, capture: true });
  // A click on the video while a menu is open just closes the menu; it does not pause the video.
  addEventListener('click', e => { if (dead || !open() || e.composedPath().includes(host)) return; if (over(e)) { e.preventDefault(); e.stopImmediatePropagation(); } show(null); }, true);
  addEventListener('keydown', e => {
    if (dead || !e.altKey || !e.shiftKey || e.ctrlKey || e.metaKey || !video) return;
    const f = { KeyZ: () => set({ mode: S.mode === 'fill' ? 'off' : 'fill' }), KeyX: toggle, KeyF: () => set({ fluid: !S.fluid }), KeyG: () => set({ glow: !S.glow }) }[e.code];
    if (f) { e.preventDefault(); e.stopImmediatePropagation(); f(); }
  }, true);
  chrome.runtime.onMessage.addListener((m, _s, reply) => { if (m.type === 'wideglide-toggle') { tick(); if (video) { toggle(); reply(true); } } });
})();
