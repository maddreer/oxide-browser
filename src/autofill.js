// Oxide autofill, in-page part: addresses and payment cards. Runs in the top frame of http(s) pages.
//  - When an address or checkout box gets focus, offers the saved addresses or cards in a small picker.
//  - A card's number only reaches the page after the user clicks the card (and only on https pages).
(function () {
  if (window.top !== window || window.__oxideAfOn) return;
  if (!/^https?:$/.test(location.protocol) || location.hostname === 'oxide.localhost') return;
  Object.defineProperty(window, '__oxideAfOn', { value: true });

  const ipc = window.ipc;
  const post = ipc && ipc.postMessage ? ipc.postMessage.bind(ipc) : null;
  if (!post) return;
  const stringify = JSON.stringify;
  const send = m => { try { post(stringify(m)); } catch (e) {} };
  const define = (name, fn) => Object.defineProperty(window, name, { value: fn, writable: false, configurable: false });
  const visible = el => !!(el && el.isConnected && el.offsetParent !== null && !el.disabled && el.type !== 'hidden');

  // ---------- What kind of box is this?
  const AC = {
    'name': 'name', 'given-name': 'given', 'family-name': 'family', 'organization': 'org',
    'street-address': 'street', 'address-line1': 'street', 'address-line2': 'street2', 'address-level2': 'city',
    'address-level1': 'state', 'postal-code': 'zip', 'country': 'country', 'country-name': 'country',
    'tel': 'phone', 'tel-national': 'phone', 'email': 'email',
    'cc-name': 'ccname', 'cc-number': 'ccnumber', 'cc-exp': 'ccexp', 'cc-exp-month': 'ccmonth', 'cc-exp-year': 'ccyear',
    'cc-csc': 'csc', 'username': 'skip', 'current-password': 'skip', 'new-password': 'skip', 'one-time-code': 'skip',
  };
  const RULES = [
    ['csc', /cvc|cvv|csc|security.?code|card.?code/],
    ['ccnumber', /card.?num|cc.?num|cardnumber|ccnumber|credit.?card(?!.*name)|card.?no\b|\bpan\b/],
    ['ccname', /name.?on.?card|card.?holder|cardholder|cc.?name|card.?name/],
    ['ccexp', /exp(iry|iration)?.?date|cc.?exp(?!.*(month|year))|mm.?\/.?yy/],
    ['ccmonth', /exp.*mon|cc.?mon|card.?mon/],
    ['ccyear', /exp.*y(ea)?r|cc.?y(ea)?r|card.?y(ea)?r/],
    ['skip', /user.?name|login|password|search|coupon|promo|captcha/],
    ['email', /e.?mail/],
    ['phone', /phone|mobile|\btel\b|telephone/],
    ['zip', /zip|postal|post.?code|postcode/],
    ['city', /city|town|locality|suburb/],
    ['state', /state|province|region|county/],
    ['country', /country/],
    ['street2', /address.?(line)?.?2|addr.?2|apartment|\bapt\b|suite|unit|address2/],
    ['street', /address|street|addr/],
    ['org', /company|organi[sz]ation|business/],
    ['name', /full.?name|your.?name/],
    ['given', /first.?name|given.?name|\bfname\b|forename/],
    ['family', /last.?name|surname|family.?name|\blname\b/],
    ['name', /^name$|\bname\b/],
  ];
  function labelText(el) {
    let t = '';
    if (el.id) { const l = document.querySelector(`label[for="${CSS.escape(el.id)}"]`); if (l) t += ' ' + l.textContent; }
    const wrap = el.closest('label'); if (wrap) t += ' ' + wrap.textContent;
    return t;
  }
  function kind(el) {
    if (!el || !(el.tagName === 'INPUT' || el.tagName === 'SELECT')) return null;
    if (el.tagName === 'INPUT' && !/^(text|email|tel|number|search|)$/.test(el.type)) return null;
    const ac = (el.getAttribute('autocomplete') || '').toLowerCase().trim().split(/\s+/).pop();
    if (AC[ac]) return AC[ac] === 'skip' || AC[ac] === 'csc' ? null : AC[ac];
    if (el.type === 'email') return 'email';
    if (el.type === 'tel') return 'phone';
    const text = [el.name, el.id, el.getAttribute('placeholder'), el.getAttribute('aria-label'), labelText(el)]
      .filter(Boolean).join(' ').toLowerCase().replace(/[_\-]+/g, ' ');
    for (const [k, re] of RULES) if (re.test(text)) return k === 'skip' || k === 'csc' ? null : k;
    return null;
  }
  const isCard = k => k && k.startsWith('cc');
  function fieldsIn(scope) {
    const out = [];
    for (const el of scope.querySelectorAll('input, select')) {
      if (!visible(el)) continue;
      const k = kind(el);
      if (k) out.push([el, k]);
    }
    return out;
  }
  const scopeOf = el => el.form || el.closest('form, [role=form], fieldset, section, main') || document;

  // ---------- Saved data, from the browser.
  let addresses = [], cards = [], token = null, asked = false;
  let pendingField = null;
  define('__oxideAf', (a, c, t) => {
    addresses = a || []; cards = c || []; token = t;
    if (pendingField && document.activeElement === pendingField) show(pendingField);
    pendingField = null;
  });

  // ---------- Filling.
  function setValue(el, value) {
    if (value === undefined || value === null || value === '') return;
    if (el.tagName === 'SELECT') {
      const v = String(value).toLowerCase();
      const opts = [...el.options];
      const hit = opts.find(o => o.value.toLowerCase() === v || o.text.trim().toLowerCase() === v)
        || opts.find(o => o.text.trim().toLowerCase().startsWith(v) || (v.length > 2 && o.value.toLowerCase().startsWith(v)))
        || (v === 'united states' || v === 'usa' || v === 'us' ? opts.find(o => /^(us|usa|united states)/i.test(o.value) || /^united states/i.test(o.text.trim())) : null);
      if (!hit) return;
      el.value = hit.value;
    } else {
      const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, String(value));
    }
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  }
  function fillAddress(a, scope) {
    const parts = (a.name || '').trim().split(/\s+/);
    const values = {
      name: a.name, given: parts.length > 1 ? parts.slice(0, -1).join(' ') : a.name, family: parts.length > 1 ? parts[parts.length - 1] : '',
      org: a.org, street: a.street, street2: a.street2, city: a.city, state: a.state, zip: a.zip, country: a.country,
      phone: a.phone, email: a.email,
    };
    for (const [el, k] of fieldsIn(scope)) if (!isCard(k) && values[k]) setValue(el, values[k]);
  }
  let cardScope = null;
  define('__oxideAfCard', c => {
    const scope = cardScope || document;
    const mm = c.expMonth || '', yyyy = c.expYear || '', yy = yyyy.slice(-2);
    for (const [el, k] of fieldsIn(scope)) {
      if (k === 'ccnumber') setValue(el, c.number);
      else if (k === 'ccname') setValue(el, c.name);
      else if (k === 'ccexp' && mm) setValue(el, (el.maxLength > 0 && el.maxLength <= 4) ? mm + yy : mm + '/' + yy);
      else if (k === 'ccmonth' && mm) {
        setValue(el, mm);
        if (el.tagName === 'SELECT' && el.value !== mm) setValue(el, String(Number(mm)));
      } else if (k === 'ccyear' && yyyy) {
        if (el.tagName === 'SELECT') { setValue(el, yyyy); if (el.value !== yyyy) setValue(el, yy); }
        else setValue(el, (el.maxLength === 2) ? yy : yyyy);
      }
    }
    hide();
  });

  // ---------- The picker, in a closed shadow root so the page can't read or click it.
  let host = null, box = null, current = null;
  let pageReady = document.readyState === 'complete';
  window.addEventListener('load', () => setTimeout(() => { pageReady = true; }, 800));
  function ensurePicker() {
    if (host) { if (!host.isConnected) document.documentElement.appendChild(host); return; }
    host = document.createElement('oxide-autofill-picker');
    const root = host.attachShadow({ mode: 'closed' });
    root.innerHTML = `<style>
      .box { position: fixed; z-index: 2147483647; min-width: 260px; max-width: 380px; background: #202228; color: #e7e8ec;
        border: 1px solid #3a3d48; border-radius: 10px; box-shadow: 0 10px 28px rgba(0,0,0,.5);
        font: 13px "Segoe UI", system-ui, sans-serif; padding: 4px; animation: in .16s cubic-bezier(.2,.9,.3,1); }
      @keyframes in { from { opacity: 0; transform: translateY(-4px); } to { opacity: 1; transform: none; } }
      .head { color: #9a9ca6; font-size: 11px; padding: 5px 9px; display: flex; justify-content: space-between; }
      .item { padding: 7px 10px; border-radius: 7px; cursor: pointer; display: flex; gap: 10px; align-items: center; }
      .item:hover { background: #2f3340; }
      .ic { width: 22px; text-align: center; opacity: .8; }
      .t { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
      .s { color: #9a9ca6; font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
      .g { min-width: 0; flex: 1; }
    </style><div class="box" hidden><div class="head"><span class="h"></span><span>Oxide</span></div><div class="list"></div></div>`;
    // Strict sites block <style> tags (Content-Security-Policy); a constructed stylesheet still works there.
    { const st = root.querySelector('style'); if (st) { try { const sh = new CSSStyleSheet(); sh.replaceSync(st.textContent); root.adoptedStyleSheets = [sh]; st.remove(); } catch (e) {} } }
    box = root.querySelector('.box');
    box.addEventListener('mousedown', e => {
      e.preventDefault();
      if (!e.isTrusted) return;
      const item = e.composedPath().find(n => n.dataset && n.dataset.i !== undefined);
      if (!item || !current) return;
      const i = Number(item.dataset.i);
      if (item.dataset.kind === 'card') { cardScope = scopeOf(current); send({ t: 'af_card', id: cards[i].id, token }); }
      else { fillAddress(addresses[i], scopeOf(current)); hide(); }
    });
    document.documentElement.appendChild(host);
  }
  function show(field) {
    const k = kind(field);
    if (!k) return;
    const card = isCard(k);
    const list = card ? cards : addresses;
    if (!list.length) return;
    // An address picker only on real address forms (a few address boxes together), not on any "name" box.
    if (!card && !field.getAttribute('autocomplete') && fieldsIn(scopeOf(field)).filter(([, k2]) => !isCard(k2)).length < 3) return;
    if (!pageReady) {
      const later = () => setTimeout(() => { if (document.activeElement === field) show(field); }, 900);
      if (document.readyState === 'complete') later(); else window.addEventListener('load', later, { once: true });
      return;
    }
    ensurePicker();
    current = field;
    const r = field.getBoundingClientRect();
    box.style.left = Math.max(4, Math.min(r.left, innerWidth - 270)) + 'px';
    box.style.top = (r.bottom + 4) + 'px';
    box.querySelector('.h').textContent = card ? 'Saved cards' : 'Saved addresses';
    const items = box.querySelector('.list');
    items.textContent = '';
    list.forEach((x, i) => {
      const div = document.createElement('div');
      div.className = 'item';
      div.dataset.i = i;
      div.dataset.kind = card ? 'card' : 'address';
      div.innerHTML = '<span class="ic"></span><div class="g"><div class="t"></div><div class="s"></div></div>';
      div.querySelector('.ic').textContent = card ? '💳' : '📍';
      if (card) {
        div.querySelector('.t').textContent = `${x.brand} •••• ${x.last4}` + (x.nickname ? ` (${x.nickname})` : '');
        div.querySelector('.s').textContent = [x.name, x.expMonth ? `expires ${x.expMonth}/${String(x.expYear).slice(-2)}` : ''].filter(Boolean).join(' · ');
      } else {
        div.querySelector('.t').textContent = x.name || x.email || 'Address';
        div.querySelector('.s').textContent = [x.street, x.city, x.state].filter(Boolean).join(', ');
      }
      items.appendChild(div);
    });
    box.hidden = false;
  }
  function hide() { if (box) box.hidden = true; current = null; }

  document.addEventListener('focusin', e => {
    const el = e.target;
    const k = kind(el);
    if (!k) return;
    if (!asked) { asked = true; pendingField = el; send({ t: 'af_query' }); return; }
    if (token === null) { pendingField = el; return; }
    show(el);
  }, true);
  // Leaving a box hides the picker, unless focus moved to the box it's now showing for.
  document.addEventListener('focusout', () => setTimeout(() => {
    if (box && !box.matches(':hover') && !(current && document.activeElement === current)) hide();
  }, 150), true);
  window.addEventListener('scroll', hide, true);
  window.addEventListener('keydown', e => { if (e.key === 'Escape') hide(); }, true);
})();
