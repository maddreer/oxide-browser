// Oxide reader mode: shows the page's article on its own, without menus, ads and clutter.
// Run by the reader button; running it again closes reader mode.
(function () {
  const OPEN = '__oxideReaderHost';
  const existing = document.getElementById(OPEN);
  if (existing) { window.__oxideReaderClose && window.__oxideReaderClose(); return; }

  // ---------- Find the article: the block holding the most paragraph text.
  const JUNK = /(^|[-_ ])(ads?|advert\w*|promo\w*|share|sharing|social|related|recommend\w*|comments?|newsletter|sidebar|subscribe|popup|banner|cookie\w*|outbrain|taboola|sponsor\w*|nav|menu|footer|breadcrumb\w*)([-_ ]|$)/i;
  const textLen = el => (el.textContent || '').replace(/\s+/g, ' ').trim().length;
  function pickRoot() {
    const scores = new Map();
    for (const p of document.querySelectorAll('p, pre, blockquote')) {
      const len = textLen(p);
      if (len < 60) continue;
      const parent = p.parentElement, grand = parent && parent.parentElement;
      if (parent) scores.set(parent, (scores.get(parent) || 0) + len);
      if (grand) scores.set(grand, (scores.get(grand) || 0) + len / 2);
    }
    let best = null, bestScore = 0;
    for (const [el, sc] of scores) {
      const label = (el.className && el.className.baseVal === undefined ? el.className : '') + ' ' + el.id;
      const s = JUNK.test(label) ? sc * 0.3 : sc;
      if (s > bestScore) { best = el; bestScore = s; }
    }
    const art = document.querySelector('article');
    if (art && textLen(art) > bestScore * 0.8 && textLen(art) > 500) return art;
    return best;
  }
  const root = pickRoot();
  function toast(msg) {
    const t = document.createElement('div');
    t.textContent = msg;
    t.style.cssText = 'position:fixed;left:50%;top:18px;transform:translateX(-50%);z-index:2147483647;background:#202228;color:#e7e8ec;' +
      'border:1px solid #3a3d48;border-radius:10px;padding:10px 16px;font:13px "Segoe UI",system-ui,sans-serif;box-shadow:0 8px 24px rgba(0,0,0,.45)';
    document.documentElement.appendChild(t);
    setTimeout(() => t.remove(), 2600);
  }
  if (!root || textLen(root) < 400) { toast("Reader mode: this page doesn't look like an article."); return; }

  // ---------- A clean copy of it.
  const copy = root.cloneNode(true);
  copy.querySelectorAll('script, style, noscript, iframe, form, button, input, select, textarea, nav, aside, footer, svg, canvas, video, audio, [aria-hidden="true"], [hidden]')
    .forEach(n => n.remove());
  // Wiki boxes and edit links (Wikipedia and wikis like it): fact tables, navigation tables, notices.
  copy.querySelectorAll('.infobox, .navbox, .vertical-navbox, .ambox, .ombox, .sidebar, .metadata, .mw-editsection, .hatnote, .reflist, .mw-references-wrap, .noprint, .shortdescription, .toc, #toc, .portalbox')
    .forEach(n => n.remove());
  copy.querySelectorAll('*').forEach(n => {
    const label = (typeof n.className === 'string' ? n.className : '') + ' ' + (n.id || '');
    if (n.tagName !== 'IMG' && n.tagName !== 'FIGURE' && JUNK.test(label) && textLen(n) < 600) { n.remove(); return; }
    if (n.tagName === 'IMG') {
      const src = n.getAttribute('data-src') || n.getAttribute('data-lazy-src') || n.currentSrc || n.src;
      if (!src || src.startsWith('data:image/gif')) { n.remove(); return; }
      n.setAttribute('src', new URL(src, location.href).href);
      n.removeAttribute('srcset'); n.removeAttribute('width'); n.removeAttribute('height'); n.removeAttribute('loading');
    }
    if (n.tagName === 'A' && n.getAttribute('href')) n.setAttribute('href', new URL(n.getAttribute('href'), location.href).href);
    for (const a of [...n.attributes]) if (!['src', 'href', 'alt', 'title', 'colspan', 'rowspan'].includes(a.name)) n.removeAttribute(a.name);
  });
  // Drop empty leftovers.
  copy.querySelectorAll('div, span, section').forEach(n => { if (!textLen(n) && !n.querySelector('img')) n.remove(); });

  const meta = name => { const m = document.querySelector(`meta[name="${name}"], meta[property="${name}"]`); return m ? m.content : ''; };
  const h1 = root.querySelector('h1') || document.querySelector('h1');
  const title = (h1 && textLen(h1) > 5 ? h1.textContent : meta('og:title') || document.title).trim();
  copy.querySelectorAll('h1').forEach(n => { if (n.textContent.trim() === title) n.remove(); });
  const site = meta('og:site_name') || location.hostname.replace(/^www\./, '');
  const author = meta('author') || meta('article:author');
  const words = (copy.textContent || '').split(/\s+/).filter(Boolean).length;
  const minutes = Math.max(1, Math.round(words / 230));

  // ---------- Show it over the page.
  const host = document.createElement('div');
  host.id = OPEN;
  host.style.cssText = 'position:fixed;inset:0;z-index:2147483646;';
  const shadow = host.attachShadow({ mode: 'closed' });
  let size = Number(localStorage.getItem('__oxideReaderSize')) || 19;
  let theme = localStorage.getItem('__oxideReaderTheme') || 'dark';
  shadow.innerHTML = `<style>
    :host { all: initial; }
    .wrap { position: absolute; inset: 0; overflow-y: auto; animation: fade .3s ease; }
    .wrap.dark { background: #16171b; color: #dcdde3; --dim: #9a9ca6; --link: #8fb0ff; --bar: rgba(22,23,27,.92); --line: #2c2e36; }
    .wrap.sepia { background: #f4ecd8; color: #4b3b26; --dim: #8a7556; --link: #9b4f17; --bar: rgba(244,236,216,.92); --line: #e0d3b5; }
    .wrap.light { background: #ffffff; color: #1d1e22; --dim: #6b6e78; --link: #2457d6; --bar: rgba(255,255,255,.92); --line: #e4e5ea; }
    @keyframes fade { from { opacity: 0; } to { opacity: 1; } }
    .bar { position: sticky; top: 0; display: flex; gap: 6px; align-items: center; justify-content: flex-end; padding: 10px 16px;
      background: var(--bar); backdrop-filter: blur(8px); border-bottom: 1px solid var(--line); font: 13px "Segoe UI", system-ui, sans-serif; z-index: 2; }
    .bar .label { margin-right: auto; color: var(--dim); }
    .bar button { font: inherit; color: inherit; background: none; border: 1px solid var(--line); border-radius: 8px; padding: 5px 11px; cursor: pointer;
      transition: background .15s, transform .15s; }
    .bar button:hover { background: rgba(127,127,127,.15); }
    .bar button:active { transform: scale(.94); }
    .bar button.on { border-color: var(--link); }
    article { max-width: 700px; margin: 0 auto; padding: 36px 24px 120px; font-family: Georgia, "Iowan Old Style", "Palatino Linotype", serif;
      line-height: 1.7; animation: rise .45s cubic-bezier(.2,.9,.3,1); }
    @keyframes rise { from { opacity: 0; transform: translateY(14px); } to { opacity: 1; transform: none; } }
    .site { font: 600 13px "Segoe UI", system-ui, sans-serif; color: var(--dim); text-transform: uppercase; letter-spacing: .06em; }
    h1.title { font-size: 2em; line-height: 1.2; margin: 10px 0 8px; }
    .by { font: 13px "Segoe UI", system-ui, sans-serif; color: var(--dim); margin-bottom: 28px; }
    article img { max-width: 100%; height: auto; border-radius: 8px; display: block; margin: 18px auto; }
    article figure { margin: 18px 0; } article figcaption { font-size: .8em; color: var(--dim); text-align: center; }
    article a { color: var(--link); }
    article h2, article h3 { line-height: 1.3; margin-top: 1.6em; }
    article pre, article code { font-family: Consolas, monospace; font-size: .85em; background: rgba(127,127,127,.12); border-radius: 6px; }
    article pre { padding: 12px; overflow-x: auto; }
    article blockquote { margin: 1em 0; padding-left: 16px; border-left: 3px solid var(--line); color: var(--dim); }
    article table { border-collapse: collapse; } article td, article th { border: 1px solid var(--line); padding: 4px 8px; }
  </style>
  <div class="wrap ${theme}"><div class="bar"><span class="label">Reader mode · ${minutes} min read</span>
    <button data-a="smaller" title="Smaller text">A−</button><button data-a="bigger" title="Bigger text">A+</button>
    <button data-a="dark">Dark</button><button data-a="sepia">Sepia</button><button data-a="light">Light</button>
    <button data-a="close" title="Close reader mode (Esc)">✕ Close</button></div>
  <article><div class="site"></div><h1 class="title"></h1><div class="by"></div><div class="body"></div></article></div>`;
  { const st = shadow.querySelector('style'); if (st) { try { const sh = new CSSStyleSheet(); sh.replaceSync(st.textContent); shadow.adoptedStyleSheets = [sh]; st.remove(); } catch (e) {} } }
  const wrap = shadow.querySelector('.wrap');
  const art = shadow.querySelector('article');
  shadow.querySelector('.site').textContent = site;
  shadow.querySelector('.title').textContent = title;
  shadow.querySelector('.by').textContent = [author, `${words.toLocaleString()} words`].filter(Boolean).join(' · ');
  shadow.querySelector('.body').appendChild(copy);
  const apply = () => {
    art.style.fontSize = size + 'px';
    wrap.className = 'wrap ' + theme;
    shadow.querySelectorAll('[data-a=dark],[data-a=sepia],[data-a=light]').forEach(b => b.classList.toggle('on', b.dataset.a === theme));
    try { localStorage.setItem('__oxideReaderSize', size); localStorage.setItem('__oxideReaderTheme', theme); } catch (e) {}
  };
  apply();
  const oldOverflow = document.documentElement.style.overflow;
  document.documentElement.style.overflow = 'hidden';
  const onKey = e => { if (e.key === 'Escape') close(); };
  function close() {
    wrap.style.transition = 'opacity .2s'; wrap.style.opacity = '0';
    setTimeout(() => { host.remove(); document.documentElement.style.overflow = oldOverflow; }, 200);
    window.removeEventListener('keydown', onKey, true);
  }
  try { Object.defineProperty(window, '__oxideReaderClose', { value: close, configurable: true, writable: true }); } catch (e) {}
  shadow.querySelector('.bar').addEventListener('click', e => {
    const a = e.target.dataset && e.target.dataset.a;
    if (a === 'close') close();
    else if (a === 'smaller') { size = Math.max(14, size - 1); apply(); }
    else if (a === 'bigger') { size = Math.min(30, size + 1); apply(); }
    else if (a) { theme = a; apply(); }
  });
  window.addEventListener('keydown', onKey, true);
  document.documentElement.appendChild(host);
})();
