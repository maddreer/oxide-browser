// Oxide Browser's YouTube ad blocker. Runs in the page before YouTube's own scripts.
//
// Technique (as documented by AdPrune, MIT, https://github.com/achintha-ekanayake/AdPrune):
//  1. Remove the ad fields from YouTube's player data before the player reads it, so no ad
//     break is ever scheduled. Video, caption and playability data is never touched.
//  2. A watchdog skips any ad that still gets through (for example server-inserted ones).
//  3. Hide ad boxes on the page.
// This is Oxide's own implementation of that approach.
//
// It switches itself off when window.__oxideYtOff is true (set by the browser when the user
// says they have YouTube Premium, or turns ad blocking off for YouTube). The flag is read each
// time, so the browser can flip it without reinstalling the hooks.
(function () {
  if (!/(^|\.)youtube(-nocookie)?\.com$/.test(location.hostname)) return;
  if (window.__oxideYt) return;
  window.__oxideYt = true;

  const off = () => window.__oxideYtOff === true;

  const AD_KEYS = ['adPlacements', 'playerAds', 'adSlots', 'adBreakHeartbeatParams', 'adBreakParams'];

  // Removes ad fields from a player response (and from the player response nested in a /next or page response).
  function prune(obj, depth) {
    if (!obj || typeof obj !== 'object' || depth > 4) return false;
    let changed = false;
    for (const key of AD_KEYS) {
      if (key in obj) { delete obj[key]; changed = true; }
    }
    for (const key of ['playerResponse', 'response', 'contents']) {
      if (obj[key] && typeof obj[key] === 'object' && prune(obj[key], depth + 1)) changed = true;
    }
    if (Array.isArray(obj)) {
      for (const item of obj) if (prune(item, depth + 1)) changed = true;
    }
    return changed;
  }

  // Make the replaced functions look built in, so checks like fetch.toString() see "native code".
  const nativeToString = Function.prototype.toString;
  const disguised = new WeakMap();
  const fakeToString = function toString() {
    return disguised.has(this) ? disguised.get(this) : nativeToString.call(this);
  };
  disguised.set(fakeToString, nativeToString.call(nativeToString));
  Function.prototype.toString = fakeToString;
  const disguise = (fake, real) => { disguised.set(fake, nativeToString.call(real)); return fake; };

  // 1a. JSON.parse: the player response often arrives as a JSON string.
  const realParse = JSON.parse;
  JSON.parse = disguise(function parse(text, reviver) {
    const result = realParse.call(this, text, reviver);
    if (!off()) { try { prune(result, 0); } catch (e) {} }
    return result;
  }, realParse);

  // 1b. Data embedded in the page HTML (var ytInitialPlayerResponse = {...}).
  for (const name of ['ytInitialPlayerResponse', 'ytInitialData']) {
    let value;
    try {
      Object.defineProperty(window, name, {
        configurable: true,
        get() { return value; },
        set(v) { if (!off()) { try { prune(v, 0); } catch (e) {} } value = v; },
      });
    } catch (e) {}
  }

  // 1c. fetch() calls to the player and next endpoints.
  const isPlayerUrl = url => /\/youtubei\/v1\/(player|next|reel)/.test(url);
  const realFetch = window.fetch;
  window.fetch = disguise(async function fetch(input, init) {
    const response = await realFetch.call(this, input, init);
    if (off()) return response;
    try {
      const url = typeof input === 'string' ? input : (input && input.url) || '';
      if (!isPlayerUrl(url)) return response;
      const data = await response.clone().json();
      if (!prune(data, 0)) return response;
      return new Response(JSON.stringify(data), {
        status: response.status, statusText: response.statusText, headers: response.headers,
      });
    } catch (e) {
      return response;
    }
  }, realFetch);

  // 1d. XMLHttpRequest (older code paths).
  const xhrOpen = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = disguise(function open(method, url) {
    this.__oxideUrl = String(url || '');
    return xhrOpen.apply(this, arguments);
  }, xhrOpen);
  const textDesc = Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype, 'responseText');
  if (textDesc && textDesc.get) {
    Object.defineProperty(XMLHttpRequest.prototype, 'responseText', {
      configurable: true,
      get: disguise(function () {
        const text = textDesc.get.call(this);
        if (off() || !isPlayerUrl(this.__oxideUrl || '') || this.readyState !== 4) return text;
        try {
          const data = realParse(text);
          return prune(data, 0) ? JSON.stringify(data) : text;
        } catch (e) { return text; }
      }, textDesc.get),
    });
  }

  // 3. Hide ad boxes in the feed, sidebar and player, and the "ad blockers are not allowed" popup.
  const CSS = `
    ytd-ad-slot-renderer, ytd-in-feed-ad-layout-renderer, ytd-promoted-sparkles-web-renderer,
    ytd-promoted-video-renderer, ytd-display-ad-renderer, ytd-banner-promo-renderer,
    ytd-statement-banner-renderer, ytd-player-legacy-desktop-watch-ads-renderer, #player-ads,
    #masthead-ad, ytd-rich-item-renderer:has(> #content > ytd-ad-slot-renderer),
    ytd-rich-section-renderer:has(ytd-statement-banner-renderer), .ytp-ad-overlay-container,
    .ytp-ad-image-overlay, .ytp-featured-product, ytd-merch-shelf-renderer,
    ytm-promoted-sparkles-web-renderer, ad-slot-renderer,
    tp-yt-paper-dialog:has(ytd-enforcement-message-view-model), ytd-enforcement-message-view-model
    { display: none !important; }`;
  let style = null;
  function syncStyle() {
    if (off()) { if (style) { style.remove(); style = null; } return; }
    if (!style) {
      style = document.createElement('style');
      style.id = '__oxide_yt';
      style.textContent = CSS;
    }
    if (!style.isConnected) (document.head || document.documentElement).appendChild(style);
  }

  // 2. Watchdog: if an ad is playing anyway, mute it, jump to its end and press Skip.
  let mutedByUs = false;
  function watchdog() {
    syncStyle();
    const player = document.querySelector('#movie_player, .html5-video-player');
    const adPlaying = !off() && player && player.classList.contains('ad-showing');
    if (!adPlaying && mutedByUs) {
      // The ad is over: give the sound back.
      const video = player && player.querySelector('video');
      if (video) video.muted = false;
      mutedByUs = false;
    }
    if (off()) return;
    if (adPlaying) {
      const video = player.querySelector('video');
      if (video) {
        if (!video.muted) { video.muted = true; mutedByUs = true; }
        if (isFinite(video.duration) && video.duration > 0) video.currentTime = video.duration;
      }
      const skip = player.querySelector('.ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern, .ytp-ad-skip-button-slot button');
      if (skip) skip.click();
    }
    // If the anti-adblock popup paused the video, close it and resume.
    const popup = document.querySelector('ytd-enforcement-message-view-model');
    if (popup) {
      const dialog = popup.closest('tp-yt-paper-dialog');
      if (dialog) dialog.remove();
      document.querySelectorAll('tp-yt-iron-overlay-backdrop').forEach(b => b.remove());
      const video = document.querySelector('#movie_player video');
      if (video && video.paused) video.play().catch(() => {});
    }
  }
  // 4. Shorts self-repair (always on, ad blocking or not). Now and then a Short comes up black and won't
  //    play, often the first one after Oxide starts; a reload fixes it. If the Short on screen still hasn't
  //    started a few seconds after it came up, and you haven't touched the page since, press play for it;
  //    if that doesn't help, reload once (never twice for the same Short).
  let shortKey = '', shortSince = 0, shortTouched = false, shortNudged = false;
  const shortId = () => { const m = /^\/shorts\/([\w-]{11})/.exec(location.pathname); return m ? m[1] : ''; };
  ['pointerdown', 'keydown', 'wheel'].forEach(ev => addEventListener(ev, e => {
    // Scrolling to the next Short is not "touching" the current one.
    if (ev === 'wheel' || (ev === 'keydown' && /Arrow(Up|Down)|Page(Up|Down)/.test(e.key))) return;
    shortTouched = true;
  }, true));
  // A Short in a background tab gets a fresh few seconds once you look at it.
  document.addEventListener('visibilitychange', () => { if (!document.hidden) { shortSince = Date.now(); shortNudged = false; } });
  function shortsRepair() {
    const id = shortId();
    if (!id) { shortKey = ''; return; }
    if (id !== shortKey) { shortKey = id; shortSince = Date.now(); shortTouched = false; shortNudged = false; return; }
    if (shortTouched || document.hidden) return;
    const age = Date.now() - shortSince;
    if (age < 3500) return;
    const v = document.querySelector('ytd-reel-video-renderer[is-active] video') || document.querySelector('#shorts-player video');
    if (v && v.closest('.ad-showing')) return;
    const stuck = !v || (v.currentTime < 0.05 && (v.paused || v.readyState < 2));
    if (!stuck) { shortTouched = true; return; } // it's playing: leave it alone from now on
    if (!shortNudged) {
      shortNudged = true;
      if (v) v.play().catch(() => {});
      return;
    }
    if (age < 8000) return;
    const key = '__oxideShortFix:' + id;
    try {
      if (sessionStorage.getItem(key)) { shortTouched = true; return; }
      sessionStorage.setItem(key, '1');
    } catch (e) { shortTouched = true; return; }
    location.reload();
  }
  setInterval(shortsRepair, 1000);

  setInterval(watchdog, 300);
  document.addEventListener('DOMContentLoaded', watchdog);
})();
