// Oxide Browser's SponsorBlock: skips sponsor reads, self-promotion and other marked segments in YouTube
// videos, shows "Skipped … · Undo", and marks the segments on the progress bar.
// Segments come from the browser (sponsorblock.rs, which asks SponsorBlock privately); this script only
// watches the video. Built with DOM calls (no innerHTML): YouTube enforces Trusted Types.
(function () {
  if (!/(^|\.)youtube\.com$/.test(location.hostname)) return;
  if (window.__oxideSbInit) return;
  window.__oxideSbInit = true;

  const send = msg => { try { window.ipc.postMessage(JSON.stringify(msg)); } catch (e) {} };
  let on = true, cats = ['sponsor', 'selfpromo'];
  let vid = null, segs = [], undone = new Set(), lastSkip = { uuid: '', at: 0 }, muting = null;

  function videoId() {
    const u = new URL(location.href);
    if (u.pathname === '/watch') return u.searchParams.get('v');
    const m = /^\/(shorts|live|embed)\/([\w-]{11})/.exec(u.pathname);
    return m ? m[2] : null;
  }
  const player = () => document.querySelector('#movie_player') || document.querySelector('.html5-video-player');
  const video = () => document.querySelector('#movie_player video') || document.querySelector('video.html5-main-video') || document.querySelector('video');
  const inAd = () => !!document.querySelector('.html5-video-player.ad-showing');
  const fmt = s => { s = Math.max(0, Math.round(s)); return Math.floor(s / 60) + ':' + String(s % 60).padStart(2, '0'); };

  // ---- "Skipped sponsor · Undo" note, in the player (so it shows in full screen too) ----
  let toastHost = null, toastTimer = null;
  function toast(seg, undo) {
    const p = player(); if (!p) return;
    if (!toastHost || !toastHost.isConnected) {
      toastHost = document.createElement('div');
      toastHost.style.cssText = 'position:absolute;left:12px;bottom:64px;z-index:70;pointer-events:auto';
      const root = toastHost.attachShadow({ mode: 'open' });
      try {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync(`
          .t { display:flex; align-items:center; gap:10px; background:rgba(20,21,26,.92); color:#e7e8ec; border:1px solid rgba(255,255,255,.12);
               border-radius:10px; padding:8px 8px 8px 12px; font:500 13px "Segoe UI", Roboto, sans-serif; box-shadow:0 6px 20px rgba(0,0,0,.45);
               animation: in .32s cubic-bezier(.2,1.3,.4,1); }
          .t.out { animation: out .25s ease-in forwards; }
          .dot { width:10px; height:10px; border-radius:50%; flex:none; }
          .lbl small { color:#9a9ca6; margin-left:6px; }
          button { background:#2b2e37; color:#e7e8ec; border:1px solid #3a3d48; border-radius:7px; padding:4px 10px; font:600 12px "Segoe UI", Roboto, sans-serif; cursor:pointer; }
          button:hover { background:#3a3d48; }
          .x { background:none; border:none; color:#9a9ca6; padding:2px 6px; font-size:14px; }
          @keyframes in { from { opacity:0; transform: translateY(10px) scale(.96); } to { opacity:1; transform:none; } }
          @keyframes out { to { opacity:0; transform: translateY(6px); } } `);
        root.adoptedStyleSheets = [sheet];
      } catch (e) {}
      p.appendChild(toastHost);
    }
    const root = toastHost.shadowRoot;
    while (root.firstChild) root.firstChild.remove();
    const box = document.createElement('div'); box.className = 't';
    const dot = document.createElement('span'); dot.className = 'dot'; dot.style.background = seg.color;
    const lbl = document.createElement('span'); lbl.className = 'lbl';
    lbl.textContent = (seg.action === 'mute' ? 'Muted ' : 'Skipped ') + seg.name.split(' (')[0].toLowerCase().replace(/^\w/, c => c.toUpperCase());
    const len = document.createElement('small'); len.textContent = fmt(seg.end - seg.start); lbl.appendChild(len);
    const btn = document.createElement('button'); btn.textContent = 'Undo';
    btn.onclick = e => { e.stopPropagation(); undo(); hide(); };
    const x = document.createElement('button'); x.className = 'x'; x.textContent = '✕'; x.title = 'Close';
    x.onclick = e => { e.stopPropagation(); hide(); };
    box.append(dot, lbl, btn, x); root.appendChild(box);
    clearTimeout(toastTimer); toastTimer = setTimeout(hide, 5000);
    function hide() { box.classList.add('out'); setTimeout(() => box.remove(), 260); }
  }

  // ---- Colored marks on the progress bar ----
  function drawBar() {
    document.querySelectorAll('.oxide-sb-bar').forEach(e => e.remove());
    const v = video(), bar = document.querySelector('#movie_player .ytp-progress-bar') || document.querySelector('.ytp-progress-bar');
    if (!on || !v || !bar || !segs.length || !(v.duration > 0) || inAd()) return;
    const layer = document.createElement('div'); layer.className = 'oxide-sb-bar';
    layer.style.cssText = 'position:absolute;left:0;right:0;top:0;bottom:0;pointer-events:none;z-index:40';
    for (const s of segs) {
      if (!cats.includes(s.category) || s.action === 'full') continue;
      const left = Math.max(0, s.start / v.duration), width = s.action === 'poi' ? 0.004 : Math.max(0.002, (s.end - s.start) / v.duration);
      const m = document.createElement('div');
      m.style.cssText = `position:absolute;top:0;bottom:0;left:${(left * 100).toFixed(3)}%;width:${(width * 100).toFixed(3)}%;background:${s.color};opacity:.7`;
      layer.appendChild(m);
    }
    bar.appendChild(layer);
  }

  // ---- Skipping ----
  function check() {
    if (!on || !segs.length || inAd()) return;
    const v = video(); if (!v || v.readyState < 1) return;
    const t = v.currentTime;
    if (muting && (t < muting.start || t >= muting.end)) { v.muted = muting.wasMuted; muting = null; }
    for (const s of segs) {
      if (!cats.includes(s.category) || undone.has(s.uuid)) continue;
      if (t < s.start || t >= s.end - 0.25) continue;
      if (s.action === 'skip') {
        if (lastSkip.uuid === s.uuid && Date.now() - lastSkip.at < 1500) continue;
        lastSkip = { uuid: s.uuid, at: Date.now() };
        const end = Math.min(s.end, (v.duration || s.end) - 0.05);
        v.currentTime = end;
        send({ t: 'sb_viewed', uuid: s.uuid });
        toast(s, () => { undone.add(s.uuid); v.currentTime = s.start; });
        return;
      }
      if (s.action === 'mute' && !muting) {
        muting = { start: s.start, end: s.end, wasMuted: v.muted };
        v.muted = true;
        toast(s, () => { undone.add(s.uuid); if (muting) { v.muted = muting.wasMuted; muting = null; } });
        return;
      }
    }
  }

  // The browser answers a lookup with the video's segments.
  window.__oxideSb = (id, list) => {
    if (id !== vid) return;
    segs = Array.isArray(list) ? list : [];
    drawBar();
    check();
  };
  // The settings changed (the YouTube chip next to the address bar): apply them at once.
  window.__oxideSbSettings = (enabled, categories) => {
    const was = on;
    on = !!enabled; cats = Array.isArray(categories) ? categories : cats;
    if (!on && muting) { const v = video(); if (v) v.muted = muting.wasMuted; muting = null; }
    if (on && !was && vid && !segs.length) send({ t: 'sb_query', id: vid }); // just switched on: look the video up
    drawBar();
  };

  // A new video (YouTube changes videos without loading a new page): look up its segments.
  function watch() {
    const id = videoId();
    if (id !== vid) {
      vid = id; segs = []; undone = new Set(); muting = null;
      document.querySelectorAll('.oxide-sb-bar').forEach(e => e.remove());
      if (id) send({ t: 'sb_query', id });
    }
  }
  setInterval(() => { watch(); check(); }, 250);
  document.addEventListener('yt-navigate-finish', watch);
  // Redraw the marks when the video's length is known, and keep them on the bar if YouTube rebuilds it.
  document.addEventListener('durationchange', drawBar, true);
  document.addEventListener('timeupdate', () => {
    check();
    if (segs.length && on && !document.querySelector('.oxide-sb-bar')) drawBar();
  }, true);
  watch();
})();
