//! Built-in pages (oxide://newtab, oxide://bookmarks, oxide://history, oxide://extensions, oxide://settings).
//! They are served from http://oxide.localhost/ through a WebView2 custom protocol.

use serde_json::json;

use crate::storage::Store;

// WebView2 serves custom protocols from http://<name>.localhost/; other platforms use <name>://localhost/.
#[cfg(windows)]
pub const INTERNAL_PREFIX: &str = "http://oxide.localhost/";
#[cfg(windows)]
pub const HOME: &str = "http://oxide.localhost/newtab";
#[cfg(not(windows))]
pub const INTERNAL_PREFIX: &str = "oxide://localhost/";
#[cfg(not(windows))]
pub const HOME: &str = "oxide://localhost/newtab";

pub fn private_home() -> String {
    format!("{INTERNAL_PREFIX}private")
}

pub struct ExtensionInfo {
    /// Folder name inside the extensions folder (the store id for Web Store installs).
    pub folder: String,
    pub name: String,
    /// "Loaded", "Downloading…", "Installing…", "Removing…" or "Error: …"
    pub status: String,
    /// WebView2's id for the installed extension (empty until loaded).
    pub id: String,
    pub enabled: bool,
}

#[derive(Default)]
pub struct ImportStatus {
    pub running: bool,
    pub messages: Vec<String>,
}

pub struct FilterStatus {
    pub loading: bool,
    pub lists: Vec<String>,
    pub errors: Vec<String>,
}

/// What the address bar shows for a URL.
pub fn display_url(url: &str) -> String {
    match url.strip_prefix(INTERNAL_PREFIX) {
        Some("newtab") | Some("newtab/") | Some("private") | Some("private/") => String::new(),
        Some(rest) => format!("oxide://{}", rest.trim_end_matches('/')),
        None => url.to_string(),
    }
}

/// Turns what the user typed into a URL to load.
pub fn resolve_input(text: &str, search_url: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return HOME.into();
    }
    if let Some(rest) = text.strip_prefix("oxide://") {
        return format!("{INTERNAL_PREFIX}{rest}");
    }
    if text.contains("://") || text.starts_with("about:") || text.starts_with("file:") {
        return text.into();
    }
    let no_spaces = !text.contains(char::is_whitespace);
    if no_spaces && (text.starts_with("localhost") || text.starts_with("127.0.0.1")) {
        return format!("http://{text}");
    }
    if no_spaces && text.contains('.') && !text.starts_with('.') && !text.ends_with('.') {
        return format!("https://{text}");
    }
    let query: String = url::form_urlencoded::byte_serialize(text.as_bytes()).collect();
    search_url.replace("%s", &query)
}

pub struct PageContext<'a> {
    pub store: &'a Store,
    pub extensions: &'a [ExtensionInfo],
    pub extensions_dir: &'a str,
    pub filters: &'a FilterStatus,
    pub filters_dir: &'a str,
    pub import: &'a ImportStatus,
    pub vault: &'a crate::passwords::Vault,
    pub downloads: &'a [crate::storage::Download],
    pub themes: &'a [crate::themes::ThemeInfo],
    /// Theme CSS for the New Tab page (empty for Oxide's own look).
    pub ntp_css: &'a str,
    /// Oxide was set up with the installer (so Windows knows it as a browser).
    pub installed: bool,
    /// Network settings were changed and take effect after a restart.
    pub restart_needed: bool,
    pub update: &'a crate::updater::Status,
    pub autofill: &'a crate::autofill::Autofill,
    pub apps: &'a [crate::apps::SiteApp],
}

