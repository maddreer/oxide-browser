// Injected into every page. Runs before the page's own scripts.
// It forwards browser keyboard shortcuts and asks for ad-hiding CSS. Only the top frame takes part.
(function () {
  if (window.top !== window || window.__rustBrowser) return;
  window.__rustBrowser = true;

  const send = msg => { try { window.ipc.postMessage(JSON.stringify(msg)); } catch (e) {} };

  // Tell Oxide once that the user has clicked or typed in a page (it ignores tabs that extensions try to open
  // by themselves right after launch, before the user has done anything).
  let told = false;
  const acted = e => { if (!told && e.isTrusted) { told = true; send({ t: 'input' }); } };
  window.addEventListener('pointerdown', acted, true);
  window.addEventListener('keydown', acted, true);

  // Chrome's keyboard shortcuts while a web page has keyboard focus (same list as the toolbar).
  function shortcut(e) {
    const k = (e.key || '').toLowerCase(), c = e.ctrlKey && !e.altKey, cs = c && e.shiftKey;
    if (cs && k === 't') return 'reopen';
    if (cs && k === 'n') return 'private';
    if (cs && k === 'b') return 'bbar';
    if (cs && k === 'delete') return 'clear';
    if (cs && k === 'a') return 'tabsearch';
    if (c && !e.shiftKey && k === 'k') return 'cmdbar';
    if (c && !e.shiftKey && k === 't') return 'newtab';
    if (c && !e.shiftKey && k === 'n') return 'newwindow';
    if (c && (k === 'w' || k === 'f4')) return 'close';
    if (c && k === 'l' || k === 'f6' || (e.altKey && k === 'd')) return 'focus';
    if (c && k === 'tab') return e.shiftKey ? 'prev' : 'next';
    if (c && k === 'pagedown') return 'next';
    if (c && k === 'pageup') return 'prev';
    if (c && k === 'd') return 'bookmark';
    if (c && (k === 'f' || k === 'g') || k === 'f3') return 'find';
    if (c && k === 'h') return 'history';
    if (c && k === 'j') return 'downloads';
    if (e.shiftKey && !c && k === 'escape') return 'taskmgr';
    if (c && /^[1-9]$/.test(k)) return 'tab' + k;
    if (k === 'f11') return 'fullscreen';
    if (k === 'f12' || (cs && k === 'i')) return 'devtools';
    return null;
  }
  window.addEventListener('keydown', e => {
    const action = shortcut(e);
    if (action) { e.preventDefault(); e.stopPropagation(); send({ t: 'key', k: action }); }
  }, true);

  // Element hiding (cosmetic ad blocking).
  if (!/^https?:$/.test(location.protocol) || location.hostname === 'oxide.localhost') return;

  let style = null;
  window.__rbAddCss = css => {
    if (!css) return;
    if (!style) {
      style = document.createElement('style');
      style.id = '__rb_hide';
      (document.head || document.documentElement).appendChild(style);
    }
    style.textContent += css;
  };

  send({ t: 'cosmetic', url: location.href });

  // Generic rules depend on which classes and ids are on the page, so report new ones as the page changes.
  const seenClasses = new Set(), seenIds = new Set();
  let pending = false;
  function collect() {
    pending = false;
    const classes = [], ids = [];
    for (const el of document.querySelectorAll('[class],[id]')) {
      if (el.id && !seenIds.has(el.id)) { seenIds.add(el.id); ids.push(el.id); }
      const cl = el.classList;
      for (let i = 0; i < cl.length; i++) {
        const c = cl[i];
        if (!seenClasses.has(c)) { seenClasses.add(c); classes.push(c); }
      }
    }
    if (classes.length || ids.length) send({ t: 'generic', classes, ids });
  }
  function schedule() { if (!pending) { pending = true; setTimeout(collect, 700); } }
  document.addEventListener('DOMContentLoaded', () => {
    collect();
    new MutationObserver(schedule).observe(document.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ['class', 'id'] });
  });
})();
