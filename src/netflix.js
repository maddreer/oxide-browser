// Oxide Browser's Netflix helper, for the "Standard with ads" plan and everyone else.
//
// Netflix puts its ads in the same stream as the show, so they can't be blocked by address the way
// YouTube's can. Instead, while Netflix's ad countdown is on screen, this plays the ad muted, dimmed and as
// fast as the player allows, then puts speed, sound and picture back. It also closes the ad Netflix shows
// when you pause, and (if you want) presses "Skip intro" / "Skip recap" and answers "Are you still watching?".
//
// The approach (watch the ad countdown, then mute and speed up) is the one Streaming Enhanced uses
// (https://github.com/Dreamlinerm/Netflix-Prime-Auto-Skip, GPL-3.0). This is Oxide's own implementation.
//
// Settings come from the browser: it calls window.__oxideNfSettings({ads, intros, still}).
(function () {
  if (!/(^|\.)netflix\.com$/.test(location.hostname)) return;
  if (window.__oxideNfInit) return;
  window.__oxideNfInit = true;

  const send = msg => { try { window.ipc.postMessage(JSON.stringify(msg)); } catch (e) {} };
  let cfg = { ads: true, intros: false, still: true };
  window.__oxideNfSettings = c => {
    cfg = Object.assign(cfg, c || {});
    if (!cfg.ads) endAd();
  };
  send({ t: 'nf_query' });

  // Fastest rate Netflix's player keeps up with in Edge's engine (which Oxide uses). Faster rates stall.
  const AD_RATE = 3;

  const q = s => document.querySelector(s);
  const visible = el => !!el && (el.checkVisibility ? el.checkVisibility({ opacityProperty: true, visibilityProperty: true }) : el.offsetParent !== null);
  const video = () => q('.watch-video video') || q('video');

  // Seconds left in the ad break, from Netflix's countdown ("0:25" or "25"); 0 when no ad is showing.
  function adSecondsLeft() {
    const el = q('[data-uia="ads-info-time"]') || q('[data-uia="ad-break-countdown"]');
    if (!el || !visible(el)) return 0;
    const t = (el.textContent || '').trim();
    const m = /(\d+):(\d{1,2})/.exec(t);
    if (m) return Number(m[1]) * 60 + Number(m[2]);
    const n = parseInt(t.replace(/\D+/g, ''), 10);
    return Number.isFinite(n) ? n : 0;
  }

  // ---- A small note over the player while an ad is being fast-forwarded ----
  let note = null;
  function showNote(left) {
    const host = q('.watch-video') || document.body;
    if (!note || !note.isConnected) {
      note = document.createElement('div');
      note.style.cssText = 'position:absolute;left:50%;top:50%;transform:translate(-50%,-50%);z-index:2147483646;pointer-events:none;'
        + 'background:rgba(20,21,26,.88);color:#e7e8ec;border:1px solid rgba(255,255,255,.14);border-radius:12px;padding:12px 18px;'
        + 'font:600 15px "Segoe UI",Roboto,sans-serif;box-shadow:0 10px 30px rgba(0,0,0,.5);display:flex;align-items:center;gap:10px';
      const dot = document.createElement('span');
      dot.style.cssText = 'width:10px;height:10px;border-radius:50%;background:#e50914;animation:oxnfp 1s ease-in-out infinite';
      const txt = document.createElement('span');
      note.append(dot, txt);
      try {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync('@keyframes oxnfp{0%,100%{opacity:.35;transform:scale(.8)}50%{opacity:1;transform:scale(1.15)}}');
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
      } catch (e) {}
      host.appendChild(note);
    }
    note.lastChild.textContent = `Oxide is skipping an ad… ${left > 0 ? Math.ceil(left / AD_RATE) + 's' : ''}`;
  }
  function hideNote() { if (note) { note.remove(); note = null; } }

  // ---- Ads: mute, dim and speed up while the countdown shows; put everything back afterwards ----
  let inAd = false, saved = null;
  function startAd(v) {
    if (!inAd) {
      saved = { muted: v.muted, rate: v.playbackRate === AD_RATE ? 1 : v.playbackRate, opacity: v.style.opacity };
      inAd = true;
    }
    if (!v.muted) v.muted = true;
    if (v.playbackRate !== AD_RATE) { try { v.playbackRate = AD_RATE; } catch (e) {} }
    v.style.opacity = '0';
    if (v.paused) v.play().catch(() => {});
  }
  function endAd() {
    if (!inAd) return;
    inAd = false;
    const v = video();
    if (v && saved) {
      try { v.playbackRate = saved.rate || 1; } catch (e) {}
      v.muted = saved.muted;
      v.style.opacity = saved.opacity || '';
    }
    saved = null;
    hideNote();
  }

  // ---- The ad Netflix shows over a paused video: close it once per pause, and stay paused ----
  let pauseAdHandledAt = -1;
  function closePauseAd(v) {
    const box = q('[data-uia="pause-ad-title-display"]');
    const btn = q('button[data-uia="pause-ad-expand-button"]');
    if (!btn || !visible(box)) return;
    const at = v ? Math.round(v.currentTime * 10) : 0;
    if (at === pauseAdHandledAt) return;
    pauseAdHandledAt = at;
    btn.click();
    setTimeout(() => { const x = video(); if (x && !x.paused) x.pause(); }, 120);
  }

  const clickIfShown = sel => { const b = q(sel); if (b && visible(b)) { b.click(); return true; } return false; };

  function tick() {
    const v = video();
    if (cfg.ads) {
      const left = adSecondsLeft();
      if (v && left > 1) { startAd(v); showNote(left); }
      else if (inAd && left <= 1) endAd();
      closePauseAd(v);
    }
    if (cfg.intros) {
      clickIfShown('button[data-uia="player-skip-intro"]') || clickIfShown('button[data-uia="player-skip-recap"]')
        || clickIfShown('button[data-uia="player-skip-preplay"]');
    }
    if (cfg.still) clickIfShown('button[data-uia="interrupt-autoplay-continue"]');
  }
  setInterval(tick, 250);
})();