/// Returns (status, html) for a path like "/history".
pub fn render(path: &str, ctx: &PageContext) -> (u16, String) {
    match path.trim_matches('/') {
        "" | "newtab" => (200, newtab(ctx, false)),
        "private" => (200, newtab(ctx, true)),
        "downloads" => (200, downloads(ctx)),
        "bookmarks" => (200, bookmarks(ctx)),
        "history" => (200, history(ctx)),
        "extensions" => (200, extensions(ctx)),
        "settings" => (200, settings(ctx)),
        "import" => (200, import(ctx)),
        "passwords" => (200, passwords(ctx)),
        "autofill" => (200, autofill(ctx)),
        "permissions" => (200, permissions()),
        "apps" => (200, apps_page(ctx)),
        "taskmgr" => (200, taskmgr()),
        "sessions" => (200, sessions_page(ctx)),
        _ => (404, page("Not found", "<h1>Page not found</h1><p><a href=\"/newtab\">Back to the new tab page</a></p>", "")),
    }
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// JSON that is safe to put inside a <script> tag.
fn script_json(value: &serde_json::Value) -> String {
    value.to_string().replace("</", "<\\/").replace("<!--", "<\\!--")
}

const STYLE: &str = r#"
:root { color-scheme: dark; --bg:#17181c; --panel:#202228; --line:#2e3038; --text:#e7e8ec; --dim:#9a9ca6; --accent:#5b8cff; }
* { box-sizing: border-box; }
body { margin:0; background:var(--bg); color:var(--text); font:14px/1.5 "Segoe UI", system-ui, sans-serif; }
main { max-width: 860px; margin: 0 auto; padding: 32px 24px 64px; }
h1 { font-size: 24px; font-weight: 600; margin: 0 0 20px; }
h2 { font-size: 16px; font-weight: 600; margin: 28px 0 10px; }
a { color: var(--accent); text-decoration: none; }
a:hover { text-decoration: underline; }
.card { background: var(--panel); border: 1px solid var(--line); border-radius: 10px; padding: 16px 18px; margin-bottom: 12px; }
.row { display:flex; align-items:center; gap:12px; padding:8px 4px; border-bottom:1px solid var(--line); }
.row:last-child { border-bottom: none; }
.row .grow { flex:1; min-width:0; }
.row .title { white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }
.row .sub { color: var(--dim); font-size: 12px; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }
.row img { width:16px; height:16px; flex: none; }
.muted { color: var(--dim); }
button { background:#2b2e37; color:var(--text); border:1px solid #3a3d48; border-radius:7px; padding:6px 12px; font:inherit; cursor:pointer; }
button:hover { background:#353946; }
button.danger:hover { background:#5a2630; border-color:#7a3340; }
button.x { background:none; border:none; color:var(--dim); padding:2px 8px; font-size:16px; }
button.x:hover { color:var(--text); background:#353946; }
input[type=text], input[type=search], select { background:#121317; color:var(--text); border:1px solid var(--line); border-radius:8px; padding:9px 12px; font:inherit; }
input[type=search] { width:100%; }
code { background:#121317; padding:1px 6px; border-radius:5px; font-family: Consolas, monospace; font-size: 13px; }
.err { color:#ff8f8f; }
.ok { color:#7fd99a; }
"#;

const HELPERS: &str = r#"
function act(a, extra) { window.ipc.postMessage(JSON.stringify(Object.assign({t:'rb', a:a}, extra||{}))); }
function esc(s) { return String(s).replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c])); }
function fav(url) { try { return new URL(url).origin + '/favicon.ico'; } catch(e) { return ''; } }
"#;

fn page(title: &str, body: &str, script: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{}</title><style>{STYLE}</style></head>\
         <body>{body}<script>{HELPERS}{script}</script></body></html>",
        escape(title)
    )
}

/// Clock and weather for the New Tab page. Weather comes from Open-Meteo (free, no account);
/// the location comes from the city in Settings, or else roughly from the internet connection (GeoJS).
const WIDGETS_JS: &str = r#"
(function () {
  if (W.clock) {
    const el = document.getElementById('clock');
    el.hidden = false;
    const opts = { hour: 'numeric', minute: '2-digit' };
    if (W.format === '12') opts.hour12 = true;
    if (W.format === '24') opts.hour12 = false;
    const tick = () => {
      const now = new Date();
      el.querySelector('.time').textContent = now.toLocaleTimeString(undefined, opts);
      el.querySelector('.date').textContent = now.toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric' });
    };
    tick();
    setInterval(tick, 1000);
  }
  if (!W.weather) return;

  const box = document.getElementById('weather');
  const CODES = {
    0: ['Clear', '☀️', '🌙'], 1: ['Mostly clear', '🌤️', '🌙'], 2: ['Partly cloudy', '⛅', '☁️'], 3: ['Cloudy', '☁️', '☁️'],
    45: ['Fog', '🌫️'], 48: ['Freezing fog', '🌫️'], 51: ['Light drizzle', '🌦️'], 53: ['Drizzle', '🌦️'], 55: ['Heavy drizzle', '🌧️'],
    56: ['Freezing drizzle', '🌧️'], 57: ['Freezing drizzle', '🌧️'], 61: ['Light rain', '🌦️'], 63: ['Rain', '🌧️'], 65: ['Heavy rain', '🌧️'],
    66: ['Freezing rain', '🌧️'], 67: ['Freezing rain', '🌧️'], 71: ['Light snow', '🌨️'], 73: ['Snow', '🌨️'], 75: ['Heavy snow', '❄️'],
    77: ['Snow grains', '🌨️'], 80: ['Showers', '🌦️'], 81: ['Showers', '🌧️'], 82: ['Heavy showers', '⛈️'], 85: ['Snow showers', '🌨️'],
    86: ['Snow showers', '❄️'], 95: ['Thunderstorm', '⛈️'], 96: ['Thunderstorm, hail', '⛈️'], 99: ['Thunderstorm, hail', '⛈️'],
  };
  const describe = (code, day) => { const c = CODES[code] || ['', '🌡️']; return { text: c[0], icon: (!day && c[2]) || c[1] }; };
  // Countries that use Fahrenheit.
  const fahrenheitCountry = cc => ['US', 'LR', 'MM', 'BS', 'BZ', 'KY', 'PW', 'FM', 'MH'].includes((cc || '').toUpperCase());

  async function locate() {
    if (W.city) {
      // Coordinates ("37.38, -89.67") are used as they are.
      const ll = W.city.match(/^\s*(-?\d+(?:\.\d+)?)\s*,\s*(-?\d+(?:\.\d+)?)\s*$/);
      if (ll) return { lat: +ll[1], lon: +ll[2], name: '', country: '' };
      // "City, State" or "City, State, Country": Open-Meteo searches by place name only, so look up the
      // name and pick the match in that state / country (US states can be written as MO, TX…).
      const [place, ...rest] = W.city.split(',').map(x => x.trim()).filter(Boolean);
      const r = await fetch('https://geocoding-api.open-meteo.com/v1/search?count=50&language=en&format=json&name=' + encodeURIComponent(place));
      const results = (await r.json()).results || [];
      const US = { AL:'Alabama', AK:'Alaska', AZ:'Arizona', AR:'Arkansas', CA:'California', CO:'Colorado', CT:'Connecticut', DE:'Delaware',
        FL:'Florida', GA:'Georgia', HI:'Hawaii', ID:'Idaho', IL:'Illinois', IN:'Indiana', IA:'Iowa', KS:'Kansas', KY:'Kentucky', LA:'Louisiana',
        ME:'Maine', MD:'Maryland', MA:'Massachusetts', MI:'Michigan', MN:'Minnesota', MS:'Mississippi', MO:'Missouri', MT:'Montana',
        NE:'Nebraska', NV:'Nevada', NH:'New Hampshire', NJ:'New Jersey', NM:'New Mexico', NY:'New York', NC:'North Carolina',
        ND:'North Dakota', OH:'Ohio', OK:'Oklahoma', OR:'Oregon', PA:'Pennsylvania', RI:'Rhode Island', SC:'South Carolina',
        SD:'South Dakota', TN:'Tennessee', TX:'Texas', UT:'Utah', VT:'Vermont', VA:'Virginia', WA:'Washington', WV:'West Virginia',
        WI:'Wisconsin', WY:'Wyoming', DC:'District of Columbia' };
      const norm = x => (x || '').toLowerCase().replace(/[^a-z]/g, '');
      const wanted = rest.map(x => norm(US[x.toUpperCase()] || x));
      const fits = p => wanted.every(w => [p.admin1, p.admin2, p.country, p.country_code].some(v => {
        const n = norm(v);
        return n && (n === w || n.startsWith(w) || (w === 'usa' || w === 'us' ? p.country_code === 'US' : false));
      }));
      const p = results.find(fits) || (rest.length ? null : results[0]);
      if (!p) throw new Error('City not found: ' + W.city);
      return { lat: p.latitude, lon: p.longitude, name: p.name, country: p.country_code };
    }
    const r = await fetch('https://get.geojs.io/v1/ip/geo.json');
    const g = await r.json();
    return { lat: Number(g.latitude), lon: Number(g.longitude), name: g.city || g.region || g.country || '', country: g.country_code };
  }

  async function load() {
    const key = JSON.stringify([W.city, W.unit]);
    try {
      const cached = JSON.parse(localStorage.getItem('oxide.weather') || 'null');
      if (cached && cached.key === key && Date.now() - cached.time < 30 * 60 * 1000) return cached.data;
    } catch (e) {}
    const place = await locate();
    const unit = W.unit === 'f' || (W.unit === 'auto' && fahrenheitCountry(place.country)) ? 'fahrenheit' : 'celsius';
    const url = 'https://api.open-meteo.com/v1/forecast?latitude=' + place.lat + '&longitude=' + place.lon +
      '&current=temperature_2m,apparent_temperature,weather_code,is_day' +
      '&daily=temperature_2m_max,temperature_2m_min,weather_code&timezone=auto&forecast_days=4&temperature_unit=' + unit;
    const f = await (await fetch(url)).json();
    const data = { place, unit, f };
    try { localStorage.setItem('oxide.weather', JSON.stringify({ key, time: Date.now(), data })); } catch (e) {}
    return data;
  }

  load().then(({ place, unit, f }) => {
    const deg = '°' + (unit === 'fahrenheit' ? 'F' : 'C');
    const now = describe(f.current.weather_code, f.current.is_day);
    const days = f.daily.time.slice(1, 4).map((t, i) => {
      const d = describe(f.daily.weather_code[i + 1], 1);
      const name = new Date(t + 'T12:00').toLocaleDateString(undefined, { weekday: 'short' });
      return `<div><div class="dim">${esc(name)}</div><div style="font-size:18px">${d.icon}</div>` +
        `<div>${Math.round(f.daily.temperature_2m_max[i + 1])}° <span class="dim">${Math.round(f.daily.temperature_2m_min[i + 1])}°</span></div></div>`;
    }).join('');
    box.innerHTML = `<div class="now"><span class="icon">${now.icon}</span>
      <div><div class="temp">${Math.round(f.current.temperature_2m)}${deg}</div>
      <div class="dim">${esc(now.text)} · feels ${Math.round(f.current.apparent_temperature)}°</div></div></div>
      <div class="dim" style="margin-top:6px">${esc(place.name)} · H ${Math.round(f.daily.temperature_2m_max[0])}° L ${Math.round(f.daily.temperature_2m_min[0])}°</div>
      <div class="days">${days}</div>`;
    box.title = 'Weather from Open-Meteo. Click for the full forecast.';
    box.onclick = () => act('navigate', { text: 'weather ' + (place.name || '') });
    box.hidden = false;
  }).catch(err => {
    box.innerHTML = `<div class="dim">Weather unavailable${W.city ? ': ' + esc(String(err.message || err)) : ''}</div>`;
    box.hidden = false;
  });
})();
"#;

fn newtab(ctx: &PageContext, private: bool) -> String {
    let marks: Vec<_> = ctx.store.bookmarks.iter().map(|b| json!({"url": b.url, "title": b.title})).collect();
    let body = r#"
<style>
  .widget { position: fixed; top: 22px; background: rgba(255,255,255,.05); border: 1px solid var(--line);
    border-radius: 14px; padding: 12px 18px; }
  .widget .dim { color: var(--dim); }
  #clock { left: 22px; }
  #clock .time { font-size: 40px; font-weight: 300; letter-spacing: -1px; line-height: 1.1; font-variant-numeric: tabular-nums; }
  #clock .date { font-size: 14px; }
  #weather { right: 22px; min-width: 230px; cursor: pointer; }
  #weather .now { display: flex; align-items: center; gap: 12px; }
  #weather .icon { font-size: 38px; line-height: 1; }
  #weather .temp { font-size: 34px; font-weight: 300; line-height: 1; }
  #weather .days { display: flex; gap: 14px; margin-top: 10px; font-size: 12px; }
  #weather .days div { text-align: center; }
  @media (max-width: 900px) { .widget { position: static; display: inline-block; margin: 14px; } }
  .hero { max-width: 640px; margin: 14vh auto 0; padding: 0 24px; text-align:center; }
  .hero h1 { font-size: 34px; margin-bottom: 22px; letter-spacing: -0.5px; }
  .hero input { font-size: 17px; padding: 14px 18px; border-radius: 26px; }
  .tiles { display:grid; grid-template-columns: repeat(auto-fill, minmax(110px, 1fr)); gap:12px; max-width: 760px; margin: 36px auto; padding: 0 24px; }
  .tile { background: var(--panel); border:1px solid var(--line); border-radius:12px; padding:14px 8px; text-align:center; color:var(--text); }
  .tile:hover { background:#272a32; text-decoration:none; }
  .tile img { width:28px; height:28px; margin-bottom:6px; }
  .tile div { font-size:12px; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }

  /* Opening animations: the logo spins in out of a blur and glows once, the title settles, the search box rises
     and widens, the bookmark tiles cascade in, and the clock and weather slide in from the sides. */
  body::before { content: ""; position: fixed; inset: 0; pointer-events: none; z-index: -1;
    background: radial-gradient(60% 45% at 50% 28%, rgba(91,140,255,.16), transparent 70%); animation: ox-bloom 1.6s ease-out both; }
  .hero img { animation: ox-logo .9s cubic-bezier(.2,1.3,.4,1) both, ox-glow 1.6s ease-out .55s both; }
  .hero h1 { animation: ox-title .8s cubic-bezier(.2,.8,.2,1) .18s both; }
  .hero form { animation: ox-search .75s cubic-bezier(.2,.9,.25,1.05) .3s both; }
  .hero input:focus { box-shadow: 0 0 0 3px rgba(91,140,255,.25), 0 8px 30px rgba(91,140,255,.12); transition: box-shadow .25s; }
  .tile { animation: ox-tile .5s cubic-bezier(.2,1.2,.4,1) both; animation-delay: calc(var(--i, 0) * 45ms + 420ms); transition: transform .15s, background .15s; }
  .tile:hover { transform: translateY(-2px); }
  #clock:not([hidden]) { animation: ox-left .7s cubic-bezier(.2,.9,.25,1) .25s both; }
  #weather:not([hidden]) { animation: ox-right .7s cubic-bezier(.2,.9,.25,1) .25s both; }
  @keyframes ox-bloom { from { opacity: 0; transform: scale(.85); } to { opacity: 1; transform: none; } }
  @keyframes ox-logo { 0% { opacity: 0; transform: scale(.5) rotate(-35deg); filter: blur(8px); }
                       70% { opacity: 1; filter: blur(0); } 100% { opacity: 1; transform: none; filter: none; } }
  @keyframes ox-glow { 0% { filter: drop-shadow(0 0 0 rgba(91,140,255,0)); } 35% { filter: drop-shadow(0 0 22px rgba(91,140,255,.75)); }
                       100% { filter: drop-shadow(0 0 0 rgba(91,140,255,0)); } }
  @keyframes ox-title { from { opacity: 0; letter-spacing: 6px; transform: translateY(8px); filter: blur(3px); }
                        to { opacity: 1; letter-spacing: -0.5px; transform: none; filter: none; } }
  @keyframes ox-search { from { opacity: 0; transform: translateY(16px) scaleX(.82); } to { opacity: 1; transform: none; } }
  @keyframes ox-tile { from { opacity: 0; transform: translateY(14px) scale(.9); } to { opacity: 1; transform: none; } }
  @keyframes ox-left { from { opacity: 0; transform: translateX(-24px); } to { opacity: 1; transform: none; } }
  @keyframes ox-right { from { opacity: 0; transform: translateX(24px); } to { opacity: 1; transform: none; } }
  @media (prefers-reduced-motion: reduce) { *, *::before { animation: none !important; transition: none !important; } }
</style>
<div class="hero">
  <img src="/logo.png" width="96" height="96" alt="" style="margin-bottom:10px">
  <h1>Oxide Browser</h1>
  PRIVATE_NOTE
  <form id="f"><input id="q" type="search" placeholder="Search or type a web address" autofocus></form>
</div>
<div class="tiles" id="tiles"></div>
<div class="widget" id="clock" hidden><div class="time"></div><div class="date dim"></div></div>
<div class="widget" id="weather" hidden></div>"#;
    let st = &ctx.store.settings;
    let widget_settings = json!({
        "clock": st.show_clock, "format": st.clock_format,
        "weather": st.show_weather, "city": st.weather_city, "unit": st.weather_unit,
    });
    let script = format!(
        r#"const marks = {};
const W = {};
{}
document.getElementById('f').addEventListener('submit', e => {{ e.preventDefault(); act('navigate', {{text: document.getElementById('q').value}}); }});
document.getElementById('tiles').innerHTML = marks.slice(0, 24).map((b, i) =>
  `<a class="tile" style="--i:${{i}}" href="${{esc(b.url)}}"><img src="${{esc(fav(b.url))}}" onerror="this.style.visibility='hidden'"><div>${{esc(b.title || b.url)}}</div></a>`).join('');"#,
        script_json(&json!(marks)),
        script_json(&widget_settings),
        WIDGETS_JS
    );
    let note = if private {
        "<p class=\"muted\" style=\"margin:-8px 0 22px\">🕶 Private tab: pages you visit here aren't saved to history, \
         and cookies are deleted when the tab closes.</p>"
    } else {
        ""
    };
    // The theme's styles go last so they win over the page's own.
    let body = format!("{}<style>{}</style>", body.replace("PRIVATE_NOTE", note), ctx.ntp_css);
    page(if private { "Private Tab" } else { "New Tab" }, &body, &script)
}

fn bookmarks(ctx: &PageContext) -> String {
    let marks: Vec<_> = ctx.store.bookmarks.iter().map(|b| json!({"url": b.url, "title": b.title})).collect();
    let body = r#"<main><h1>Bookmarks</h1>
<p class="muted">Bookmark a page with the ★ button next to the address bar.</p>
<div class="card" id="list"></div></main>"#;
    let script = format!(
        r#"const marks = {};
const list = document.getElementById('list');
list.innerHTML = marks.length ? marks.map(b => `<div class="row">
  <img src="${{esc(fav(b.url))}}" onerror="this.style.visibility='hidden'">
  <div class="grow"><div class="title"><a href="${{esc(b.url)}}">${{esc(b.title || b.url)}}</a></div><div class="sub">${{esc(b.url)}}</div></div>
  <button class="x" title="Remove" data-url="${{esc(b.url)}}">✕</button></div>`).join('') : '<p class="muted">No bookmarks yet.</p>';
list.addEventListener('click', e => {{ const u = e.target.dataset.url; if (u) act('remove_bookmark', {{url: u}}); }});"#,
        script_json(&json!(marks))
    );
    page("Bookmarks", body, &script)
}

fn history(ctx: &PageContext) -> String {
    let entries: Vec<_> = ctx
        .store
        .history
        .iter()
        .rev()
        .map(|h| json!({"url": h.url, "title": h.title, "time": h.time}))
        .collect();
    let body = r#"<main><h1>History</h1>
<p class="muted" style="margin-top:-10px">Lost tabs after a crash or update? <a href="/sessions">Open Tab history</a> to get back what you had open.</p>
<div style="display:flex; gap:10px; margin-bottom:14px">
  <input id="q" type="search" placeholder="Search history">
  <button class="danger" id="clear">Clear all history</button>
</div>
<div class="card" id="list"></div></main>"#;
    let script = format!(
        r#"const all = {};
const list = document.getElementById('list');
function draw() {{
  const q = document.getElementById('q').value.toLowerCase();
  const items = all.filter(h => !q || h.url.toLowerCase().includes(q) || (h.title||'').toLowerCase().includes(q)).slice(0, 400);
  let lastDay = '';
  list.innerHTML = items.length ? items.map(h => {{
    const d = new Date(h.time * 1000);
    const day = d.toLocaleDateString(undefined, {{weekday:'long', month:'long', day:'numeric', year:'numeric'}});
    const head = day !== lastDay ? `<h2>${{esc(day)}}</h2>` : '';
    lastDay = day;
    return head + `<div class="row">
      <span class="muted" style="width:64px">${{d.toLocaleTimeString(undefined, {{hour:'numeric', minute:'2-digit'}})}}</span>
      <img src="${{esc(fav(h.url))}}" onerror="this.style.visibility='hidden'">
      <div class="grow"><div class="title"><a href="${{esc(h.url)}}">${{esc(h.title || h.url)}}</a></div><div class="sub">${{esc(h.url)}}</div></div>
      <button class="x" title="Remove" data-url="${{esc(h.url)}}">✕</button></div>`;
  }}).join('') : '<p class="muted">Nothing here.</p>';
}}
document.getElementById('q').addEventListener('input', draw);
document.getElementById('clear').addEventListener('click', () => {{ if (confirm('Clear all browsing history?')) act('clear_history'); }});
list.addEventListener('click', e => {{ const u = e.target.dataset.url; if (u) act('remove_history', {{url: u}}); }});
draw();"#,
        script_json(&json!(entries))
    );
    page("History", body, &script)
}

fn extensions(ctx: &PageContext) -> String {
    let items: Vec<_> = ctx
        .extensions
        .iter()
        .map(|e| json!({"folder": e.folder, "name": e.name, "status": e.status, "enabled": e.enabled}))
        .collect();
    let body = format!(
        r#"<main><h1>Extensions</h1>
<h2>Install from the Chrome Web Store</h2>
<div class="card">
  <p>Open an extension's page on the Chrome Web Store and click <b>Add to Oxide Browser</b> next to the address bar.
     Or paste its Web Store link here:</p>
  <form id="f" style="display:flex; gap:10px">
    <input id="link" type="text" style="flex:1" placeholder="https://chromewebstore.google.com/detail/…" spellcheck="false">
    <button>Install</button>
  </form>
  <p><a href="https://chromewebstore.google.com/category/extensions">Browse the Chrome Web Store</a></p>
</div>
<h2>Installed</h2>
<div class="card" id="list"></div>
<h2>Install from a folder</h2>
<div class="card">
  <p>Put an unpacked extension (a folder with a <code>manifest.json</code> in it) into
     <code>{dir}</code> and restart Oxide Browser.</p>
  <p><button onclick="act('open_folder', {{which:'extensions'}})">Open extensions folder</button></p>
</div>
<h2>What works</h2>
<div class="card muted">
Extensions run on the same engine as Microsoft Edge. Extensions that work by changing pages
(content scripts) or by blocking requests usually work. WebView2 doesn't show extension toolbar buttons or popups,
so an extension that can only be set up from its popup can't be configured here.
</div></main>"#,
        dir = escape(ctx.extensions_dir)
    );
    let script = format!(
        r#"const items = {};
const list = document.getElementById('list');
const busy = s => s.endsWith('…');
list.innerHTML = items.length ? items.map(e => `<div class="row">
  <div class="grow"><div class="title">${{esc(e.name)}}</div><div class="sub">${{esc(e.folder)}}</div></div>
  <span class="${{e.status === 'Loaded' ? 'ok' : (busy(e.status) ? 'muted' : 'err')}}">${{esc(e.status === 'Loaded' ? (e.enabled ? 'On' : 'Off') : e.status)}}</span>
  ${{e.status === 'Loaded' ? `<button data-toggle="${{esc(e.folder)}}" data-on="${{e.enabled ? 0 : 1}}">${{e.enabled ? 'Turn off' : 'Turn on'}}</button>` : ''}}
  ${{e.status.startsWith('Crashed') ? `<button data-retry="${{esc(e.folder)}}">Try again</button>` : ''}}
  ${{busy(e.status) ? '' : `<button class="danger" data-remove="${{esc(e.folder)}}" data-name="${{esc(e.name)}}">Remove</button>`}}
</div>`).join('') : '<p class="muted">No extensions installed yet.</p>';
list.addEventListener('click', e => {{
  const t = e.target.dataset;
  if (t.toggle) act('toggle_ext', {{folder: t.toggle, on: t.on === '1'}});
  if (t.retry) act('retry_ext', {{folder: t.retry}});
  if (t.remove && confirm('Remove ' + t.name + '?')) act('remove_ext', {{folder: t.remove}});
}});
document.getElementById('f').addEventListener('submit', e => {{
  e.preventDefault();
  const v = document.getElementById('link').value.trim();
  if (v) act('install_ext', {{text: v}});
}});
if (items.some(e => busy(e.status))) setTimeout(() => location.reload(), 1500);"#,
        script_json(&json!(items))
    );
    page("Extensions", &body, &script)
}

fn settings(ctx: &PageContext) -> String {
    let s = &ctx.store.settings;
    let engines = [
        ("Google", "https://www.google.com/search?q=%s"),
        ("DuckDuckGo", "https://duckduckgo.com/?q=%s"),
        ("Bing", "https://www.bing.com/search?q=%s"),
        ("Brave Search", "https://search.brave.com/search?q=%s"),
    ];
    let options: String = engines
        .iter()
        .map(|(name, url)| {
            format!(
                "<option value=\"{}\"{}>{}</option>",
                escape(url),
                if *url == s.search_url { " selected" } else { "" },
                name
            )
        })
        .collect();
    let filter_state = if ctx.filters.loading {
        "<span class=\"muted\">Loading filter lists…</span>".to_string()
    } else {
        let mut out = format!(
            "<span class=\"ok\">Active lists:</span> {}",
            escape(&ctx.filters.lists.join(", "))
        );
        for e in &ctx.filters.errors {
            out.push_str(&format!("<br><span class=\"err\">{}</span>", escape(e)));
        }
        out
    };
    let allow: String = if s.adblock_allowlist.is_empty() {
        "<p class=\"muted\">None. Click the shield next to the address bar to switch blocking off for a site.</p>".into()
    } else {
        s.adblock_allowlist
            .iter()
            .map(|h| {
                format!(
                    "<div class=\"row\"><div class=\"grow\">{}</div><button class=\"x\" data-host=\"{}\">✕</button></div>",
                    escape(h),
                    escape(h)
                )
            })
            .collect()
    };
    let body = format!(
        r#"<main><h1>Settings</h1>
<h2>Ad blocker</h2>
<div class="card">
  <label><input type="checkbox" id="ab" {checked}> Block ads and trackers</label>
  <p>{filter_state}</p>
  <p><button onclick="act('update_filters')">Update filter lists now</button>
     <button onclick="act('open_folder', {{which:'filters'}})">Open filters folder</button></p>
  <p class="muted">Add your own rules to <code>my-filters.txt</code> in the filters folder (<code>{filters_dir}</code>), then click "Update filter lists now".</p>
</div>
<h2>Sites where blocking is off</h2>
<div class="card" id="allow">{allow}</div>
<h2>YouTube</h2>
<div class="card">
  <label><input type="checkbox" id="ytp" {premium}> I pay for YouTube Premium (don't block YouTube ads)</label>
  <p class="muted">YouTube ad blocking is {yt_state}. It removes ads before the player schedules them and skips any that get through.
     Premium has no ads, so with this on Oxide leaves YouTube alone.</p>
</div>
<h2>Video enhancer</h2>
<div class="card">
  <label><input type="checkbox" id="wideglide" {wideglide}> Video enhancer (WideGlide)</label>
  <p class="muted">Built into Oxide. Move the mouse over a video for a bar with Fill, Screen, Motion, Glow, Picture and Presets.
     Shortcuts: Alt+Shift+Z fill, Alt+Shift+X settings, Alt+Shift+F smooth motion, Alt+Shift+G glow.
     Turning it off keeps your WideGlide settings for when you turn it back on. Reload open video pages after switching.</p>
</div>
<h2>Experimental</h2>
<div class="card">
  <label><input type="checkbox" id="aimotion" {ai_motion}> AI motion (WideGlide)</label>
  <p class="muted">WideGlide's smooth motion draws its in-between frames with RIFE, an AI frame-interpolation model, on your
     graphics card (WebGPU), instead of its quick built-in guesswork. Less ghosting around moving things, but it uses
     the GPU harder and the picture runs one more frame behind the sound's timing than usual. Turn on Motion in
     WideGlide's bar (Alt+Shift+F); its settings show whether AI motion is running and how long each frame takes.
     If the card can't run it, WideGlide quietly goes back to normal smooth motion. Off by default.</p>
  <p class="muted">On an NVIDIA GeForce RTX 30-series card or newer, Oxide sets this up by itself: it downloads NVIDIA
     TensorRT for RTX once (about 120 MB, checked against known checksums) and runs RIFE natively, much faster.
     Other cards use WebGPU. There's nothing to choose.</p>
  <p id="aistate" style="margin:6px 0 0"></p>
</div>
<div class="card">
  <label><input type="checkbox" id="drmfix" {drm_fix}> GPU crash fix for Netflix and other copy-protected video</label>
  <p class="muted">For screens going black or the graphics driver crashing during Netflix. Video is decrypted outside the
     graphics card (Widevine instead of PlayReady), so Netflix may top out at 1080p or lower, without 4K. On by default
     on GeForce RTX 50 cards. Takes effect after restarting Oxide.{nv_driver}</p>
  <label style="display:block; margin-top:14px"><input type="checkbox" id="cpuvideo" {cpu_video}> Decode video on the processor, not the graphics card</label>
  <p class="muted">The next step if video still crashes the graphics driver with the fix above on. For every site; uses more
     processor and power, and 4K or 60 fps video may stutter on slower PCs. Off by default. Takes effect after
     restarting Oxide.</p>
  {drm_restart}
</div>
<h2>On startup</h2>
<div class="card">
  <label style="display:block; margin:4px 0"><input type="radio" name="startup" value="restore" {restore_on}> Continue where you left off</label>
  <label style="display:block; margin:4px 0"><input type="radio" name="startup" value="newtab" {restore_off}> Open the New Tab page</label>
</div>
<h2>Appearance</h2>
<div class="card">
  <label><input type="checkbox" id="bbar" {bbar}> Show bookmarks bar (Ctrl+Shift+B)</label>
  <label style="display:block; margin-top:8px"><input type="checkbox" id="sidebar" {sidebar}> Show the side bar (Proxy &amp; VPN, Performance, Themes, Updates)</label>
</div>
<h2>New Tab page</h2>
<div class="card">
  <label style="display:block; margin:4px 0"><input type="checkbox" id="ntclock" {show_clock}> Show the time and date</label>
  <label style="display:block; margin:4px 0 14px 24px">Time format
    <select id="ntformat">{clock_options}</select></label>
  <label style="display:block; margin:4px 0"><input type="checkbox" id="ntweather" {show_weather}> Show the weather</label>
  <div style="margin:6px 0 4px 24px; display:flex; gap:8px; align-items:center; flex-wrap:wrap">
    <input type="text" id="ntcity" value="{weather_city}" placeholder="City, State (e.g. Jackson, MO). Empty: detect it" style="width:260px">
    <button id="ntcitysave">Save</button>
    <select id="ntunit">{unit_options}</select>
  </div>
  <p class="muted" style="margin-left:24px">Weather comes from Open-Meteo. With no city set, your rough location
     (city level) is worked out from your internet connection by GeoJS.</p>
</div>
{network}
<h2>Memory saver</h2>
<div class="card">
  <p>Tabs you aren't using go to sleep and give their memory back. They wake up when you click them.
     Tabs playing sound never sleep.</p>
  <label style="display:block; margin:4px 0"><input type="radio" name="memsaver" value="off" {mem_off}> Off</label>
  <label style="display:block; margin:4px 0"><input type="radio" name="memsaver" value="balanced" {mem_bal}> Balanced: sleep after 10 minutes</label>
  <label style="display:block; margin:4px 0"><input type="radio" name="memsaver" value="maximum" {mem_max}> Maximum: sleep after 2 minutes (best for low-end PCs)</label>
</div>
<h2>RAM limiter</h2>
<div class="card">
  <p>Keeps Oxide under a memory limit. When it goes over, the tabs you used least recently go to sleep first.
     The tab you're on and tabs playing sound are left alone.</p>
  <label style="display:block; margin:4px 0">Limit
    <select id="ramlimit">{ram_options}</select></label>
  <label style="display:block; margin:8px 0 4px"><input type="checkbox" id="ramhard" {ram_hard}> Hard limit: unload tabs completely if sleeping isn't enough</label>
  <div class="muted" style="margin-left:24px">An unloaded tab frees almost all its memory and reloads when you click it,
    but loses anything typed into it, its scroll position and its back/forward history.
    Oxide always needs a few hundred MB for the tab you're on.</div>
</div>
<h2>Theme</h2>
<div class="card" id="themes">{themes}</div>
<p class="muted">Get more from the <a href="https://chromewebstore.google.com/category/themes">Chrome Web Store themes</a>:
   open a theme and click <b>Add to Oxide Browser</b> next to the address bar.</p>
{updates}
<h2>Default browser</h2>
<div class="card">{default_browser}</div>
<h2>Passwords</h2>
<div class="card">
  <p>Oxide offers to save your login when you sign in, and suggests it when you click a login box.
     Passwords are encrypted with your Windows account.</p>
  <button onclick="location.href='/passwords'">Manage passwords</button>
</div>
<h2>Site permissions</h2>
<div class="card">
  <p>Camera, microphone, location, notifications and more: see what you've allowed or blocked for each site, and change it.</p>
  <button onclick="location.href='/permissions'">Site permissions</button>
  <p style="margin-top:14px"><label><input type="checkbox" id="autoplay" {autoplay}> Don't let videos and sounds play by themselves
     until I click on the page</label></p>
  <p class="muted">Takes effect after restarting Oxide. Video sites (YouTube, YouTube Music, Twitch, TikTok) can still play
     their next video by themselves, so Shorts and playlists keep going; change that per site in Site permissions.</p>
</div>
{containers}
<h2>Apps</h2>
<div class="card">
  <p>Sites you've installed as apps open in their own window, with their own taskbar button and Start menu shortcut.
     To install one, click the padlock in the address bar (or the share button) and choose <b>Install as app</b>.</p>
  <button onclick="location.href='/apps'">Manage apps</button>
</div>
<h2>Addresses and payment cards</h2>
<div class="card">
  <p>Save your addresses and cards, and Oxide offers to fill them in when you click an address or checkout box.
     Card numbers are encrypted with your Windows account; security codes (CVV) are never saved.</p>
  <button onclick="location.href='/autofill'">Manage addresses and cards</button>
</div>
<h2>Import</h2>
<div class="card">
  <p>Bring bookmarks, history and extensions over from Chrome, Edge, Brave, Opera, Vivaldi or Firefox.</p>
  <button onclick="location.href='/import'">Import from another browser</button>
</div>
<h2>Search engine</h2>
<div class="card"><select id="se">{options}</select></div>
<h2>Privacy</h2>
<div class="card">
  <button class="danger" id="clear">Clear cookies, cache and site data</button>
  <p class="muted">This signs you out of websites. Bookmarks and history are kept.</p>
</div>
<h2>Data folder</h2>
<div class="card"><button onclick="act('open_folder', {{which:'data'}})">Open data folder</button></div>
</main>"#,
        checked = if s.adblock_enabled { "checked" } else { "" },
        filters_dir = escape(ctx.filters_dir),
        premium = if s.youtube_premium { "checked" } else { "" },
        restore_on = if s.restore_session { "checked" } else { "" },
        restore_off = if s.restore_session { "" } else { "checked" },
        bbar = if s.show_bookmarks_bar { "checked" } else { "" },
        sidebar = if s.show_sidebar { "checked" } else { "" },
        show_clock = if s.show_clock { "checked" } else { "" },
        mem_off = if s.memory_saver == "off" { "checked" } else { "" },
        mem_bal = if s.memory_saver != "off" && s.memory_saver != "maximum" { "checked" } else { "" },
        mem_max = if s.memory_saver == "maximum" { "checked" } else { "" },
        network = network_section(ctx),
        containers = containers_section(ctx),
        ram_options = [0u32, 512, 1024, 1536, 2048, 3072, 4096, 6144, 8192, 12288, 16384]
            .iter()
            .map(|&mb| {
                let label = match mb {
                    0 => "Off".to_string(),
                    m if m < 1024 => format!("{m} MB"),
                    m if m % 1024 == 0 => format!("{} GB", m / 1024),
                    m => format!("{:.1} GB", m as f64 / 1024.0),
                };
                format!("<option value=\"{mb}\"{}>{label}</option>", if s.ram_limit_mb == mb { " selected" } else { "" })
            })
            .collect::<String>(),
        ram_hard = if s.ram_hard_limit { "checked" } else { "" },
        updates = updates_section(ctx),
        show_weather = if s.show_weather { "checked" } else { "" },
        weather_city = escape(&s.weather_city),
        clock_options = [("auto", "Like Windows"), ("12", "12-hour"), ("24", "24-hour")]
            .iter()
            .map(|(v, l)| format!("<option value=\"{v}\"{}>{l}</option>", if s.clock_format == *v { " selected" } else { "" }))
            .collect::<String>(),
        unit_options = [("auto", "°F or °C for my country"), ("f", "Fahrenheit (°F)"), ("c", "Celsius (°C)")]
            .iter()
            .map(|(v, l)| format!("<option value=\"{v}\"{}>{l}</option>", if s.weather_unit == *v { " selected" } else { "" }))
            .collect::<String>(),
        themes = {
            let row = |id: &str, name: &str, frame: &str, toolbar: &str| {
                let current = s.theme == id;
                format!(
                    "<div class=\"row\"><span style=\"width:40px;height:24px;border-radius:5px;flex:none;\
                     background:linear-gradient({frame} 0 45%, {toolbar} 45%);border:1px solid #3a3d48\"></span>\
                     <div class=\"grow\">{}</div>{}{}</div>",
                    escape(name),
                    if current {
                        "<span class=\"ok\">In use</span>".to_string()
                    } else {
                        format!("<button data-theme=\"{}\">Use</button>", escape(id))
                    },
                    if id.is_empty() {
                        String::new()
                    } else {
                        format!("<button class=\"danger\" data-remove-theme=\"{}\">Remove</button>", escape(id))
                    }
                )
            };
            let mut out = row("", "Oxide (default)", "#121317", "#1b1c21");
            for t in ctx.themes {
                out.push_str(&row(&t.id, &t.name, &t.frame, &t.toolbar));
            }
            out
        },
        default_browser = if ctx.installed {
            "<p>Open links from other apps in Oxide.</p><button onclick=\"act('make_default')\">Make Oxide your default browser</button>\
             <p class=\"muted\">Windows opens its Default apps settings: choose Oxide Browser there.</p>"
        } else {
            "<p class=\"muted\">Install Oxide with OxideBrowserSetup.exe to make it your default browser.</p>"
        },
        yt_state = if ctx.store.youtube_blocking_off() { "<b>off</b>" } else { "<span class=\"ok\">on</span>" },
        autoplay = if s.block_autoplay { "checked" } else { "" },
        wideglide = if s.wideglide { "checked" } else { "" },
        ai_motion = if s.ai_motion { "checked" } else { "" },
        drm_fix = if crate::network::drm_gpu_fix(s) { "checked" } else { "" },
        cpu_video = if s.cpu_video { "checked" } else { "" },
        nv_driver = crate::network::nvidia_cards()
            .first()
            .map(|(name, v)| format!("<br>Your card: {}, driver {}.", escape(name), escape(v)))
            .unwrap_or_default(),
        drm_restart = if ctx.restart_needed {
            r#"<button class="primary" onclick="act('restart_browser')">Restart Oxide to apply</button>"#
        } else {
            ""
        },
    );
    let script = r#"
document.getElementById('ab').addEventListener('change', e => act('set_adblock', {on: e.target.checked}));
document.getElementById('autoplay').addEventListener('change', e => act('set_autoplay', {on: e.target.checked}));
document.getElementById('wideglide').addEventListener('change', e => act('set_wideglide', {on: e.target.checked}));
document.getElementById('drmfix').addEventListener('change', e => act('set_drm_fix', {on: e.target.checked}));
document.getElementById('cpuvideo').addEventListener('change', e => act('set_cpu_video', {on: e.target.checked}));
document.getElementById('aimotion').addEventListener('change', e => act('set_ai_motion', {on: e.target.checked}));
(function aiState() {
  const el = document.getElementById('aistate');
  fetch('/ai-status', {cache: 'no-store'}).then(r => r.json()).then(s => {
    el.textContent = s.on ? 'Engine: ' + s.text : '';
    el.className = s.state === 'ready' ? 'ok' : 'muted';
  }).catch(() => {}).finally(() => setTimeout(aiState, 1000));
})();
document.querySelectorAll('input[name=startup]').forEach(r => r.addEventListener('change', e => act('set_restore', {on: e.target.value === 'restore'})));
const ramSave = () => act('set_ram_limit', {mb: +document.getElementById('ramlimit').value, hard: document.getElementById('ramhard').checked});
document.getElementById('ramlimit').addEventListener('change', ramSave);
document.getElementById('ramhard').addEventListener('change', ramSave);
document.querySelectorAll('input[name=memsaver]').forEach(r => r.addEventListener('change', e => act('set_memory_saver', {mode: e.target.value})));
const ntp = (key, value) => act('set_ntp', {key, value});
document.getElementById('ntclock').addEventListener('change', e => ntp('show_clock', e.target.checked));
document.getElementById('ntformat').addEventListener('change', e => ntp('clock_format', e.target.value));
document.getElementById('ntweather').addEventListener('change', e => ntp('show_weather', e.target.checked));
document.getElementById('ntunit').addEventListener('change', e => ntp('weather_unit', e.target.value));
document.getElementById('ntcitysave').addEventListener('click', () => ntp('weather_city', document.getElementById('ntcity').value.trim()));
document.getElementById('ntcity').addEventListener('keydown', e => { if (e.key === 'Enter') ntp('weather_city', e.target.value.trim()); });
document.getElementById('themes').addEventListener('click', e => {
  const t = e.target.dataset;
  if (t.theme !== undefined) act('set_theme', {id: t.theme});
  if (t.removeTheme) act('remove_theme', {id: t.removeTheme});
});
document.getElementById('bbar').addEventListener('change', e => act('set_bookmarks_bar', {on: e.target.checked}));
document.getElementById('sidebar').addEventListener('change', e => act('set_sidebar', {on: e.target.checked}));
document.getElementById('ytp').addEventListener('change', e => act('set_youtube_premium', {on: e.target.checked}));
document.getElementById('se').addEventListener('change', e => act('set_search', {url: e.target.value}));
document.getElementById('clear').addEventListener('click', () => { if (confirm('Clear all cookies, cache and site data? This signs you out of websites.')) act('clear_data'); });
document.getElementById('allow').addEventListener('click', e => { const h = e.target.dataset.host; if (h) act('remove_allow', {host: h}); });
"#;
    page("Settings", &body, script)
}

fn passwords(ctx: &PageContext) -> String {
    use crate::passwords::display_host;
    let mut logins: Vec<_> = ctx
        .vault
        .logins()
        .iter()
        .map(|l| json!({"origin": l.origin, "host": display_host(&l.origin), "username": l.username}))
        .collect();
    logins.sort_by(|a, b| a["host"].as_str().cmp(&b["host"].as_str()));
    let never: Vec<_> = ctx.vault.never_list().iter().map(|o| json!({"origin": o, "host": display_host(o)})).collect();
    let body = r#"<main><h1>Passwords</h1>
<p class="muted">Saved passwords are encrypted with your Windows account. Only you, signed in to Windows, can read them.</p>
<input id="q" type="search" placeholder="Search passwords" style="margin-bottom:14px">
<div class="card" id="list"></div>
<h2>Import passwords</h2>
<div class="card">
  <p>Export your passwords from your old browser as a CSV file, then choose it here:</p>
  <ul class="muted">
    <li>Chrome: Settings → Autofill and passwords → Google Password Manager → Settings → Export passwords</li>
    <li>Edge: Settings → Profiles → Passwords → … → Export passwords</li>
    <li>Firefox: Passwords (about:logins) → … → Export passwords</li>
  </ul>
  <p><input type="file" id="csv" accept=".csv,text/csv"> <span id="result"></span></p>
  <p class="muted">Delete the CSV file afterwards: it holds your passwords in plain text.</p>
</div>
<h2>Never saved for</h2>
<div class="card" id="never"></div>
</main>"#;
    let script = format!(
        r#"const logins = {};
const never = {};
const list = document.getElementById('list');
function draw() {{
  const q = document.getElementById('q').value.toLowerCase();
  const items = logins.filter(l => !q || l.host.toLowerCase().includes(q) || l.username.toLowerCase().includes(q));
  list.innerHTML = items.length ? items.map((l, i) => `<div class="row">
    <img src="${{esc(l.origin)}}/favicon.ico" onerror="this.style.visibility='hidden'">
    <div class="grow"><div class="title">${{esc(l.host)}}</div><div class="sub">${{esc(l.username || '(no username)')}}</div></div>
    <code class="pw" data-key="${{esc(l.origin + '\n' + l.username)}}">••••••••</code>
    <button data-act="show" data-i="${{logins.indexOf(l)}}">Show</button>
    <button data-act="copy" data-i="${{logins.indexOf(l)}}">Copy</button>
    <button class="danger" data-act="delete" data-i="${{logins.indexOf(l)}}">Delete</button>
  </div>`).join('') : '<p class="muted">No saved passwords.</p>';
}}
let copyNext = null;
window.__reveal = (origin, username, password) => {{
  const key = origin + '\n' + username;
  const el = [...document.querySelectorAll('.pw')].find(e => e.dataset.key === key);
  if (copyNext === key) {{ navigator.clipboard.writeText(password); copyNext = null; if (el) {{ el.textContent = 'Copied'; setTimeout(() => el.textContent = '••••••••', 1500); }} return; }}
  if (el) {{ el.textContent = password; setTimeout(() => el.textContent = '••••••••', 20000); }}
}};
window.__importDone = (added, skipped) => {{
  document.getElementById('result').textContent = `Imported ${{added}} passwords` + (skipped ? ` (${{skipped}} skipped: already saved or not a website)` : '') + '.';
  setTimeout(() => location.reload(), 2500);
}};
list.addEventListener('click', e => {{
  const b = e.target.closest('button'); if (!b) return;
  const l = logins[Number(b.dataset.i)];
  if (b.dataset.act === 'show') act('pw_reveal', {{origin: l.origin, username: l.username}});
  if (b.dataset.act === 'copy') {{ copyNext = l.origin + '\n' + l.username; act('pw_reveal', {{origin: l.origin, username: l.username}}); }}
  if (b.dataset.act === 'delete' && confirm('Delete the saved password for ' + (l.username || 'this login') + ' on ' + l.host + '?')) act('pw_delete', {{origin: l.origin, username: l.username}});
}});
document.getElementById('q').addEventListener('input', draw);
document.getElementById('csv').addEventListener('change', e => {{
  const file = e.target.files[0]; if (!file) return;
  const reader = new FileReader();
  reader.onload = () => {{ document.getElementById('result').textContent = 'Importing…'; act('pw_import', {{csv: reader.result}}); }};
  reader.readAsText(file);
}});
const neverEl = document.getElementById('never');
neverEl.innerHTML = never.length ? never.map(n => `<div class="row"><div class="grow">${{esc(n.host)}}</div><button class="x" data-o="${{esc(n.origin)}}">✕</button></div>`).join('') : '<p class="muted">None.</p>';
neverEl.addEventListener('click', e => {{ const o = e.target.dataset.o; if (o) act('pw_unnever', {{origin: o}}); }});
draw();"#,
        script_json(&json!(logins)),
        script_json(&json!(never))
    );
    page("Passwords", body, &script)
}

/// What sites may use: camera, microphone, location, notifications… (read from WebView2 when the page opens).
fn permissions() -> String {
    let body = r#"<main><h1>Site permissions</h1>
<p class="muted">What you've allowed or blocked for each site. Sites not listed ask first. Change a setting here, or
remove it so the site asks again next time.</p>
<input id="q" type="search" placeholder="Search sites" style="margin-bottom:14px">
<div id="list"><p class="muted">Loading…</p></div>
</main>
<style>
.site h3 { margin:0 0 6px; font-size:15px; font-weight:600; display:flex; align-items:center; gap:8px; }
.site h3 img { width:16px; height:16px; }
.perm { display:flex; align-items:center; gap:12px; padding:6px 2px; }
.perm .n { flex:1; } .perm .ic { width:22px; text-align:center; }
select.st { padding:5px 8px; }
</style>"#;
    let script = r#"
const KINDS = {1:['🎤','Microphone'],2:['📷','Camera'],3:['📍','Location'],4:['🔔','Notifications'],5:['📡','Motion and other sensors'],
  6:['📋','Read the clipboard'],7:['⬇️','Download several files'],8:['📁','Edit files on your PC'],9:['▶️','Play media with sound'],
  10:['🔤','Use your fonts'],11:['🎹','MIDI devices'],12:['🪟','Manage windows on your screens'],0:['❔','Other']};
let perms = [];
window.__perms = list => { perms = list; draw(); };
function draw() {
  const q = document.getElementById('q').value.toLowerCase();
  const by = {};
  perms.filter(p => !q || p.origin.toLowerCase().includes(q)).forEach(p => (by[p.origin] = by[p.origin] || []).push(p));
  const sites = Object.keys(by).sort();
  document.getElementById('list').innerHTML = sites.length ? sites.map(o => `<div class="card site">
    <h3><img src="${esc(o)}/favicon.ico" onerror="this.style.visibility='hidden'">${esc(o.replace(/^https?:\/\//, ''))}</h3>
    ${by[o].map(p => `<div class="perm"><span class="ic">${(KINDS[p.kind] || KINDS[0])[0]}</span><span class="n">${(KINDS[p.kind] || KINDS[0])[1]}</span>
      <select class="st" data-o="${esc(o)}" data-k="${p.kind}"><option value="1"${p.state === 1 ? ' selected' : ''}>Allowed</option>
      <option value="2"${p.state === 2 ? ' selected' : ''}>Blocked</option></select>
      <button class="x" title="Ask again next time" data-reset data-o="${esc(o)}" data-k="${p.kind}">✕</button></div>`).join('')}
  </div>`).join('') : '<div class="card"><p class="muted">No sites have been given or refused permissions yet.</p></div>';
}
document.getElementById('list').addEventListener('change', e => {
  const s = e.target.closest('select.st'); if (!s) return;
  act('perm_set', {origin: s.dataset.o, kind: +s.dataset.k, state: +s.value});
});
document.getElementById('list').addEventListener('click', e => {
  const b = e.target.closest('[data-reset]'); if (!b) return;
  act('perm_set', {origin: b.dataset.o, kind: +b.dataset.k, state: 0});
});
document.getElementById('q').addEventListener('input', draw);
act('perm_list');
"#;
    page("Site permissions", body, script)
}

/// Sites installed as apps.
fn apps_page(ctx: &PageContext) -> String {
    let list: Vec<_> = ctx.apps.iter().map(|a| json!({"id": a.id, "name": a.name, "url": a.url})).collect();
    let body = r#"<main><h1>Apps</h1>
<p class="muted">Sites installed as apps open in their own window with their own taskbar button. Each has a shortcut in the
Start menu (in <b>Oxide Apps</b>): right-click it there to pin it to the taskbar or Start.</p>
<div class="card" id="list"></div>
<p class="muted">To install a site, open it, click the padlock in the address bar and choose <b>Install as app</b>.</p>
</main>"#;
    let script = format!(
        r#"const apps = {};
document.getElementById('list').innerHTML = apps.length ? apps.map(a => `<div class="row">
  <img src="${{esc(a.url.replace(/^(https?:\/\/[^/]+).*/, '$1'))}}/favicon.ico" onerror="this.style.visibility='hidden'">
  <div class="grow"><div class="title">${{esc(a.name)}}</div><div class="sub">${{esc(a.url)}}</div></div>
  <button data-open="${{esc(a.id)}}">Open</button><button class="danger" data-remove="${{esc(a.id)}}">Uninstall</button></div>`).join('')
  : '<p class="muted">No apps installed yet.</p>';
document.getElementById('list').addEventListener('click', e => {{
  const o = e.target.dataset.open, r = e.target.dataset.remove;
  if (o) act('app_open', {{id: o}});
  if (r && confirm('Uninstall this app? Its Start menu shortcut is removed too. You stay signed in to the site.')) act('app_remove', {{id: r}});
}});"#,
        script_json(&json!(list))
    );
    page("Apps", body, &script)
}

/// Saved addresses and payment cards.
fn autofill(ctx: &PageContext) -> String {
    let addresses = serde_json::to_value(ctx.autofill.addresses()).unwrap_or(json!([]));
    let cards = json!(ctx.autofill.cards_public());
    let body = r#"<main><h1>Addresses and payment cards</h1>
<p class="muted">Oxide offers these when you click an address or checkout box on a website. Card numbers are encrypted with
your Windows account and only given to a page when you pick the card. Security codes (CVV) are never saved.</p>
<h2>Addresses</h2>
<div class="card" id="addrs"></div>
<button id="addaddr">Add address</button>
<div class="card" id="addrform" hidden style="margin-top:12px">
  <div class="grid">
    <label>Full name<input type="text" id="a_name" autocomplete="off"></label>
    <label>Company<input type="text" id="a_org" autocomplete="off"></label>
    <label class="wide">Street address<input type="text" id="a_street" autocomplete="off"></label>
    <label class="wide">Apartment, suite, etc.<input type="text" id="a_street2" autocomplete="off"></label>
    <label>City<input type="text" id="a_city" autocomplete="off"></label>
    <label>State / province<input type="text" id="a_state" autocomplete="off"></label>
    <label>ZIP / postal code<input type="text" id="a_zip" autocomplete="off"></label>
    <label>Country<input type="text" id="a_country" autocomplete="off" placeholder="United States"></label>
    <label>Phone<input type="text" id="a_phone" autocomplete="off"></label>
    <label>Email<input type="text" id="a_email" autocomplete="off"></label>
  </div>
  <p><button id="saveaddr">Save</button> <button id="canceladdr">Cancel</button></p>
</div>
<h2>Payment cards</h2>
<div class="card" id="cards"></div>
<button id="addcard">Add card</button>
<div class="card" id="cardform" hidden style="margin-top:12px">
  <div class="grid">
    <label class="wide">Card number<input type="text" id="c_number" inputmode="numeric" autocomplete="off" placeholder="1234 5678 9012 3456"></label>
    <label class="wide">Name on card<input type="text" id="c_name" autocomplete="off"></label>
    <label>Expiry month<input type="text" id="c_month" inputmode="numeric" autocomplete="off" placeholder="MM"></label>
    <label>Expiry year<input type="text" id="c_year" inputmode="numeric" autocomplete="off" placeholder="YYYY"></label>
    <label class="wide">Nickname (optional)<input type="text" id="c_nick" autocomplete="off" placeholder="e.g. Work card"></label>
  </div>
  <p class="err" id="cerr"></p>
  <p><button id="savecard">Save</button> <button id="cancelcard">Cancel</button></p>
</div>
</main>
<style>
.grid { display:grid; grid-template-columns: 1fr 1fr; gap: 10px 14px; }
.grid label { display:flex; flex-direction:column; gap:4px; color:var(--dim); font-size:12px; }
.grid label.wide { grid-column: 1 / -1; }
.grid input { width:100%; }
.chip { font-size:11px; padding:1px 7px; border-radius:9px; background:#2b2e37; color:var(--dim); margin-left:6px; }
</style>"#;
    let script = format!(
        r#"const addresses = {};
const cards = {};
const $ = id => document.getElementById(id);
const AF = ['name','org','street','street2','city','state','zip','country','phone','email'];
let editAddr = '', editCard = '';
function drawAddrs() {{
  $('addrs').innerHTML = addresses.length ? addresses.map(a => `<div class="row">
    <div class="grow"><div class="title">${{esc(a.name || a.email || 'Address')}}</div>
    <div class="sub">${{esc([a.street, a.street2, a.city, a.state, a.zip, a.country].filter(Boolean).join(', '))}}</div></div>
    <button data-edit="${{esc(a.id)}}">Edit</button><button class="danger" data-del="${{esc(a.id)}}">Delete</button></div>`).join('')
    : '<p class="muted">No saved addresses.</p>';
}}
function drawCards() {{
  $('cards').innerHTML = cards.length ? cards.map(c => `<div class="row">
    <div class="grow"><div class="title">${{esc(c.brand)}} •••• ${{esc(c.last4)}}${{c.nickname ? `<span class="chip">${{esc(c.nickname)}}</span>` : ''}}</div>
    <div class="sub">${{esc(c.name)}}${{c.expMonth ? ' · expires ' + esc(c.expMonth) + '/' + esc(c.expYear) : ''}}</div></div>
    <button data-edit="${{esc(c.id)}}">Edit</button><button class="danger" data-del="${{esc(c.id)}}">Delete</button></div>`).join('')
    : '<p class="muted">No saved cards.</p>';
}}
function openAddr(a) {{
  editAddr = a ? a.id : '';
  AF.forEach(k => $('a_' + k).value = a ? (a[k] || '') : '');
  $('addrform').hidden = false; $('a_name').focus();
}}
function openCard(c) {{
  editCard = c ? c.id : '';
  $('c_number').value = ''; $('c_number').placeholder = c ? `•••• ${{c.last4}} (leave empty to keep)` : '1234 5678 9012 3456';
  $('c_name').value = c ? c.name : ''; $('c_month').value = c ? c.expMonth : ''; $('c_year').value = c ? c.expYear : '';
  $('c_nick').value = c ? c.nickname : ''; $('cerr').textContent = '';
  $('cardform').hidden = false; (c ? $('c_name') : $('c_number')).focus();
}}
$('addaddr').onclick = () => openAddr(null);
$('canceladdr').onclick = () => $('addrform').hidden = true;
$('saveaddr').onclick = () => {{
  const a = {{ id: editAddr }}; AF.forEach(k => a[k] = $('a_' + k).value);
  act('af_save_address', {{ address: a }});
}};
$('addcard').onclick = () => openCard(null);
$('cancelcard').onclick = () => $('cardform').hidden = true;
$('savecard').onclick = () => act('af_save_card', {{ card: {{ id: editCard, number: $('c_number').value, name: $('c_name').value,
  expMonth: $('c_month').value, expYear: $('c_year').value, nickname: $('c_nick').value }} }});
window.__afError = msg => {{ $('cerr').textContent = msg; }};
$('addrs').onclick = e => {{
  const ed = e.target.dataset.edit, del = e.target.dataset.del;
  if (ed) openAddr(addresses.find(a => a.id === ed));
  if (del && confirm('Delete this address?')) act('af_delete_address', {{ id: del }});
}};
$('cards').onclick = e => {{
  const ed = e.target.dataset.edit, del = e.target.dataset.del;
  if (ed) openCard(cards.find(c => c.id === ed));
  if (del && confirm('Delete this card?')) act('af_delete_card', {{ id: del }});
}};
drawAddrs(); drawCards();"#,
        script_json(&addresses),
        script_json(&cards)
    );
    page("Addresses and payment cards", body, &script)
}

/// Settings → Updates.
fn updates_section(ctx: &PageContext) -> String {
    use crate::updater::{Status, CURRENT, REPO};
    let (status, button) = match ctx.update {
        Status::Idle => ("".to_string(), r#"<button id="updcheck">Check for updates</button>"#.to_string()),
        Status::Checking => ("Checking for updates…".to_string(), String::new()),
        Status::UpToDate => ("Oxide Browser is up to date.".to_string(), r#"<button id="updcheck">Check again</button>"#.to_string()),
        Status::Available(r) => (
            format!("Oxide Browser {} is available.", escape(&r.version)),
            format!(r#"<button class="primary" id="updinstall">Update to {}</button> <a href="{}">What's new</a>"#, escape(&r.version), escape(&r.page)),
        ),
        Status::Downloading(r, pct) => (format!("Downloading Oxide Browser {}… {pct}%", escape(&r.version)), String::new()),
        Status::Installing => ("Installing the update. Oxide will restart.".to_string(), String::new()),
        Status::Failed(e) => (format!("The update didn't work: {}", escape(e)), r#"<button id="updcheck">Try again</button>"#.to_string()),
    };
    format!(
        r#"<h2>Updates</h2>
<div class="card">
  <p><b>Oxide Browser {CURRENT}</b> · <a href="https://github.com/{REPO}/releases">All releases</a></p>
  <p id="updstatus">{status}</p>
  <div style="display:flex; gap:10px; align-items:center">{button}</div>
  <label style="display:block; margin:12px 0 0"><input type="checkbox" id="updauto" {auto}> Check for updates automatically</label>
  <div class="muted" style="margin-left:24px">Oxide asks before installing anything. Updates come from Oxide's GitHub releases and are
    checked against GitHub's fingerprint (SHA-256) before they run.</div>
</div>
<script>
(() => {{
  const g = id => document.getElementById(id);
  if (g('updcheck')) g('updcheck').onclick = () => act('check_updates');
  if (g('updinstall')) g('updinstall').onclick = () => act('install_update');
  g('updauto').onchange = e => act('set_auto_update', {{ on: e.target.checked }});
}})();
</script>"#,
        auto = if ctx.store.settings.auto_update { "checked" } else { "" },
    )
}

/// Settings → Proxy & VPN, and Security.
fn network_section(ctx: &PageContext) -> String {
    let s = &ctx.store.settings;
    let mode = |m: &str| if s.proxy_mode == m || (m == "system" && !["direct", "manual", "tor"].contains(&s.proxy_mode.as_str())) { "checked" } else { "" };
    let schemes: String = [("http", "HTTP"), ("https", "HTTPS"), ("socks5", "SOCKS5")]
        .iter()
        .map(|(v, n)| format!("<option value=\"{v}\"{}>{n}</option>", if s.proxy_scheme == *v { " selected" } else { "" }))
        .collect();
    let checked = |b: bool| if b { "checked" } else { "" };
    let banner = if ctx.restart_needed {
        r#"<div class="card" id="restartbar" style="border:1px solid #e0a43a; display:flex; align-items:center; gap:12px">
  <span style="flex:1">Restart Oxide to use the new network settings. Your tabs will reopen.</span>
  <button class="primary" id="restartnow">Restart now</button></div>"#
    } else {
        ""
    };
    format!(
        r#"<h2 id="network">Proxy &amp; VPN</h2>
{banner}
<div class="card">
  <label style="display:block; margin:6px 0"><input type="radio" name="pmode" value="system" {m_system}> <b>Use Windows proxy settings</b>
    <div class="muted" style="margin-left:24px">The normal choice. If you use a VPN app (NordVPN, Proton VPN, Mullvad, WireGuard…), it protects
    everything on your PC, Oxide included, with nothing to set here.</div></label>
  <label style="display:block; margin:6px 0"><input type="radio" name="pmode" value="direct" {m_direct}> No proxy (ignore Windows' proxy settings)</label>
  <label style="display:block; margin:6px 0"><input type="radio" name="pmode" value="manual" {m_manual}> <b>Use a proxy server</b></label>
  <div style="margin:4px 0 8px 24px; display:flex; gap:8px; flex-wrap:wrap; align-items:center">
    <select id="pscheme">{schemes}</select>
    <input type="text" id="phost" value="{host}" placeholder="Proxy address (e.g. proxy.example.com)" style="width:260px">
    <input type="text" id="pport" value="{port}" placeholder="Port" style="width:70px">
  </div>
  <div style="margin:0 0 8px 24px">
    <input type="text" id="pbypass" value="{bypass}" placeholder="Don't use the proxy for (e.g. *.local, 192.168.*)" style="width:420px">
    <div class="muted">If the proxy needs a user name and password, Oxide asks the first time you go online.</div>
  </div>
  <label style="display:block; margin:6px 0"><input type="radio" name="pmode" value="tor" {m_tor}> <b>Use Tor</b>
    (Tor Browser or the Tor service must be running) — port <input type="text" id="torport" value="{tor_port}" style="width:60px"></label>
  <div class="muted" style="margin-left:24px">9150 if Tor Browser is open, 9050 for the Tor service. This hides your IP address,
    but sites can still recognise Oxide more easily than Tor Browser, so use Tor Browser when anonymity really matters.</div>
  <label style="display:block; margin:12px 0 4px"><input type="checkbox" id="webrtc" {webrtc}> Stop WebRTC (video calls) from revealing my real IP address when a proxy is on</label>
  <div style="margin-top:12px; display:flex; gap:8px; align-items:center; flex-wrap:wrap">
    <button class="primary" id="proxysave">Save</button>
    <button id="checkip">Check my IP address</button>
    <span id="ipresult" class="muted"></span>
  </div>
</div>
<h2>Security</h2>
<div class="card">
  <label style="display:block; margin:4px 0"><input type="checkbox" id="smartscreen" {smartscreen}> Warn me about dangerous sites and downloads (Microsoft Defender SmartScreen)</label>
  <div class="muted" style="margin-left:24px">Checks sites and downloads against Microsoft's list of phishing and malware. Takes effect after a restart.</div>
</div>
<script>
const $n = id => document.getElementById(id);
$n('proxysave').onclick = () => {{
  const mode = (document.querySelector('input[name=pmode]:checked') || {{}}).value || 'system';
  act('set_network', {{ mode, scheme: $n('pscheme').value, host: $n('phost').value.trim(), port: $n('pport').value.trim(),
    bypass: $n('pbypass').value, tor_port: $n('torport').value.trim(), webrtc: $n('webrtc').checked }});
}};
$n('smartscreen').onchange = e => act('set_smartscreen', {{ on: e.target.checked }});
if ($n('restartnow')) $n('restartnow').onclick = () => act('restart_browser');
$n('checkip').onclick = async () => {{
  const out = $n('ipresult'); out.textContent = 'Checking…';
  try {{
    const r = await (await fetch('https://get.geojs.io/v1/ip/geo.json', {{ cache: 'no-store' }})).json();
    out.textContent = 'Sites see you as ' + r.ip + ' (' + [r.city, r.country].filter(Boolean).join(', ') + ')';
  }} catch (e) {{ out.textContent = 'Couldn\'t reach the internet. Check the proxy address and port.'; }}
}};
</script>"#,
        m_system = mode("system"),
        m_direct = mode("direct"),
        m_manual = mode("manual"),
        m_tor = mode("tor"),
        host = escape(&s.proxy_host),
        port = escape(&s.proxy_port),
        bypass = escape(&s.proxy_bypass),
        tor_port = escape(&s.tor_port),
        webrtc = checked(s.webrtc_protect),
        smartscreen = checked(s.smartscreen),
    )
}

/// Chrome-style task manager (Shift+Esc): every tab, extension and Oxide process, with memory and CPU.
fn taskmgr() -> String {
    page(
        "Task manager",
        r#"<style>
.tm-sum { display:flex; gap:28px; align-items:flex-end; flex-wrap:wrap }
.tm-big { font-size:32px; font-weight:600; line-height:1.1 }
.tm-lbl { color:var(--dim); font-size:12px; text-transform:uppercase; letter-spacing:.04em }
.tm-bar { height:8px; background:var(--line); border-radius:4px; overflow:hidden; margin-top:10px }
.tm-bar > div { height:100%; background:var(--accent) }
.tm-bar.warn > div { background:#ffb347 }
table.tm { width:100%; border-collapse:collapse }
table.tm th { text-align:left; color:var(--dim); font-weight:500; font-size:12px; padding:6px 8px; border-bottom:1px solid var(--line); cursor:pointer; user-select:none }
table.tm td { padding:8px; border-top:1px solid var(--line); vertical-align:middle }
table.tm .n { text-align:right; white-space:nowrap; font-variant-numeric:tabular-nums }
.tm-name { display:flex; gap:10px; align-items:center; min-width:0 }
.tm-name img { width:16px; height:16px; flex:none }
.tm-title { white-space:nowrap; overflow:hidden; text-overflow:ellipsis; max-width:420px }
.tm-sub { color:var(--dim); font-size:12px; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; max-width:420px }
.tm-badge { display:inline-block; font-size:11px; padding:1px 7px; border-radius:9px; background:var(--line); margin-right:4px; white-space:nowrap }
.tm-badge.on { background:#2d4a8a } .tm-badge.sleep { background:#3a3550 } .tm-badge.off { background:#4a3a2a } .tm-badge.snd { background:#28503a }
.tm-act { white-space:nowrap; text-align:right }
.tm-act button { padding:3px 9px; font-size:12px; margin-left:4px }
.tm-dim { opacity:.55 }
</style>
<h1>Task manager</h1>
<div class="card">
  <div class="tm-sum">
    <div><div class="tm-lbl">Memory</div><div class="tm-big" id="tm-mem">…</div></div>
    <div><div class="tm-lbl">CPU</div><div class="tm-big" id="tm-cpu">…</div></div>
    <div><div class="tm-lbl">Tabs</div><div class="tm-big" id="tm-tabs">…</div></div>
    <div><div class="tm-lbl">Processes</div><div class="tm-big" id="tm-procs">…</div></div>
  </div>
  <div id="tm-limit" class="muted" style="margin-top:12px"></div>
</div>
<h2>Tabs</h2>
<div class="card"><table class="tm" id="tm-t"><thead><tr>
  <th data-k="title">Tab</th><th>Status</th><th class="n" data-k="bytes">Memory ▾</th><th class="n" data-k="cpu">CPU</th><th></th>
</tr></thead><tbody></tbody></table>
<p class="muted" style="margin:10px 0 0">Tabs showing the same site share one process, so they share its memory.
Sleeping tabs are paused and use little CPU; unloaded tabs use almost nothing until you click them.</p></div>
<h2>Extensions</h2>
<div class="card"><table class="tm" id="tm-e"><thead><tr><th>Extension</th><th class="n">Memory</th><th class="n">CPU</th></tr></thead><tbody></tbody></table></div>
<h2>Oxide and the browser engine</h2>
<div class="card"><table class="tm" id="tm-p"><thead><tr><th>Process</th><th class="n">Memory</th><th class="n">CPU</th><th class="n">PID</th></tr></thead><tbody></tbody></table></div>
<p class="muted">Memory is measured the way Windows Task Manager does (private working set). Updates every 2 seconds.</p>"#,
        r#"
const tmFmt = b => b >= 1073741824 ? (b / 1073741824).toFixed(2) + ' GB' : (b / 1048576).toFixed(b < 10485760 ? 1 : 0) + ' MB';
const tmCpu = c => c < 0.1 ? '0%' : c.toFixed(c < 10 ? 1 : 0) + '%';
const TM_INFO = {
  'Browser engine': 'Runs the engine: tabs, downloads, cookies and the network',
  'GPU process': 'Draws pages and plays video using your graphics card',
  'Utility': 'Background services such as networking, audio and storage',
  'Sandbox helper': 'Keeps web pages locked away from the rest of your PC',
  'WebView2 helper': 'A helper started by the browser engine (for example the crash reporter)',
  'Plugin': 'A browser plugin',
};
let tmSort = 'bytes';
document.querySelectorAll('#tm-t th[data-k]').forEach(th => th.onclick = () => { tmSort = th.dataset.k; tmLoad(); });
const tmName = t => t.title || (t.url.startsWith('http://oxide.localhost/') ? 'Oxide ' + t.url.slice(23).replace(/[?#].*/, '') : t.url) || 'New tab';
const tmShown = u => u.startsWith('http://oxide.localhost/') ? 'oxide://' + u.slice(23) : u;

function tmTabs(r) {
  const proc = id => r.rows.find(p => p.tab_ids.includes(id));
  const rows = r.tabs.map(t => {
    const p = proc(t.id);
    return { t, p, bytes: t.unloaded ? 0 : (p ? p.bytes : 0), cpu: t.unloaded ? 0 : (p ? p.cpu : 0),
             shared: p ? p.tab_ids.length - 1 : 0, title: tmName(t).toLowerCase() };
  });
  rows.sort((a, b) => tmSort === 'title' ? a.title.localeCompare(b.title) : (b[tmSort] - a[tmSort]) || (a.t.unloaded - b.t.unloaded));
  document.querySelector('#tm-t tbody').innerHTML = rows.map(({ t, p, bytes, cpu, shared }) => {
    const badges = [
      t.active && '<span class="tm-badge on">Open now</span>',
      t.loading && !t.unloaded && '<span class="tm-badge">Loading</span>',
      t.sleeping && '<span class="tm-badge sleep">Sleeping</span>',
      t.unloaded && '<span class="tm-badge off">Unloaded</span>',
      t.audio && '<span class="tm-badge snd">Playing sound</span>',
      t.private && '<span class="tm-badge">Private</span>',
      !t.active && !t.sleeping && !t.unloaded && !t.loading && '<span class="tm-badge">Running</span>',
    ].filter(Boolean).join('');
    const mem = t.unloaded ? '—' : p ? tmFmt(bytes) + (shared ? '<div class="tm-sub">shared with ' + shared + ' other tab' + (shared > 1 ? 's' : '') + '</div>' : '') : '<span class="muted">measuring…</span>';
    const icon = /^https?:/.test(t.url) && !t.url.startsWith('http://oxide.localhost/') ? '<img src="' + esc(fav(t.url)) + '" onerror="this.style.visibility=\'hidden\'">' : '<img src="/logo.png">';
    const btns = (t.active ? '' : '<button data-a="tm_activate" data-id="' + t.id + '">Go to</button>') +
      (!t.active && !t.sleeping && !t.unloaded ? '<button data-a="tm_sleep" data-id="' + t.id + '">Sleep</button>' : '') +
      '<button data-a="tm_close" data-id="' + t.id + '">Close</button>';
    return '<tr class="' + (t.unloaded || t.sleeping ? 'tm-dim' : '') + '"><td><div class="tm-name">' + icon +
      '<div style="min-width:0"><div class="tm-title">' + esc(tmName(t)) + '</div><div class="tm-sub">' + esc(tmShown(t.url)) + '</div></div></div></td>' +
      '<td>' + badges + '</td><td class="n">' + mem + '</td><td class="n">' + (t.unloaded ? '—' : tmCpu(cpu)) + '</td><td class="tm-act">' + btns + '</td></tr>';
  }).join('') || '<tr><td colspan="5" class="muted">No tabs</td></tr>';
}

function tmProcs(r) {
  const ext = r.rows.filter(p => p.extensions.length);
  document.querySelector('#tm-e tbody').innerHTML = ext.map(p =>
    '<tr><td>' + p.extensions.map(esc).join(', ') + '<div class="tm-sub">Runs in the background</div></td><td class="n">' + tmFmt(p.bytes) +
    '</td><td class="n">' + tmCpu(p.cpu) + '</td></tr>').join('') || '<tr><td colspan="3" class="muted">No extensions running</td></tr>';
  const other = r.rows.filter(p => !p.tab_ids.length && !p.extensions.length);
  document.querySelector('#tm-p tbody').innerHTML = other.map(p => {
    let name = p.kind, info = TM_INFO[p.kind] || '';
    if (p.kind.startsWith('Oxide Browser')) { name = 'Oxide Browser'; info = 'The app itself: window, tab strip, ad blocker, passwords and settings'; }
    else if (p.kind === 'Pages' && p.pages.includes('Tab strip and toolbar')) { name = 'Tab strip and toolbar'; info = "Oxide's tabs, address bar and buttons"; }
    else if (p.kind === 'Pages') { name = 'Page content'; info = p.pages.length ? p.pages.map(esc).join(', ') : 'Parts of pages from other sites, such as embedded videos, ads or sign-in boxes'; }
    return '<tr><td>' + esc(name) + '<div class="tm-sub">' + info + '</div></td><td class="n">' + tmFmt(p.bytes) +
      '</td><td class="n">' + tmCpu(p.cpu) + '</td><td class="n muted">' + p.pid + '</td></tr>';
  }).join('');
}

async function tmLoad() {
  act('refresh_processes');
  let r;
  try { r = await (await fetch('/memory.json', { cache: 'no-store' })).json(); } catch (e) { return; }
  document.getElementById('tm-mem').textContent = tmFmt(r.total);
  document.getElementById('tm-cpu').textContent = tmCpu(r.cpu);
  document.getElementById('tm-tabs').textContent = r.tabs.length;
  document.getElementById('tm-procs').textContent = r.rows.length;
  const lim = document.getElementById('tm-limit');
  if (r.limit) {
    const pct = Math.min(100, r.total / r.limit * 100);
    lim.innerHTML = 'RAM limit ' + tmFmt(r.limit) + ' · ' + pct.toFixed(0) + '% used' +
      '<div class="tm-bar' + (pct >= 90 ? ' warn' : '') + '"><div style="width:' + pct + '%"></div></div>';
  } else {
    lim.innerHTML = 'No RAM limit set. <a href="/settings">Set one in Settings</a> to keep Oxide under a memory budget.';
  }
  tmTabs(r);
  tmProcs(r);
}
document.addEventListener('click', e => {
  const b = e.target.closest('button[data-a]');
  if (b) { act(b.dataset.a, { id: +b.dataset.id }); setTimeout(tmLoad, 400); }
});
tmLoad(); setInterval(tmLoad, 2000);
"#,
    )
}

fn downloads(ctx: &PageContext) -> String {
    let items: Vec<_> = ctx
        .downloads
        .iter()
        .rev()
        .map(|d| json!({"url": d.url, "path": d.path, "state": d.state, "time": d.time}))
        .collect();
    let body = r#"<main><h1>Downloads</h1>
<div style="display:flex; gap:10px; margin-bottom:14px">
  <button onclick="act('open_folder', {which:'downloads'})">Open Downloads folder</button>
  <button class="danger" id="clear">Clear list</button>
</div>
<div class="card" id="list"></div></main>"#;
    let script = format!(
        r#"const items = {};
const name = p => p.split(/[\\/]/).pop();
document.getElementById('list').innerHTML = items.length ? items.map((d, i) => `<div class="row">
  <div class="grow"><div class="title">${{esc(name(d.path) || d.url)}}</div>
  <div class="sub">${{esc(d.state === 'Done' ? new Date(d.time*1000).toLocaleString() : d.state)}} · ${{esc(d.url)}}</div></div>
  ${{d.state === 'Done' ? `<button data-open="${{i}}">Open</button><button data-show="${{i}}">Show in folder</button>` : ''}}
</div>`).join('') : '<p class="muted">Files you download show up here.</p>';
document.getElementById('list').addEventListener('click', e => {{
  const t = e.target.dataset;
  if (t.open) act('open_download', {{path: items[t.open].path}});
  if (t.show) act('show_download', {{path: items[t.show].path}});
}});
document.getElementById('clear').addEventListener('click', () => act('clear_downloads'));
if (items.some(d => d.state === 'Downloading')) setTimeout(() => location.reload(), 1500);"#,
        script_json(&json!(items))
    );
    page("Downloads", body, &script)
}

fn import(ctx: &PageContext) -> String {
    let profiles = crate::importer::detect();
    let status = if ctx.import.running {
        "<div class=\"card\"><b>Importing…</b> This can take a few seconds.</div>".to_string()
    } else if !ctx.import.messages.is_empty() {
        format!(
            "<div class=\"card\">{}</div>",
            ctx.import.messages.iter().map(|m| format!("<p>{}</p>", escape(m))).collect::<String>()
        )
    } else {
        String::new()
    };
    let cards: String = if profiles.is_empty() {
        "<div class=\"card muted\">No other browsers with bookmarks, history or extensions were found on this PC.</div>".into()
    } else {
        profiles
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let bookmarks = match p.bookmark_count {
                    Some(n) => format!("Bookmarks ({n})"),
                    None => "Bookmarks".into(),
                };
                let extensions = match p.kind {
                    crate::importer::Kind::Firefox => "<p class=\"muted\">Firefox add-ons are built for Firefox and can't run in Oxide. \
                        Most have a Chrome version you can add from the Chrome Web Store.</p>".to_string(),
                    _ if p.extensions.is_empty() => String::new(),
                    _ => format!(
                        "<p><b>Extensions</b></p>{}",
                        p.extensions
                            .iter()
                            .map(|e| format!(
                                "<label style=\"display:block; margin:4px 0\"><input type=\"checkbox\" class=\"ext\" value=\"{}\"{}> {}{}</label>",
                                escape(&e.id),
                                // A profile can hold old themes; only the one in use is ticked.
                                if !e.is_theme || e.active_theme { " checked" } else { "" },
                                escape(&e.name),
                                if e.is_theme {
                                    if e.active_theme { " <span class=\"muted\">(theme, in use)</span>" } else { " <span class=\"muted\">(theme)</span>" }
                                } else { "" }
                            ))
                            .collect::<String>()
                    ),
                };
                format!(
                    r#"<div class="card" data-dir="{dir}" id="p{i}">
  <h2 style="margin-top:0">{browser} <span class="muted" style="font-weight:400">— {name}</span></h2>
  <label style="display:block; margin:4px 0"><input type="checkbox" class="bm" checked> {bookmarks}</label>
  <label style="display:block; margin:4px 0"><input type="checkbox" class="hist" checked> History</label>
  {extensions}
  <p><button class="go" data-card="p{i}">Import from {browser}</button></p>
</div>"#,
                    dir = escape(&p.dir.to_string_lossy()),
                    browser = escape(&p.browser),
                    name = escape(&p.name),
                )
            })
            .collect()
    };
    let body = format!(
        r#"<main><h1>Bring your stuff over</h1>
<p>Oxide found these browsers on your PC. Pick what to import: bookmarks, history and extensions.
   Extension settings start fresh.</p>
<p class="muted">Browsers lock their saved passwords to themselves, so passwords come over through an export file:
   see <a href="/passwords">Passwords</a>.</p>
{status}
{cards}
<p><button onclick="act('skip_import')">Not now</button></p>
</main>"#
    );
    let running = if ctx.import.running { "setTimeout(() => location.reload(), 1200);" } else { "" };
    let script = format!(
        r#"document.querySelectorAll('.go').forEach(b => b.addEventListener('click', () => {{
  const card = document.getElementById(b.dataset.card);
  act('import', {{
    profile: card.dataset.dir,
    bookmarks: card.querySelector('.bm').checked,
    history: card.querySelector('.hist').checked,
    extensions: [...card.querySelectorAll('.ext:checked')].map(c => c.value),
  }});
}}));
{running}"#
    );
    page("Import", &body, &script)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_resolution() {
        let s = "https://www.google.com/search?q=%s";
        assert_eq!(resolve_input("example.com", s), "https://example.com");
        assert_eq!(resolve_input("rust lang", s), "https://www.google.com/search?q=rust+lang");
        assert_eq!(resolve_input("http://x.org/a", s), "http://x.org/a");
        assert_eq!(resolve_input("localhost:3000", s), "http://localhost:3000");
        assert_eq!(resolve_input("oxide://history", s), format!("{INTERNAL_PREFIX}history"));
        assert_eq!(display_url(&format!("{INTERNAL_PREFIX}history")), "oxide://history");
        assert_eq!(display_url(HOME), "");
    }
}

/// The side bar and its drawer (served at /sidebar).
pub const SIDEBAR_HTML: &str = include_str!("sidebar.html");

/// Glass: the wallpaper layer behind the pages (served at /glass-backdrop).
pub const GLASS_BACKDROP_HTML: &str = include_str!("glass-backdrop.html");

/// The download panel that drops down under the toolbar's download button (served at /downloads-panel).
pub const DOWNLOAD_PANEL_HTML: &str = r##"<!doctype html>
<html><head><meta charset="utf-8"><style>
  * { box-sizing: border-box; }
  html, body { margin: 0; height: 100%; background: #202228; color: #e8e8ec; font: 13px "Segoe UI", system-ui, sans-serif;
               overflow: hidden; user-select: none; }
  body { border: 1px solid #3a3d48; border-radius: 10px; display: flex; flex-direction: column; }
  header { display: flex; align-items: center; padding: 10px 12px 6px 14px; font-weight: 600; font-size: 14px; }
  header span { flex: 1; }
  header button { background: none; border: 0; color: #aab; font-size: 15px; cursor: pointer; border-radius: 6px; width: 26px; height: 26px; }
  header button:hover { background: #2d3038; color: #fff; }
  #list { flex: 1; overflow-y: auto; padding: 0 6px; }
  .row { display: flex; gap: 10px; align-items: center; padding: 8px; border-radius: 8px; cursor: default; }
  .row.done { cursor: grab; }
  .row.dragging { opacity: .55; transform: scale(.98); transition: .12s; }
  .row { transition: background-color .15s, transform .15s, opacity .15s; }
  .row.new { animation: in .42s cubic-bezier(.25,1.3,.4,1); }
  .row.finished { animation: finish 1.2s ease; }
  @keyframes finish { 0% { background: rgba(70,200,130,.22); } 100% { background: transparent; } }
  .row .icon { transition: transform .25s cubic-bezier(.3,1.6,.5,1); }
  .row.done:hover .icon { transform: scale(1.08) rotate(-3deg); }
  .row:active:not(.dragging) { transform: scale(.985); }
  /* The panel drops open from the download button. */
  body.pop { animation: pop .26s cubic-bezier(.2,1.1,.35,1); transform-origin: 90% 0; }
  @keyframes pop { from { opacity: 0; transform: translateY(-8px) scale(.96); } to { opacity: 1; transform: none; } }
  @media (prefers-reduced-motion: reduce) { body.pop, .row.new, .row.finished { animation: none !important; } }
  .row:hover { background: #2a2d35; }
  .row.done { cursor: pointer; }
  .icon { width: 34px; height: 34px; border-radius: 8px; background: #2d3240; display: grid; place-items: center; flex: none; font-size: 11px;
          font-weight: 700; color: #9fb4ff; letter-spacing: .02em; }
  .row.failed .icon { background: #3b2629; color: #ff8a8a; }
  .row.done .icon { background: #23352d; color: #7ee0a8; }
  .info { flex: 1; min-width: 0; }
  .name { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .row.missing .name { text-decoration: line-through; opacity: .6; }
  .sub { color: #9a9cab; font-size: 12px; margin-top: 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .bar { height: 4px; background: #34374a; border-radius: 2px; margin-top: 6px; overflow: hidden; }
  .bar div { height: 100%; background: #6d8bff; border-radius: 2px; transition: width .3s; }
  .bar.unknown div { width: 30% !important; animation: slide 1.1s linear infinite; }
  .acts { display: flex; gap: 2px; flex: none; }
  .acts button { background: none; border: 0; color: #b9bccb; cursor: pointer; border-radius: 6px; padding: 5px 7px; font: inherit; font-size: 12px; }
  .acts button:hover { background: #363a46; color: #fff; }
  footer { border-top: 1px solid #30333d; padding: 8px 14px; }
  footer a { color: #8fa8ff; cursor: pointer; text-decoration: none; }
  footer a:hover { text-decoration: underline; }
  .empty { color: #9a9cab; padding: 18px 8px; text-align: center; }
  @keyframes in { from { opacity: 0; transform: translateY(-10px) scale(.97); } to { opacity: 1; transform: none; } }
  @keyframes slide { from { transform: translateX(-100%); } to { transform: translateX(340%); } }
</style></head><body>
<header><span>Recent downloads</span><button id="close" title="Close">✕</button></header>
<div id="list"></div>
<footer><a id="all">See all downloads</a></footer>
<script>
const send = (t, extra) => window.ipc.postMessage(JSON.stringify(Object.assign({ t }, extra || {})));
const esc = s => String(s).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
const size = b => b >= 1073741824 ? (b / 1073741824).toFixed(1) + ' GB' : b >= 1048576 ? (b / 1048576).toFixed(1) + ' MB' : b >= 1024 ? Math.round(b / 1024) + ' KB' : b + ' B';
const seen = {};      // id → [time, bytes], for download speed
let timer = null, hideTimer = null, hovering = false, opened = Date.now();

// One download's parts, so a row can be updated in place instead of rebuilt (rebuilding made rows jump).
function parts(d) {
  const ext = (d.name.match(/\.([a-z0-9]{1,4})$/i) || [, 'FILE'])[1].toUpperCase();
  let sub = '', pct = -1;
  if (d.state === 'Downloading') {
    const now = Date.now(), prev = seen[d.id];
    let speed = '';
    if (prev && now > prev[0]) { const bps = (d.received - prev[1]) * 1000 / (now - prev[0]); if (bps > 0) speed = ' · ' + size(bps) + '/s'; }
    if (!prev || now - prev[0] > 900) seen[d.id] = [now, d.received];
    sub = d.total ? `${size(d.received)} of ${size(d.total)}${speed}` : `${size(d.received)}${speed}`;
    pct = d.total ? Math.min(100, d.received * 100 / d.total) : 0;
  } else if (d.state === 'Done') {
    sub = d.exists ? `${d.total ? size(d.total) + ' · ' : ''}${esc(d.host || 'Done')}` : 'Deleted or moved';
  } else {
    sub = 'Failed';
  }
  const cls = d.state === 'Done' ? (d.exists ? 'done' : 'missing') : d.state === 'Failed' ? 'failed' : 'busy';
  return { ext, cls, sub, pct, known: !!d.total, canShow: d.state === 'Done' && d.exists };
}
// The row's fixed layout; while it downloads only the text under the name and the bar change.
function shell(d, p) {
  const bar = p.pct >= 0 ? `<div class="bar ${p.known ? '' : 'unknown'}"><div style="width:${p.pct}%"></div></div>` : '';
  const acts = p.canShow ? `<div class="acts"><button data-a="dl_show" title="Show in folder">📁</button></div>` : '';
  return `<div class="icon">${esc(p.ext)}</div><div class="info"><div class="name">${esc(d.name || 'Download')}</div>
    <div class="sub">${p.sub}</div>${bar}</div>${acts}`;
}
let lastJson = '';
async function load() {
  let list;
  try { list = await (await fetch('/downloads.json', { cache: 'no-store' })).json(); } catch (e) { return; }
  const json = JSON.stringify(list);
  if (json === lastJson && !list.some(d => d.state === 'Downloading')) return; // nothing changed
  lastJson = json;
  const box = document.getElementById('list');
  if (!list.length) { box.innerHTML = '<div class="empty">No downloads yet</div>'; return; }
  const empty = box.querySelector('.empty'); if (empty) empty.remove();
  // Each row's key. Older Oxide versions could save the same id twice, so a repeat gets the time added.
  const seen = new Set();
  const keys = list.map(d => {
    let k = String(d.id || d.path);
    if (seen.has(k)) k += '@' + d.time + '@' + d.path;
    seen.add(k);
    return k;
  });
  box.querySelectorAll('.row').forEach(el => { if (!keys.includes(el.dataset.key)) el.remove(); });
  list.forEach((d, i) => {
    const p = parts(d);
    let el = [...box.children].find(c => c.dataset.key === keys[i]);
    if (!el) {
      // A new download: slides in once.
      el = document.createElement('div');
      el.dataset.key = keys[i];
      el.className = 'row new ' + p.cls;
      el.dataset.cls = p.cls;
      el.innerHTML = shell(d, p);
      el.addEventListener('animationend', () => el.classList.remove('new'), { once: true });
    } else if (el.dataset.cls !== p.cls) {
      // Finished or failed: redraw this row only (a finished one flashes green once).
      el.className = 'row ' + p.cls + (el.dataset.cls === 'busy' && p.cls === 'done' ? ' finished' : '');
      el.dataset.cls = p.cls;
      el.innerHTML = shell(d, p);
    } else {
      // Same state: just the numbers and the bar.
      const sub = el.querySelector('.sub');
      if (sub.innerHTML !== p.sub) sub.innerHTML = p.sub;
      const fill = el.querySelector('.bar div');
      if (fill && p.pct >= 0) fill.style.width = p.pct + '%';
    }
    el.dataset.path = d.path;
    if (box.children[i] !== el) box.insertBefore(el, box.children[i] || null);
  });
}
// Opened by Oxide. auto: a download just started, so hide again after a while unless the mouse is here.
window.rbPanelOpen = auto => {
  opened = Date.now();
  document.body.classList.remove('pop'); void document.body.offsetWidth; document.body.classList.add('pop');
  load();
  clearInterval(timer);
  timer = setInterval(load, 500);
  clearTimeout(hideTimer);
  if (auto) hideTimer = setTimeout(() => { if (!hovering) close(); }, 6000);
};
function close(refocus) { clearInterval(timer); clearTimeout(hideTimer); send('dl_panel_close', { refocus: !!refocus }); }
document.body.addEventListener('mouseenter', () => { hovering = true; clearTimeout(hideTimer); });
document.body.addEventListener('mouseleave', () => { hovering = false; });
// Clicking anywhere else closes it (not the focus change from opening it).
window.addEventListener('blur', () => { if (Date.now() - opened > 400) close(); });
window.addEventListener('keydown', e => { if (e.key === 'Escape') close(true); });
document.getElementById('close').onclick = close;
document.getElementById('all').onclick = () => send('dl_all');
// The first time it's shown the page is still loading when Oxide asks it to open, so it opens itself.
window.rbPanelOpen(location.search.includes('auto'));
// Dragging a finished download out of the list hands it to Windows as a file, like dragging it from a folder.
let press = null, dragged = false;
document.getElementById('list').addEventListener('mousedown', e => {
  const r = e.target.closest('.row.done');
  press = (e.button === 0 && r && !e.target.closest('button')) ? { r, x: e.clientX, y: e.clientY } : null;
  dragged = false;
  if (press) e.preventDefault(); // no text selection
});
window.addEventListener('mousemove', e => {
  if (!press || !(e.buttons & 1)) { press = null; return; }
  if (Math.hypot(e.clientX - press.x, e.clientY - press.y) < 6) return;
  const r = press.r; press = null; dragged = true;
  r.classList.add('dragging');
  opened = Date.now() + 60000; // dropping somewhere else takes focus; don't close mid-drag
  send('dl_drag', { path: r.dataset.path });
  setTimeout(() => r.classList.remove('dragging'), 800);
});
window.addEventListener('mouseup', () => { press = null; });
// Oxide gives the panel focus back after the drop; from then on clicking elsewhere closes it again.
window.addEventListener('focus', () => { if (opened > Date.now()) opened = Date.now() - 1000; });
document.getElementById('list').addEventListener('click', e => {
  if (dragged) { dragged = false; return; }
  const r = e.target.closest('.row'); if (!r) return;
  const b = e.target.closest('button[data-a]');
  if (b) send(b.dataset.a, { path: r.dataset.path });
  else if (r.classList.contains('done')) send('dl_open', { path: r.dataset.path });
});
</script></body></html>"##;

/// Settings → Containers: the containers and the sites that always open in one.
fn containers_section(ctx: &PageContext) -> String {
    let s = &ctx.store.settings;
    let list: Vec<_> = s.containers.iter().map(|c| json!({"id": c.id, "name": c.name, "color": c.color})).collect();
    let mut rules: Vec<_> = s.container_rules.iter().map(|(h, c)| json!({"host": h, "container": c})).collect();
    rules.sort_by(|a, b| a["host"].as_str().cmp(&b["host"].as_str()));
    format!(
        r#"<h2 id="containers">Containers</h2>
<div class="card">
  <p>Tabs in a container keep their own sign-ins, cookies and site data, apart from your other tabs. Use one to be signed in
     to two accounts on the same site side by side, or to keep shopping and banking sites away from everything else.
     Right-click the <b>+</b> button for a new container tab, or right-click a tab to move it into one.</p>
  <div id="ctrs"></div>
  <p style="margin-top:10px"><button id="ctr-add">Add container</button></p>
  <h3 style="font-size:14px;margin:18px 0 6px">Sites that always open in a container</h3>
  <p class="muted" style="margin-top:0">Set these from the padlock in the address bar: <b>Always open this site in</b>.</p>
  <div id="ctr-rules"></div>
</div>
<style>
  .ctr-row {{ display:flex; align-items:center; gap:10px; padding:6px 0; }}
  .ctr-row input[type=text] {{ flex:1; max-width:260px; }}
  .ctr-dot {{ width:14px; height:14px; border-radius:50%; flex:none; }}
  .ctr-colors {{ display:flex; gap:4px; }}
  .ctr-colors span {{ width:16px; height:16px; border-radius:50%; cursor:pointer; border:2px solid transparent; }}
  .ctr-colors span.on {{ border-color:#fff; }}
</style>
<script>
// Runs once the page's helpers (act, esc) further down have loaded.
window.addEventListener('DOMContentLoaded', function () {{
  const COLORS = {{grey:'#9aa0a6', blue:'#8ab4f8', red:'#f28b82', yellow:'#fdd663', green:'#81c995', pink:'#ff8bcb', purple:'#c58af9', cyan:'#78d9ec', orange:'#fcad70'}};
  let list = {list};
  const rules = {rules};
  const box = document.getElementById('ctrs'), rbox = document.getElementById('ctr-rules');
  const save = () => act('containers_save', {{ list }});
  function draw() {{
    box.innerHTML = list.length ? list.map((c, i) => `<div class="ctr-row" data-i="${{i}}">
      <span class="ctr-dot" style="background:${{COLORS[c.color] || '#9aa0a6'}}"></span>
      <input type="text" maxlength="40" value="${{esc(c.name)}}">
      <span class="ctr-colors">${{Object.keys(COLORS).map(k => `<span data-c="${{k}}" title="${{k}}" class="${{k === c.color ? 'on' : ''}}" style="background:${{COLORS[k]}}"></span>`).join('')}}</span>
      <button class="danger" data-del>Delete</button></div>`).join('') : '<p class="muted">No containers.</p>';
    const name = id => (list.find(c => c.id === id) || {{}}).name || '(deleted container)';
    rbox.innerHTML = rules.length ? rules.map(r => `<div class="row"><div class="grow"><div class="title">${{esc(r.host)}}</div>
      <div class="sub">Opens in ${{esc(name(r.container))}}</div></div><button class="x" title="Remove" data-host="${{esc(r.host)}}">✕</button></div>`).join('')
      : '<p class="muted">None yet.</p>';
  }}
  box.addEventListener('change', e => {{
    const row = e.target.closest('.ctr-row'); if (!row || e.target.tagName !== 'INPUT') return;
    const v = e.target.value.trim(); if (!v) {{ draw(); return; }}
    list[Number(row.dataset.i)].name = v; save();
  }});
  box.addEventListener('click', e => {{
    const row = e.target.closest('.ctr-row'); if (!row) return;
    const c = list[Number(row.dataset.i)];
    if (e.target.dataset.c) {{ c.color = e.target.dataset.c; draw(); save(); }}
    else if (e.target.hasAttribute('data-del')) {{
      if (!confirm(`Delete the ${{c.name}} container? Its tabs stay open but leave the container.`)) return;
      list.splice(Number(row.dataset.i), 1); draw(); save();
    }}
  }});
  document.getElementById('ctr-add').onclick = () => {{
    const used = list.map(c => c.color);
    const color = Object.keys(COLORS).slice(1).find(k => !used.includes(k)) || 'grey';
    list.push({{ id: 'c' + Date.now().toString(36), name: 'Container ' + (list.length + 1), color }});
    draw(); save();
    const inputs = box.querySelectorAll('input'); const last = inputs[inputs.length - 1]; if (last) {{ last.focus(); last.select(); }}
  }};
  rbox.addEventListener('click', e => {{ const h = e.target.dataset.host; if (h) act('container_rule_remove', {{ host: h }}); }});
  draw();
  if (location.hash === '#containers') setTimeout(() => document.getElementById('containers').scrollIntoView(), 50);
}});
</script>"#,
        list = script_json(&json!(list)),
        rules = script_json(&json!(rules)),
    )
}

/// Tab history: copies of the open tabs saved every few minutes, to get back tabs lost to a crash,
/// an update or closing the wrong window.
fn sessions_page(ctx: &PageContext) -> String {
    let containers: std::collections::HashMap<&str, (&str, &str)> =
        ctx.store.settings.containers.iter().map(|c| (c.id.as_str(), (c.name.as_str(), c.color.as_str()))).collect();
    let snaps: Vec<_> = ctx
        .store
        .snapshot_times()
        .into_iter()
        .take(400)
        .map(|time| {
            let snap = ctx.store.load_snapshot(time);
            let tabs: Vec<_> = snap
                .tabs
                .iter()
                .enumerate()
                .map(|(i, url)| {
                    let c = snap.containers.get(i).cloned().flatten();
                    let info = c.as_deref().and_then(|c| containers.get(c));
                    json!({"url": url, "title": snap.titles.get(i).cloned().unwrap_or_default(), "container": c,
                           "cname": info.map(|i| i.0), "ccolor": info.map(|i| i.1)})
                })
                .collect();
            json!({"time": time, "tabs": tabs})
        })
        .collect();
    let body = r#"<main><h1>Tab history</h1>
<p class="muted" style="margin-top:-10px">Oxide keeps a copy of your open tabs every few minutes and whenever you close a window,
  so tabs lost to a crash, an update or closing the wrong window can come back. Copies are kept for 60 days
  (all from the last few hours, then one an hour, then one a day). Private tabs are never kept.</p>
<div style="display:flex; gap:10px; margin-bottom:14px"><input id="q" type="search" placeholder="Search every saved session"></div>
<div id="list"></div></main>
<style>
  .snap { background: var(--panel); border: 1px solid var(--line); border-radius: 10px; margin-bottom: 10px; }
  .snap-h { display:flex; align-items:center; gap:12px; padding:10px 14px; cursor:pointer; }
  .snap-h .when { font-weight:600; min-width: 90px; }
  .snap-h .favs { display:flex; gap:4px; flex:1; min-width:0; overflow:hidden; }
  .snap-h .favs img { width:16px; height:16px; }
  .snap-b { display:none; padding: 0 14px 10px; }
  .snap.open .snap-b { display:block; }
  .snap .chev { color: var(--dim); transition: transform .15s; }
  .snap.open .chev { transform: rotate(90deg); }
  .cdot { width:9px; height:9px; border-radius:50%; display:inline-block; margin-right:6px; vertical-align:middle; }
</style>"#;
    let script = format!(
        r#"const snaps = {};
const COLORS = {{grey:'#9aa0a6', blue:'#8ab4f8', red:'#f28b82', yellow:'#fdd663', green:'#81c995', pink:'#ff8bcb', purple:'#c58af9', cyan:'#78d9ec', orange:'#fcad70'}};
const list = document.getElementById('list');
const day = t => new Date(t * 1000).toLocaleDateString(undefined, {{weekday:'long', month:'long', day:'numeric', year:'numeric'}});
const clock = t => new Date(t * 1000).toLocaleTimeString(undefined, {{hour:'numeric', minute:'2-digit'}});
const OXIDE = /^(https?:\/\/oxide\.localhost|oxide:\/\/localhost)\/([\w-]*)/;
const label = t => {{
  if (t.title) return t.title;
  const m = OXIDE.exec(t.url);
  if (m) return m[2] === '' || m[2] === 'newtab' ? 'New Tab' : m[2][0].toUpperCase() + m[2].slice(1);
  return t.url;
}};
const tabRow = (t, extra) => `<div class="row">
  <img src="${{esc(fav(t.url))}}" onerror="this.style.visibility='hidden'">
  <div class="grow"><div class="title">${{t.cname ? `<span class="cdot" title="${{esc(t.cname)}} container" style="background:${{COLORS[t.ccolor] || '#9aa0a6'}}"></span>` : ''}}${{esc(label(t))}}</div>
  <div class="sub">${{esc(t.url)}}${{extra || ''}}</div></div>
  <button data-open="${{esc(t.url)}}" data-c="${{esc(t.container || '')}}">Open</button></div>`;
function draw() {{
  const q = document.getElementById('q').value.trim().toLowerCase();
  if (!snaps.length) {{ list.innerHTML = '<p class="muted">Nothing saved yet. Oxide saves your tabs every few minutes while it runs.</p>'; return; }}
  if (q) {{
    // Every tab that matches, once, with the last time it was open.
    const seen = new Map();
    for (const s of snaps) for (const t of s.tabs) {{
      if (seen.has(t.url)) continue;
      if ((t.title || '').toLowerCase().includes(q) || t.url.toLowerCase().includes(q)) seen.set(t.url, Object.assign({{when: s.time}}, t));
    }}
    const found = [...seen.values()].slice(0, 300);
    list.innerHTML = found.length ? `<div class="card">${{found.map(t => tabRow(t, ` · last open ${{esc(day(t.when))}}, ${{esc(clock(t.when))}}`)).join('')}}</div>`
      : '<p class="muted">No saved tab matches.</p>';
    return;
  }}
  let lastDay = '', h = '';
  snaps.forEach((s, i) => {{
    const d = day(s.time);
    if (d !== lastDay) {{ h += `<h2>${{esc(d)}}</h2>`; lastDay = d; }}
    const favs = s.tabs.slice(0, 24).map(t => `<img src="${{esc(fav(t.url))}}" onerror="this.style.display='none'" title="${{esc(t.title || t.url)}}">`).join('');
    h += `<div class="snap" data-i="${{i}}"><div class="snap-h"><span class="chev">▸</span><span class="when">${{esc(clock(s.time))}}</span>
      <span class="muted" style="min-width:70px">${{s.tabs.length}} tab${{s.tabs.length === 1 ? '' : 's'}}</span><span class="favs">${{favs}}</span>
      <button data-restore="${{s.time}}">Open all</button><button class="x" title="Forget this copy" data-del="${{s.time}}">✕</button></div>
      <div class="snap-b">${{s.tabs.map(t => tabRow(t)).join('')}}</div></div>`;
  }});
  list.innerHTML = h;
}}
document.getElementById('q').addEventListener('input', draw);
list.addEventListener('click', e => {{
  const b = e.target.closest('button');
  if (b && b.dataset.open) {{ act('session_open', {{url: b.dataset.open, container: b.dataset.c}}); return; }}
  if (b && b.dataset.restore) {{ act('session_restore', {{time: Number(b.dataset.restore)}}); return; }}
  if (b && b.dataset.del) {{ act('session_delete', {{time: Number(b.dataset.del)}}); return; }}
  const head = e.target.closest('.snap-h'); if (head) head.parentElement.classList.toggle('open');
}});
draw();"#,
        script_json(&json!(snaps))
    );
    page("Tab history", body, &script)
}
