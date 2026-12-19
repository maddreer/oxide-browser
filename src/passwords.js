// Oxide password manager, in-page part. Runs in the top frame of http(s) pages before the page's scripts.
//  - Notices when a login form is submitted and asks the browser to offer saving it.
//  - When the page has a password box and logins are saved for this site, shows a small picker
//    on the login boxes. A password is only sent to the page after the user clicks an account.
(function () {
  if (window.top !== window || window.__oxidePw) return;
  if (!/^https?:$/.test(location.protocol) || location.hostname === 'oxide.localhost') return;
  window.__oxidePw = true;

  // Keep our own references so page scripts can't intercept them later.
  const ipc = window.ipc;
  const post = ipc && ipc.postMessage ? ipc.postMessage.bind(ipc) : null;
  if (!post) return;
  const stringify = JSON.stringify;
  const send = m => { try { post(stringify(m)); } catch (e) {} };
  const define = (name, fn) => Object.defineProperty(window, name, { value: fn, writable: false, configurable: false });

  const visible = el => !!(el && el.isConnected && el.offsetParent !== null && !el.disabled && el.type !== 'hidden');
  const passwordFields = root => [...(root || document).querySelectorAll('input[type=password]')].filter(visible);
  function usernameFieldFor(pw) {
    const scope = pw.form || document;
    const marked = scope.querySelector('input[autocomplete=username], input[autocomplete=email]');
    if (visible(marked)) return marked;
    const inputs = [...scope.querySelectorAll('input')].filter(visible);
    const before = inputs.slice(0, inputs.indexOf(pw)).filter(i => /^(text|email|tel|)$/.test(i.type));
    return before.pop() || null;
  }

  // ---------- Saving: watch for a login being submitted.
  let lastSent = '';
  function capture(scope) {
    const pw = passwordFields(scope).find(p => p.value);
    if (!pw) return;
    const user = usernameFieldFor(pw);
    const username = user ? user.value.trim() : '';
    const key = username + '\u0000' + pw.value;
    if (key === lastSent) return;
    lastSent = key;
    awaitingSettle = true;
    send({ t: 'pw_capture', username, password: pw.value });
  }
  // After a login is sent, tell Oxide once the password box has gone (the site signed in without a new page),
  // so it can offer to save. Oxide waits for that, or the next page, before showing anything.
  let awaitingSettle = false;
  document.addEventListener('submit', e => capture(e.target), true);
  document.addEventListener('click', e => {
    const btn = e.target && e.target.closest && e.target.closest('button, input[type=submit], [role=button]');
    if (btn) capture(btn.form || document);
  }, true);
  document.addEventListener('keydown', e => {
    if (e.key === 'Enter' && e.target && e.target.tagName === 'INPUT') capture(e.target.form || document);
  }, true);

  // ---------- Filling: the browser answers a query with the usernames saved for this site.
  let accounts = [];
  let token = null;
  let queried = false;
  define('__oxidePwAccounts', (list, t) => { accounts = list || []; token = t; attach(); });
  define('__oxidePwFill', (username, password) => {
    const pw = passwordFields()[0];
    if (!pw) return;
    const user = usernameFieldFor(pw);
    const set = (el, value) => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(el, value);
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
    };
    if (user && username) set(user, username);
    set(pw, password);
    hide();
  });

  // The picker lives in a closed shadow root so the page can't read or click it.
  let host = null, list = null;
  // The picker is only added once the page has fully loaded. Adding anything to a page while it's still starting
  // up makes many modern sites (React, Next.js…) throw their page away and rebuild it, which looked like a refresh.
  let pageReady = document.readyState === 'complete';
  window.addEventListener('load', () => setTimeout(() => { pageReady = true; }, 800));
  function ensurePicker() {
    if (host) { if (!host.isConnected) document.documentElement.appendChild(host); return; }
    host = document.createElement('oxide-password-picker');
    const root = host.attachShadow({ mode: 'closed' });
    root.innerHTML = `<style>
      .box { position: fixed; z-index: 2147483647; min-width: 220px; background: #202228; color: #e7e8ec;
        border: 1px solid #3a3d48; border-radius: 8px; box-shadow: 0 8px 24px rgba(0,0,0,.45);
        font: 13px "Segoe UI", system-ui, sans-serif; padding: 4px; }
      .head { color: #9a9ca6; font-size: 11px; padding: 4px 8px; }
      .item { padding: 7px 10px; border-radius: 6px; cursor: pointer; display: flex; gap: 8px; align-items: center; }
      .item:hover { background: #2f3340; }
      .key { opacity: .7; }
      .gen { flex-direction: column; align-items: flex-start; gap: 2px; }
      .gen .pw { font: 12px Consolas, monospace; color: #8ab4f8; letter-spacing: .02em; }
      .gen .note { color: #9a9ca6; font-size: 11px; }
    </style><div class="box" hidden><div class="head">Saved logins</div><div class="list"></div></div>`;
    // Strict sites block <style> tags (Content-Security-Policy); a constructed stylesheet still works there.
    { const st = root.querySelector('style'); if (st) { try { const sh = new CSSStyleSheet(); sh.replaceSync(st.textContent); root.adoptedStyleSheets = [sh]; st.remove(); } catch (e) {} } }
    list = root.querySelector('.box');
    list.addEventListener('mousedown', e => {
      e.preventDefault();
      if (!e.isTrusted) return;
      const gen = e.composedPath().find(n => n.dataset && n.dataset.gen !== undefined);
      if (gen) { useGenerated(); return; }
      const item = e.composedPath().find(n => n.dataset && n.dataset.user !== undefined);
      if (item) send({ t: 'pw_pick', username: item.dataset.user, token });
    });
    // On <html>, not inside <body>, which the page's own framework manages.
    document.documentElement.appendChild(host);
  }
  function show(field) {
    if (!accounts.length) return;
    if (!pageReady) {
      // Still loading (or only just loaded): offer the logins a moment later, if the box still has focus.
      const later = () => setTimeout(() => { if (document.activeElement === field) show(field); }, 900);
      if (document.readyState === 'complete') later();
      else window.addEventListener('load', later, { once: true });
      return;
    }
    ensurePicker();
    const r = field.getBoundingClientRect();
    list.style.left = Math.max(4, r.left) + 'px';
    list.style.top = (r.bottom + 4) + 'px';
    list.querySelector('.head').textContent = 'Saved logins';
    const items = list.querySelector('.list');
    items.textContent = '';
    for (const name of accounts) {
      const div = document.createElement('div');
      div.className = 'item';
      div.dataset.user = name;
      div.innerHTML = '<span class="key">🔑</span><span></span>';
      div.lastChild.textContent = name || '(no username)';
      items.appendChild(div);
    }
    list.hidden = false;
  }
  function hide() { if (list) list.hidden = true; }

  // ---------- Password generator: on sign-up and "new password" boxes, offer a strong password.
  const CHARS = { lower: 'abcdefghijkmnopqrstuvwxyz', upper: 'ABCDEFGHJKLMNPQRSTUVWXYZ', digit: '23456789', sym: '!@#$%^&*-_=+?' };
  function makePassword() {
    const all = CHARS.lower + CHARS.upper + CHARS.digit + CHARS.sym;
    const rand = n => { const a = new Uint32Array(1); crypto.getRandomValues(a); return a[0] % n; };
    const pick = set => set[rand(set.length)];
    const out = [pick(CHARS.lower), pick(CHARS.upper), pick(CHARS.digit), pick(CHARS.sym)];
    while (out.length < 18) out.push(pick(all));
    for (let i = out.length - 1; i > 0; i--) { const j = rand(i + 1); [out[i], out[j]] = [out[j], out[i]]; }
    return out.join('');
  }
  function isNewPassword(pw) {
    const ac = (pw.getAttribute('autocomplete') || '').toLowerCase();
    if (ac.includes('new-password')) return true;
    if (ac.includes('current-password')) return false;
    const scope = pw.form || document;
    const attrs = [pw.name, pw.id, pw.getAttribute('placeholder'), pw.getAttribute('aria-label')].filter(Boolean).join(' ').toLowerCase();
    if (/new|confirm|repeat|retype|create|choose|regist|sign.?up/.test(attrs)) return true;
    if (passwordFields(scope).length >= 2) return true;
    const formText = ((pw.form && (pw.form.getAttribute('action') || '') + ' ' + pw.form.textContent) || '').toLowerCase().slice(0, 3000);
    return /sign.?up|register|create (an |your )?account|join now|get started/.test(formText);
  }
  let generated = '', genField = null;
  function showGenerator(field) {
    if (!pageReady) return;
    ensurePicker();
    genField = field;
    generated = generated || makePassword();
    const r = field.getBoundingClientRect();
    list.style.left = Math.max(4, r.left) + 'px';
    list.style.top = (r.bottom + 4) + 'px';
    list.querySelector('.head').textContent = 'Oxide password generator';
    const items = list.querySelector('.list');
    items.textContent = '';
    const div = document.createElement('div');
    div.className = 'item gen';
    div.dataset.gen = '';
    div.innerHTML = '<span>🔐 Use a strong password</span><span class="pw"></span><span class="note">Oxide saves it for this site, encrypted with your Windows account.</span>';
    div.querySelector('.pw').textContent = generated;
    items.appendChild(div);
    list.hidden = false;
  }
  function useGenerated() {
    if (!genField || !generated) return;
    const scope = genField.form || document;
    const all = passwordFields(scope);
    // Fill the new password and its "confirm" box; leave a "current password" box alone.
    const targets = all.filter(p => !/current-password/i.test(p.getAttribute('autocomplete') || '') && !/current|old/i.test((p.name || '') + ' ' + (p.id || '')));
    const set = (el, value) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, value);
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
    };
    (targets.length ? targets : [genField]).forEach(p => set(p, generated));
    const user = usernameFieldFor(genField);
    lastSent = (user ? user.value.trim() : '') + '\u0000' + generated; // already saved: no "save password?" bar for it
    send({ t: 'pw_generated', username: user ? user.value.trim() : '', password: generated });
    hide();
  }
  document.addEventListener('focusin', e => {
    const el = e.target;
    if (!el || el.tagName !== 'INPUT' || el.type !== 'password' || el.value) return;
    if (isNewPassword(el)) setTimeout(() => { if (document.activeElement === el && !el.value) showGenerator(el); }, 60);
  }, true);
  document.addEventListener('focusout', e => {
    if (e.target !== genField) return;
    setTimeout(() => { if (document.activeElement !== genField && list && list.querySelector('.gen')) hide(); }, 150);
  }, true);

  const attached = new WeakSet();
  function attach() {
    for (const pw of passwordFields()) {
      for (const field of [pw, usernameFieldFor(pw)]) {
        if (!field || attached.has(field)) continue;
        attached.add(field);
        field.addEventListener('focus', () => show(field));
        field.addEventListener('blur', () => setTimeout(hide, 150));
        if (document.activeElement === field) show(field);
      }
    }
  }

  function look() {
    if (awaitingSettle && !passwordFields().some(p => p.value)) { awaitingSettle = false; send({ t: 'pw_settled' }); }
    if (!passwordFields().length) return;
    if (!queried) { queried = true; send({ t: 'pw_query' }); }
    else attach();
  }
  let pending = false;
  const schedule = () => { if (!pending) { pending = true; setTimeout(() => { pending = false; look(); }, 500); } };
  document.addEventListener('DOMContentLoaded', () => {
    look();
    new MutationObserver(schedule).observe(document.documentElement, { childList: true, subtree: true });
  });
  window.addEventListener('scroll', hide, true);
})();
