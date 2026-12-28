// Oxide Browser's Crunchyroll helper: gets videos playing that stop at "KAT-6007" and similar codes.
//
// Crunchyroll's player picks its copy protection from the browser's name. On Edge (which Oxide's engine says it is)
// it asks for the Edge version of a video and tries PlayReady first, and on some PCs that fails. On Chrome it asks
// for the Chrome version and uses Widevine. Both are Crunchyroll's own supported routes and Oxide has both, so this
// takes the Chrome one. If the player still shows an error code, it changes to the other route and reloads, once.
(function () {
  if (location.hostname !== 'www.crunchyroll.com') return;
  if (window.__oxideCrInit) return;
  Object.defineProperty(window, '__oxideCrInit', { value: true });

  const KEY = 'oxide_cr_route', TRIED = 'oxide_cr_tried';
  const get = (s, k) => { try { return s().getItem(k); } catch (e) { return null; } };
  const put = (s, k, v) => { try { s().setItem(k, v); return true; } catch (e) { return false; } };
  const local = () => window.localStorage, session = () => window.sessionStorage;

  const route = get(local, KEY) === 'edge' ? 'edge' : 'chrome';
  if (route === 'chrome') {
    const real = Object.getOwnPropertyDescriptor(Navigator.prototype, 'userAgent');
    if (real && real.get && real.configurable) {
      Object.defineProperty(Navigator.prototype, 'userAgent', {
        configurable: true, enumerable: real.enumerable,
        get() {
          const ua = real.get.call(this);
          // Cloudflare's "checking your browser" page compares this with what the engine sent: leave it alone there.
          return window._cf_chl_opt ? ua : ua.replace(/ Edg\/[\d.]+/, '');
        },
      });
    }
  }

  // The player's error screen shows its code as "KAT-6007". Too many streams at once has no such code.
  const WAIT = 10 * 60 * 1000;
  let done = false;
  function check() {
    if (done || !/\/watch\//.test(location.pathname)) return;
    let code = null;
    for (const el of document.querySelectorAll('[data-testid="error-overlay"], [class*="kat:"]')) {
      const m = /KAT-\d{3,5}/.exec(el.textContent || '');
      if (m) { code = m[0]; break; }
    }
    if (!code) return;
    done = true;
    const last = Number(get(session, TRIED)) || 0;
    if (Date.now() - last < WAIT) return; // the other route was just tried too
    const other = route === 'chrome' ? 'edge' : 'chrome';
    if (!put(session, TRIED, String(Date.now())) || !put(local, KEY, other)) return;
    console.info('Oxide: Crunchyroll showed ' + code + '; trying again the ' + other + ' way');
    location.reload();
  }
  setInterval(check, 1500);
})();
