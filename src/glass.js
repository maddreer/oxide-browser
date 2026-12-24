// Oxide Browser's Glass mode: the white on web pages turns into clear glass, so the desktop shows through.
// It also does Oxide's dark mode for every site: light sites without a dark theme of their own get their white
// turned dark grey and their dark text turned light (darkAll).
//
// Oxide's window and the page's background are already see-through when Glass is on; this script does the
// rest. Near-white backgrounds the page paints itself (the page, cards, boxes, menus) are made see-through,
// and dark text sitting on glass is made light with a soft shadow (or, if you prefer, kept dark with a white
// glow) so it stays readable over your wallpaper. Pictures, videos and coloured parts are left alone.
//
// Settings come from window.__oxideGlassCfg = {mode: "off" | "clear" | "frosted", clear: 0..100,
// text: "light" | "glow", dark: also turn near-black backgrounds (dark-mode sites) into glass}, and can be
// changed on the fly with window.__oxideGlass({...}).
(function () {
  if (window.__oxideGlassInit) return;
  window.__oxideGlassInit = true;
  if (location.hostname === 'oxide.localhost' || location.protocol === 'oxide:') return;

  let cfg = Object.assign({ mode: 'off', clear: 100, text: 'light', dark: true, darkAll: false }, window.__oxideGlassCfg || {});
  const on = () => cfg.mode === 'clear' || cfg.mode === 'frosted';

  // ---- The page itself ----
  const sheet = new CSSStyleSheet();
  // Is this a dark site (dark mode)? Then its black turns into glass and white stays (white buttons on dark
  // sites are things to click); on a light site it's the other way round. Worked out once the page has styles.
  let pageDark = null;
  // What this page gets: "glass", "dark" (dark mode on a light site, Glass off) or nothing.
  const active = () => pageDark === null ? null
    : on() && (!pageDark || cfg.dark) ? 'glass'
    : cfg.darkAll && !pageDark ? 'dark' : null;
  const wanted = () => active() !== null;
  function writeSheet() {
    const a = active();
    if (!a) { sheet.replaceSync(''); return; }
    if (a === 'dark') {
      sheet.replaceSync('html,body{background-color:#1c1d22!important;color-scheme:dark}'
        + '[data-oxgt]{color:#e3e5ea!important}a[data-oxgt],[data-oxgt] a{color:#8ab4f8!important}');
      return;
    }
    let t = 'html,body{background-color:transparent!important}';
    if (cfg.text === 'glow') {
      t += '[data-oxgt]{text-shadow:0 0 1px #fff,0 0 2px #fff,0 0 4px rgba(255,255,255,.95),0 0 9px rgba(255,255,255,.85),0 0 16px rgba(255,255,255,.6)!important}';
    } else {
      t += '[data-oxgt]{color:#f3f4f7!important;text-shadow:0 1px 2px rgba(0,0,0,.9),0 0 8px rgba(0,0,0,.55)!important}'
        + 'a[data-oxgt],[data-oxgt] a{color:#9ecbff!important}';
    }
    sheet.replaceSync(t);
  }
  writeSheet();
  const adopt = () => {
    if (!document.adoptedStyleSheets.includes(sheet)) document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  };
  adopt();

  // ---- Colours ----
  const parse = s => {
    const m = /rgba?\(([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:[,\s/]+([\d.]+%?))?/.exec(s || '');
    if (!m) return null;
    let a = m[4] === undefined ? 1 : m[4].endsWith('%') ? parseFloat(m[4]) / 100 : parseFloat(m[4]);
    return { r: +m[1], g: +m[2], b: +m[3], a };
  };
  const lum = c => (0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b) / 255;
  const nearWhite = c => c && c.a > 0.05 && Math.min(c.r, c.g, c.b) >= 225;
  // Dark-mode backgrounds (YouTube, Discord, Reddit dark…): near-black and dark grey.
  const nearBlack = c => c && c.a > 0.05 && Math.max(c.r, c.g, c.b) <= 48;

  // How much of the white is left: clear 100 -> none, clear 0 -> all of it.
  const keep = () => Math.max(0, Math.min(1, 1 - cfg.clear / 100));
  // Dark mode: a near-white turns into a dark grey (lighter greys get a little lighter dark grey, so boxes on a
  // page still stand apart), keeping a hint of its tint.
  const darkOf = c => {
    const m = Math.min(c.r, c.g, c.b), v = 28 + (255 - m) * 0.8;
    const t = x => Math.round(Math.min(255, v + (x - m) * 0.25));
    return `rgba(${t(c.r)},${t(c.g)},${t(c.b)},${c.a})`;
  };
  const paint = (r, g, b, a) => active() === 'dark' ? darkOf({ r, g, b, a }) : `rgba(${r},${g},${b},${(a * keep()).toFixed(3)})`;

  function glassify(el, cs) {
    if (el.dataset.oxg) return true;
    const bg = parse(cs.backgroundColor);
    if (!wanted()) return false;
    const dark = pageDark;
    if (!(dark ? nearBlack(bg) : nearWhite(bg)) || cs.backgroundImage !== 'none') return false;
    if (el.tagName === 'IMG' || el.tagName === 'VIDEO' || el.tagName === 'CANVAS' || el.tagName === 'IFRAME') return false;
    // Video players keep their black, so videos still look right.
    if (dark && el.querySelector(':scope > video, :scope > * > video, :scope > * > * > video')) return false;
    el.dataset.oxg = `${bg.r},${bg.g},${bg.b},${bg.a}`;
    el.dataset.oxgi = el.style.getPropertyValue('background-color') + '|' + el.style.getPropertyPriority('background-color');
    el.style.setProperty('background-color', paint(bg.r, bg.g, bg.b, bg.a), 'important');
    return true;
  }

  // Is this element's text drawn straight onto glass (no solid background between it and the glass)?
  function onGlass(el) {
    for (let n = el; n && n.nodeType === 1; n = n.parentElement) {
      if (n.dataset.oxg || n === document.body || n === document.documentElement) return true;
      const c = parse(getComputedStyle(n).backgroundColor);
      if (c && c.a > 0.35) return false;
      if (getComputedStyle(n).backgroundImage !== 'none') return false;
    }
    return true;
  }

  const hasOwnText = el => {
    for (const n of el.childNodes) if (n.nodeType === 3 && n.nodeValue.trim()) return true;
    return false;
  };

  function textPass(el, cs) {
    if (!wanted() || el.dataset.oxgt !== undefined || !hasOwnText(el)) return;
    const c = parse(cs.color);
    if (!c || lum(c) > 0.5) return; // already light text: leave it
    if (onGlass(el)) el.dataset.oxgt = '';
  }

  // ---- Walking the page (in small slices so big pages don't stutter) ----
  let queue = [];
  let scheduled = false;
  function enqueue(root) {
    if (!root || root.nodeType !== 1) return;
    queue.push(root);
    if (!scheduled) { scheduled = true; (window.requestIdleCallback || setTimeout)(work, { timeout: 300 }); }
  }
  function work() {
    scheduled = false;
    const end = performance.now() + 12;
    const pending = [];
    while (queue.length && performance.now() < end) {
      const root = queue.shift();
      const all = [root, ...root.getElementsByTagName('*')];
      for (const el of all) {
        const cs = getComputedStyle(el);
        glassify(el, cs);
        pending.push([el, cs]);
      }
    }
    for (const [el, cs] of pending) textPass(el, cs);
    if (queue.length) { scheduled = true; (window.requestIdleCallback || setTimeout)(work, { timeout: 300 }); }
  }

  // A dark site: its page background (or, failing that, its colour scheme) is dark.
  function detectDark() {
    for (const el of [document.body, document.documentElement]) {
      if (!el) continue;
      const c = parse(getComputedStyle(el).backgroundColor);
      if (c && c.a > 0.5) return lum(c) < 0.35;
    }
    return matchMedia('(prefers-color-scheme: dark)').matches && /dark/.test(getComputedStyle(document.documentElement).colorScheme || '');
  }
  function start() {
    pageDark = detectDark();
    writeSheet();
    adopt();
    enqueue(document.documentElement);
    new MutationObserver(list => {
      for (const m of list) for (const n of m.addedNodes) if (n.nodeType === 1) enqueue(n);
    }).observe(document.documentElement, { childList: true, subtree: true });
    // Pages that swap their styles after loading (dark mode, themes): look again a little later.
    setTimeout(() => enqueue(document.documentElement), 1500);
  }
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, { once: true });
  else start();

  // ---- Live changes from Settings ----
  // Put every background and text colour back as the page had it.
  function restoreAll() {
    for (const el of document.querySelectorAll('[data-oxg]')) {
      const [v, prio] = (el.dataset.oxgi || '|').split('|');
      if (v) el.style.setProperty('background-color', v, prio); else el.style.removeProperty('background-color');
      delete el.dataset.oxg; delete el.dataset.oxgi;
    }
    for (const el of document.querySelectorAll('[data-oxgt]')) delete el.dataset.oxgt;
  }
  window.__oxideGlass = c => {
    const before = active(), wasDark = cfg.dark;
    cfg = Object.assign(cfg, c || {});
    writeSheet();
    const now = active();
    if (!now) { restoreAll(); return; }
    if (now !== before || wasDark !== cfg.dark) { restoreAll(); enqueue(document.documentElement); return; }
    for (const el of document.querySelectorAll('[data-oxg]')) {
      const [r, g, b, a] = el.dataset.oxg.split(',').map(Number);
      el.style.setProperty('background-color', paint(r, g, b, a), 'important');
    }
  };
})();
