# Oxide Browser

A tabbed web browser for Windows written in Rust. Pages are drawn by WebView2 (the engine inside Microsoft Edge),
so real sites work. The tabs, address bar and buttons are the browser's own.

**Download:** get `OxideBrowserSetup.exe` from the [latest release](https://github.com/maddreer/oxide-browser/releases/latest) (Windows 10/11, 64-bit).
It installs for your user only (no admin needed) and adds Start menu and desktop shortcuts. Windows may warn about an
unknown publisher because the installer isn't code-signed.

## Built on

- **Rust**: the whole browser, its internal pages and the installer
- **Microsoft Edge WebView2**: the Chromium engine that draws web pages, kept up to date by Windows
- **[wry](https://github.com/tauri-apps/wry) and [tao](https://github.com/tauri-apps/tao)**: Rust libraries for the WebView2 web views and the window
- **[adblock-rust](https://github.com/brave/adblock-rust)** (Brave's ad-blocking engine) with the EasyList, EasyPrivacy, Peter Lowe and uBlock filter lists
- **Windows APIs** through the `windows` and `webview2-com` crates, including DPAPI for password encryption
- **SQLite** ([rusqlite](https://github.com/rusqlite/rusqlite)), to import history and bookmarks from other browsers
- **[Open-Meteo](https://open-meteo.com/)**: weather on the new tab page
- **[SponsorBlock](https://sponsor.ajay.app)**: skip segments for YouTube videos. Its data is CC BY-NC-SA 4.0. Oxide's lookup
  is adapted from [Stream Tube Desktop](https://github.com/Avaneesh-Inamdar/Stream-Tube-Desktop) by Avaneesh Inamdar
  (MIT License; its copyright and license notice is kept in `src/sponsorblock.rs`)
- **Netflix ad skipping** uses the same approach as [Streaming Enhanced](https://github.com/Dreamlinerm/Netflix-Prime-Auto-Skip)
  by Dreamliner (watch Netflix's ad countdown, then mute and speed up). Oxide's code is its own (`src/netflix.js`).

## Features

- **Container tabs**: tabs in a container keep their own sign-ins, cookies and site data, apart from your other tabs.
  Be signed in to two accounts on the same site side by side, or keep banking and shopping sites away from everything
  else. Right-click the **+** button for a new Personal, Work, Banking or Shopping tab (container tabs have a colored line
  along the top), right-click a tab to move it into one, or set a site to always open in a container from the padlock
  menu. Links opened from a container tab stay in it, and extensions work in every container. Manage them in
  Settings → Containers.
- **Tab history**: Oxide saves a copy of your open tabs every few minutes, whenever you close a window and each time it
  starts, so tabs lost to a crash, an update or closing the wrong window can come back. `oxide://sessions` lists the
  saved copies by date: **Open all** brings a whole session back (containers included), and one search box looks
  through every copy. Kept for 60 days; private tabs are never saved.
- **Command bar** (Ctrl+K): type a command (new container tab, screenshot, reader mode, pin, mute, split screen,
  zoom, developer tools, any Oxide page or setting…), part of a tab's name to switch to it, a bookmark or a page from
  your history, or anything else to search the web.
- **Forge tab animations**: a new tab's slot opens and the **+** button fires a glowing ember into it, which lands
  with a burst of sparks as the tab lights up orange and cools to blue. A closed tab flashes and breaks into embers
  that drift away. (Skipped when Windows' animation effects are turned off.)
- **YouTube settings chip**: on YouTube, a chip next to the address bar shows the state at a glance by its color:
  red when YouTube ads are blocked, gold when YouTube ad blocking is off (Premium, or the ad blocker switched off for
  YouTube), fading into green when SponsorBlock skips sponsors. Click it for YouTube settings: "I pay for YouTube
  Premium", SponsorBlock on or off, and what it skips.
- **Video enhancer (WideGlide) built in**: move the mouse over a video for a bar with Fill, Screen, Motion, Glow,
  Picture and Presets (Alt+Shift+Z fill, Alt+Shift+X settings, Alt+Shift+F smooth motion, Alt+Shift+G glow).
  Comes with Oxide, nothing to install; switch it off in Settings > Video enhancer (that disables it and keeps its
  settings). Each version is written once to its own folder (`builtin\wideglide\<version>` in Oxide's data folder)
  and loaded at startup; an update loads the new folder and removes the old copy. Problems go to `oxide.log`.
- **Experimental: AI motion**: Settings > Experimental > AI motion (WideGlide), off by default. Smooth motion's
  in-between frames come from RIFE, an AI frame-interpolation model, running on the graphics card through WebGPU,
  for less ghosting. The picture runs one more video frame behind than normal smooth motion. If the card can't run
  it, WideGlide falls back to its normal smooth motion. RIFE (MIT) is by hzwer (github.com/hzwer/ECCV2022-RIFE),
  the ONNX export is from vs-mlrt, and it runs in ONNX Runtime Web (MIT, Microsoft); see
  `extensions/wideglide/ai/NOTICE.txt`.
  On an NVIDIA GeForce RTX 30-series card or newer (with a driver that supports CUDA 13), Oxide runs RIFE natively
  instead, with NVIDIA TensorRT for RTX, at 1280x768 (about 11 ms a frame on an RTX 5070 Ti; the model takes the frames as bytes and does its own conversions on the GPU, and oxide.log shows where each frame's time goes). Nothing to choose:
  Oxide reads the card through the NVIDIA driver's nvml.dll and, only on a supported card, downloads Microsoft's
  ONNX Runtime and NVIDIA's TensorRT for RTX plug-in once from PyPI (about 120 MB, checked against SHA-256s in
  `src/ai_native.rs`) into `%LOCALAPPDATA%\OxideBrowser\ai`. A pill in the toolbar shows the download and set-up.
  Resolution (in the toolbar pill's panel): Auto, Full (the video's own size, rounded up to multiples of 128, up to
  3840x2176), High (1280x768), Medium (1024x640) or Low (640x384). Auto steps between them while playing, never above
  the video's own size, keeping each frame under 70% of the video's frame time; a new size compiles in the background
  while the current one keeps working. On an RTX 5070 Ti: Low 4 ms, 896x512 6 ms, Medium 8 ms, High 10 ms a frame.
  Frames and motion maps pass through a WebView2 shared buffer (`src/ai_bridge.js`, `src/ai_host.rs`), per frame,
  so embedded players (iframes, nested ones too) get it as well, and a player's frames never pass through the
  page around it. While frames flow, the toolbar shows "AI motion ● N ms". DRM-protected video (Netflix, most
  Crunchyroll) can't be read by any page or extension, so it gets no AI motion.
- **WideGlide keeps its id across updates**: its manifest has a fixed public key, so each new version updates the
  loaded copy in place and its settings stay.
- **Bookmarks bar**: a row of your bookmarks under the address bar. Switch it on in the side bar's Customize panel, in
  Settings or with Ctrl+Shift+B. Off by default.
- **Dark mode for every site**: one switch in the side bar's Customize panel. Sites with a dark theme of their own
  switch to it; light sites without one get their white turned dark grey and their text made light (pictures and
  colours stay as they are).
- **Glass**: web pages' backgrounds turn into glass, so your desktop wallpaper shows through. Pick **Clear** (sharp)
  or **Frosted** (blurred) in the side bar's Customize panel. Oxide draws your wallpaper behind its pages, lined up
  with where it sits on your desktop: each monitor's Windows wallpaper, or what Wallpaper Engine shows (video
  wallpapers play; scenes show their preview picture). Dark text on glass turns light with a soft shadow, or stays
  dark with a white glow; a slider sets how clear the glass is. With **Dark pages too** on, dark-mode sites (YouTube,
  Discord, Reddit…) turn their black into glass instead of their white, so their white buttons keep their shape, and
  video players stay black. Pictures, videos and coloured parts of pages stay as
  they are. Switches on and off instantly.
- **If Netflix or other video crashes the graphics driver** (reported on NVIDIA RTX 50 cards above all; the screen
  freezes or goes black), Settings > Experimental has two switches. Both need a restart of Oxide:
  - **Decode video on the processor, not the graphics card**: the one that stopped the freezes on the RTX 5070 Ti Oxide
    is developed on (driver 621.47). For every site; uses more processor and power. Off by default.
  - **GPU crash fix**: starts the engine without PlayReady and hardware decryption, so Netflix and others use Widevine
    instead (up to 1080p or lower, no 4K). On its own it was not enough on that same card. On by default on GeForce
    RTX 50 cards; also in the Netflix chip's menu.

  Settings also shows the card and driver version, and oxide.log notes them with both switches at every start.
- **Gmail loads properly after a restart**: WebView2 has an open bug that can leave a site's service worker starting for
  ever when requests are being filtered (Gmail then says "Not connected"). Oxide notices within a few seconds and
  restarts the worker.
- **Crunchyroll helper**: Crunchyroll gives Edge-type browsers PlayReady copy protection first, which fails on some PCs
  ("KAT-6007"). Oxide takes Crunchyroll's Chrome route (Widevine) instead, and if the player still shows an error code it
  switches to the other route and reloads once.
- **Netflix helper** (for the ads plan): a Netflix chip appears next to the address bar on Netflix. While Netflix's
  ad countdown shows, Oxide plays the ad muted, hidden and at 3× speed (ads are part of Netflix's video stream, so
  they can't be blocked outright), then puts sound, speed and picture back. It also closes the ad shown when you
  pause, can press "Skip intro" / "Skip recap" for you, and answers "Are you still watching?".
- **Black YouTube Shorts fix themselves**: if a Short is still black a few seconds after it comes up, Oxide presses
  play for it, and if that doesn't help, reloads it once.
- **SponsorBlock built in**: jumps past sponsor reads and self-promotion in YouTube videos (and, if you choose, intros,
  endcards, "like and subscribe" reminders, recaps, filler and non-music parts of music videos), using the
  [SponsorBlock](https://sponsor.ajay.app) community database. A note says what was skipped, with **Undo**, and the
  segments are marked in color on the progress bar. Like sponsors? Switch SponsorBlock off in the YouTube settings chip
  next to the address bar. Works with or without YouTube Premium. The lookup is private:
  Oxide sends SponsorBlock only the first 4 characters of a hash of the video's id, never which video you watch.
- **Side bar** (Opera GX-style) down the left of the window, with live RAM use. Its drawer slides out with
  **Proxy & VPN** (pick a mode, check your IP), **Performance** (a RAM gauge, memory saver, RAM limiter and
  "Sleep background tabs now"), **Themes** (preview cards, one click to apply) and **Updates**. Hide or show it
  with the little arrow at the left end of the toolbar.
- **Download indicator** like Chrome: the download button bounces when a download starts, shows a progress ring
  while files download, and flashes green (or red) when they finish. A panel drops down under it with recent
  downloads, live progress and speed; click a finished one to open it, or the folder icon to show it in its folder.
- **Padlock and site info**: the address bar shows whether a site is secure. Click the padlock to see and change what the
  site may use (camera, microphone, location, notifications…), clear its cookies, or install it as an app.
- **Site permissions** (Settings → Site permissions): everything you've allowed or blocked, for every site.
- **Pinned tabs and tab muting**: right-click a tab to pin it or open it in split screen; click the speaker on a tab to mute it.
- **Split screen**: two tabs side by side; drag the gap between them to resize.
- **Tab previews**: hover a tab to see a picture of its page.
- **Zoom badge**: shows the zoom level when a page isn't at 100%; Oxide remembers it for each site.
- **Password generator**: suggests a strong password on sign-up forms and saves it right away.
- **Install a site as an app**: opens in its own window with its own taskbar button and a Start menu shortcut.
- **Autoplay blocking**: videos don't start playing with sound until you click on the page (Settings).
- **Share**: copy the link, email it, or scan a QR code to open the page on your phone.
- **Tab groups**: right-click a tab → *Add tab to new group*. Name and color it, click its chip to fold it up, drag tabs in and out.
- **Tab search**: the ⌄ button at the right of the tab strip (or Ctrl+Shift+A) lists every open tab in every window, with a search box.
- **Reader mode**: the book icon in the address bar shows just the article, in dark, sepia or light, with adjustable text size.
- **Translate**: the translate icon in the address bar shows the page through Google Translate in your language; click it again for the original.
- **Screenshots**: the camera button saves the visible area or the full page to your Downloads folder.
- **Autofill**: save addresses and payment cards (Settings → Addresses and payment cards). Card numbers are encrypted with your Windows account; security codes are never saved.
- **Profiles**: the round button at the right of the toolbar. Each profile has its own cookies, history, bookmarks, passwords and extensions, and opens in its own window.
- **Drag downloads out**: drag a finished file from the download list into a folder, onto the desktop or into another app.
- **Address bar completion** like Chrome: type the start of a site you use (`yo`) and it fills in the rest
  (`youtube.com`), so Enter goes straight there. Sites you visit most rank first, then bookmarks and well-known
  sites. Backspace removes the completion to search for what you typed.
- Tabs (Ctrl+T new, Ctrl+W close, Ctrl+Tab / Ctrl+Shift+Tab switch, middle-click a tab to close it)
- **Windows and tab dragging**: drag a tab along the strip to reorder it, drag it off the strip to open it in its own
  window, or drop it on another Oxide window's tabs to move it there. The page moves without reloading (videos keep
  playing). Ctrl+N opens a new window.
- Address bar that also searches (Ctrl+L), back / forward / reload / home, F12 developer tools
- Bookmarks (★ or Ctrl+D) and history, with pages at `oxide://bookmarks` and `oxide://history`
- **Built-in ad blocker** using Brave's `adblock` engine with EasyList, EasyPrivacy, Peter Lowe's list and the uBlock filters.
  It blocks ad and tracker requests before they're sent and hides leftover ad boxes on pages.
  The shield shows how many requests were blocked; click it to turn blocking off for one site.
  YouTube's playback-quality reports are always let through: since May 2026 YouTube answers blocked ones with
  "An error occurred. Please try again later" (they report buffering and resolution, not what you watch).
- **Extensions from the Chrome Web Store**: open an extension's store page and click **Add to Oxide Browser**
  next to the address bar (or paste the store link on `oxide://extensions`). It's downloaded from Google, unpacked
  into the extensions folder and loaded right away. `oxide://extensions` lists them, with On/Off and Remove.
  Unpacked extension folders you copy into the extensions folder load on the next start.
- **YouTube ad blocker**: removes the ad data from YouTube's player responses before the player schedules an ad,
  skips any ad that still slips through, and hides ad boxes. Turn it off with "I pay for YouTube Premium" in the
  YouTube settings chip next to the address bar, or in Settings. (Technique as documented by [AdPrune](https://github.com/achintha-ekanayake/AdPrune), MIT;
  Oxide's code is its own.) Note: YouTube's Terms of Service don't allow ad blocking.
- **Import from other browsers**: on first start (and from Settings) Oxide finds Chrome, Edge, Brave, Opera, Vivaldi
  and Firefox profiles and imports bookmarks, history and Chrome-style extensions. Passwords aren't imported.
- **Password manager**: offers to save logins when you sign in, suggests them when you click a login box (a password
  is only given to the page after you click an account), and keeps them encrypted with Windows DPAPI under your
  Windows account. `oxide://passwords` lists them, with Show / Copy / Delete and CSV import from Chrome, Edge or Firefox.
- **Chrome-style window**: no separate Windows title bar; the tab strip is the title bar, with Oxide's own
  minimize / maximize / close buttons. Drag the empty space next to the tabs to move the window, double-click it to maximize.
- **Chrome themes**: open a theme on the Chrome Web Store and click **Add to Oxide Browser**, or import your Chrome theme.
  Oxide paints its tab strip, toolbar, address bar, bookmarks bar and New Tab page with the theme's colors and images.
  Switch or remove themes in Settings → Theme.
- **Clock and weather** on the New Tab page. Weather comes from Open-Meteo (free, no account). The location is the
  city you set in Settings → New Tab page, or else roughly worked out from your internet connection (GeoJS).
- **RAM limiter** (like Opera GX): set a memory limit in Settings. When Oxide goes over it, the least recently used
  background tabs go to sleep; with "hard limit" on, tabs are unloaded completely if that isn't enough and reload
  when clicked. The toolbar shows usage against the limit and turns orange near it.
- **Proxy & VPN** (Settings): follow Windows' proxy settings and any VPN app (default), go direct, use your own
  HTTP / HTTPS / SOCKS5 proxy, or route through Tor. WebRTC leak protection keeps your real IP hidden while a proxy
  is on, and "Check my IP address" shows what sites see. Changes apply after a one-click restart that reopens your tabs.
- **SmartScreen**: Microsoft Defender SmartScreen warnings for phishing and malware sites and downloads are on
  (the wry library turns them off by default; Oxide turns them back on). It can be switched off in Settings.
- **Automatic updates**: Oxide checks its GitHub releases when it starts and every few hours. When there's a new
  version a bar offers **Update now**, **What's new**, **Skip this version** or **Later**; nothing installs without asking.
  The download is checked against GitHub's SHA-256 fingerprint, then Oxide updates and reopens your tabs.
  Settings → Updates shows the version, has "Check for updates", and can turn automatic checks off.
- **Task manager** (Shift+Esc, or click the memory figure in the toolbar): every tab with its status (open, running,
  sleeping, unloaded, playing sound), memory and CPU, with buttons to go to, sleep or close it; running extensions;
  and Oxide's own processes explained in plain words. The total includes every process, so it matches Windows.
- **Memory saver**: background tabs drop to low memory right away and go to sleep after 10 minutes unused
  (2 minutes on "Maximum", for low-end PCs). They wake when clicked; tabs playing sound never sleep.
- Settings at `oxide://settings`: ad blocker on/off, update lists, your own filter rules, search engine, clear site data

## Install

Download `OxideBrowserSetup.exe` from the [latest release](https://github.com/maddreer/oxide-browser/releases/latest) and run it. It installs Oxide for your Windows account (no administrator rights),
adds Start menu and desktop shortcuts and registers Oxide with Windows so you can make it your default browser
(Oxide Settings → Default browser). Uninstall it from Windows Settings → Apps → Installed apps.

## Everyday shortcuts

Ctrl+K command bar · Ctrl+T new tab · Ctrl+N new window · Ctrl+Shift+N private tab · Ctrl+W close · Ctrl+Shift+T reopen closed tab · Ctrl+Tab / Ctrl+1–9 switch tabs ·
Ctrl+L address bar · Ctrl+F find · Ctrl+D bookmark · Ctrl+Shift+B bookmarks bar · Ctrl+H history · Ctrl+J downloads ·
Ctrl+plus / minus / 0 zoom · F11 fullscreen · F12 developer tools · Ctrl+P print · Shift+Esc task manager

## Where your data lives

`%LOCALAPPDATA%\OxideBrowser`: settings, bookmarks, history, filter lists (`filters\`),
extensions (`extensions\`), Tab history's saved sessions (`sessions\`) and the WebView2 profile with cookies and
cache (`webview\`; each container has its own profile in there).

## Your own ad-block rules

Edit `filters\my-filters.txt` (Adblock Plus / uBlock syntax), then click "Update filter lists now" in Settings.

## Code layout

- `src/main.rs`: window, tabs, toolbar messages, event loop
- `src/win.rs`: WebView2-specific parts: request blocking, back/forward, extensions
- `src/filters.rs`: filter list download and the ad-block engine
- `src/webstore.rs`: Chrome Web Store download and unpacking
- `src/importer.rs`: importing from other browsers
- `src/passwords.rs` / `src/passwords.js`: password vault and the in-page save/fill part
- `src/youtube.js`: the YouTube ad blocker
- `src/sponsorblock.rs`, `src/sponsorblock.js`: SponsorBlock lookup (from Stream Tube, MIT) and skipping on YouTube pages
- `src/builtin.rs`, `extensions/wideglide/`: extensions that come with Oxide (WideGlide), and oxide.log
- `src/glass.js`, `src/glass-backdrop.html`: Glass mode (see-through page backgrounds and readable text on glass; the
  wallpaper layer drawn behind the pages)
- `src/netflix.js`: Netflix ad skipping, pause-ad closing, intro skipping and "still watching" answers
- `src/pages.rs`: built-in `oxide://` pages
- `src/storage.rs`: settings, bookmarks, history (JSON)
- `src/toolbar.html`: the tab strip and address bar
- `src/content.js`: injected into pages for shortcuts and element hiding

## Limits

- Network blocking can't remove every ad. YouTube in particular serves ads from its own servers;
  an extension such as uBlock Origin Lite may do better there.
- WebView2 doesn't show extension toolbar buttons or popups.
- Links that open a new window open as a new tab, so a few sign-in popups that need the opener window may not work.
