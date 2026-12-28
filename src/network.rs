//! Proxy, Tor, WebRTC and SmartScreen options. They are WebView2 start-up arguments, so a change
//! takes effect when Oxide restarts.

use crate::storage::Settings;

pub const SCHEMES: [&str; 3] = ["http", "https", "socks5"];

/// A host name or IP address that is safe to put on the command line.
pub fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
}

pub fn valid_port(port: &str) -> bool {
    port.parse::<u16>().map(|p| p > 0).unwrap_or(false)
}

/// Cleans a bypass list ("*.local, 192.168.*") into Chromium's form ("*.local;192.168.*").
pub fn clean_bypass(list: &str) -> String {
    list.split([',', ';', '\n', ' '])
        .map(str::trim)
        .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '*' | ':' | '<' | '>' | '/' | '[' | ']')))
        .collect::<Vec<_>>()
        .join(";")
}

/// Is traffic going through a proxy Oxide set (not Windows' own settings)?
pub fn proxy_active(s: &Settings) -> bool {
    match s.proxy_mode.as_str() {
        "manual" => valid_host(&s.proxy_host) && valid_port(&s.proxy_port) && SCHEMES.contains(&s.proxy_scheme.as_str()),
        "tor" => valid_port(&s.tor_port),
        _ => false,
    }
}

/// The NVIDIA cards Windows knows, with their driver version ("621.47"), read once.
pub fn nvidia_cards() -> &'static [(String, String)] {
    static CARDS: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    CARDS.get_or_init(|| {
        #[cfg(windows)]
        let found = crate::win::display_adapters();
        #[cfg(not(windows))]
        let found: Vec<(String, String)> = Vec::new();
        found.into_iter().filter(|(name, _)| name.contains("NVIDIA")).map(|(name, v)| (name, nvidia_version(&v))).collect()
    })
}

/// NVIDIA's own version number from Windows' one: the last five digits ("32.0.16.2147" is 621.47).
fn nvidia_version(windows: &str) -> String {
    let digits: String = windows.chars().filter(char::is_ascii_digit).collect();
    match digits.len().checked_sub(5) {
        Some(at) => format!("{}.{}", &digits[at..at + 3], &digits[at + 3..]),
        None => windows.to_string(),
    }
}

/// "NVIDIA GeForce RTX 5070 Ti" and the like (not "RTX 5000 Ada" or other workstation cards).
fn is_rtx_50(name: &str) -> bool {
    name.split("GeForce RTX ").nth(1).map_or(false, |r| {
        let n: String = r.chars().take_while(char::is_ascii_digit).collect();
        n.len() == 4 && n.starts_with("50")
    })
}

/// Is the GPU crash fix for copy-protected video on? By default only on GeForce RTX 50 cards, where decrypting
/// Netflix on the card (PlayReady) is reported to crash NVIDIA's driver.
pub fn drm_gpu_fix(s: &Settings) -> bool {
    s.drm_gpu_fix.unwrap_or_else(|| nvidia_cards().iter().any(|(name, _)| is_rtx_50(name)))
}

/// WebView2 start-up arguments for these settings. They replace wry's defaults, so they repeat them.
pub fn browser_args(s: &Settings) -> String {
    // wry turns SmartScreen off by default; Oxide keeps it on unless the user turns it off.
    // (One list: Chromium only uses the last --disable-features it is given.)
    let mut args = "--disable-features=msWebOOUI,msPdfOOUI".to_string();
    if !s.smartscreen {
        args.push_str(",msSmartScreenProtection");
    }
    if drm_gpu_fix(s) {
        // No PlayReady and no decryption inside the graphics card: Netflix and others use Widevine instead.
        args.push_str(",HardwareSecureDecryption,EdgePlayReadyDrmWin10");
    }
    if s.cpu_video {
        args.push_str(" --disable-accelerated-video-decode");
    }
    match s.proxy_mode.as_str() {
        "direct" => args.push_str(" --no-proxy-server"),
        "manual" if proxy_active(s) => {
            args.push_str(&format!(" --proxy-server={}://{}:{}", s.proxy_scheme, s.proxy_host, s.proxy_port));
            let bypass = clean_bypass(&s.proxy_bypass);
            if !bypass.is_empty() {
                args.push_str(&format!(" --proxy-bypass-list={bypass}"));
            }
        }
        "tor" if proxy_active(s) => {
            args.push_str(&format!(" --proxy-server=socks5://127.0.0.1:{}", s.tor_port));
            // Look up every site name through Tor too, so DNS doesn't leak which sites you visit.
            args.push_str(" --host-resolver-rules=\"MAP * ~NOTFOUND , EXCLUDE 127.0.0.1\"");
        }
        _ => {} // "system": Chromium follows Windows' proxy settings (and any VPN app) on its own.
    }
    // Media doesn't play with sound until the user has clicked or typed on the page.
    if s.block_autoplay {
        args.push_str(" --autoplay-policy=document-user-activation-required");
    }
    if s.webrtc_protect && proxy_active(s) {
        // Stops video-call features (WebRTC) from going around the proxy and showing your real IP.
        args.push_str(" --force-webrtc-ip-handling-policy=disable_non_proxied_udp");
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_system_proxy_with_smartscreen() {
        let s = Settings { drm_gpu_fix: Some(false), ..Settings::default() };
        assert_eq!(browser_args(&s), "--disable-features=msWebOOUI,msPdfOOUI --autoplay-policy=document-user-activation-required");
    }

    #[test]
    fn drm_fix_joins_the_one_feature_list() {
        let s = Settings { drm_gpu_fix: Some(true), smartscreen: false, ..Settings::default() };
        let a = browser_args(&s);
        assert!(a.starts_with("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,HardwareSecureDecryption,EdgePlayReadyDrmWin10 "), "{a}");
        assert_eq!(a.matches("--disable-features").count(), 1);
        assert!(!browser_args(&Settings { drm_gpu_fix: Some(false), ..Settings::default() }).contains("PlayReady"));
    }

    #[test]
    fn cpu_video_switch() {
        assert!(browser_args(&Settings { cpu_video: true, ..Settings::default() }).contains(" --disable-accelerated-video-decode"));
        assert!(!browser_args(&Settings::default()).contains("video-decode"));
    }

    #[test]
    fn knows_rtx_50_cards_and_driver_versions() {
        assert!(is_rtx_50("NVIDIA GeForce RTX 5070 Ti") && is_rtx_50("NVIDIA GeForce RTX 5090 Laptop GPU"));
        assert!(!is_rtx_50("NVIDIA GeForce RTX 4090") && !is_rtx_50("NVIDIA RTX 5000 Ada Generation") && !is_rtx_50("AMD Radeon RX 5070"));
        assert_eq!(nvidia_version("32.0.16.2147"), "621.47");
        assert_eq!(nvidia_version("32.0.15.9579"), "595.79");
    }

    #[test]
    fn manual_socks_proxy_with_leak_protection() {
        let s = Settings {
            proxy_mode: "manual".into(),
            proxy_scheme: "socks5".into(),
            proxy_host: "proxy.example.com".into(),
            proxy_port: "1080".into(),
            proxy_bypass: "*.local, 192.168.*".into(),
            ..Settings::default()
        };
        let a = browser_args(&s);
        assert!(a.contains("--proxy-server=socks5://proxy.example.com:1080"));
        assert!(a.contains("--proxy-bypass-list=*.local;192.168.*"));
        assert!(a.contains("disable_non_proxied_udp"));
    }

    #[test]
    fn rejects_unsafe_values() {
        let s = Settings {
            proxy_mode: "manual".into(),
            proxy_scheme: "http".into(),
            proxy_host: "evil --flag".into(),
            proxy_port: "80".into(),
            ..Settings::default()
        };
        assert!(!browser_args(&s).contains("proxy-server"));
        assert!(!valid_port("70000") && !valid_port("0") && valid_port("8080"));
        assert_eq!(clean_bypass("ok.com, bad\"quote, <local>"), "ok.com;<local>");
    }

    #[test]
    fn tor_and_smartscreen_off() {
        let s = Settings { proxy_mode: "tor".into(), smartscreen: false, ..Settings::default() };
        let a = browser_args(&s);
        assert!(a.contains("msSmartScreenProtection"));
        assert!(a.contains("socks5://127.0.0.1:9150"));
        assert!(a.contains("MAP * ~NOTFOUND"));
    }
}
