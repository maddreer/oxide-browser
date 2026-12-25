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

/// WebView2 start-up arguments for these settings. They replace wry's defaults, so they repeat them.
pub fn browser_args(s: &Settings) -> String {
    // wry turns SmartScreen off by default; Oxide keeps it on unless the user turns it off.
    let mut args = if s.smartscreen {
        "--disable-features=msWebOOUI,msPdfOOUI".to_string()
    } else {
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection".to_string()
    };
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
        let s = Settings::default();
        assert_eq!(browser_args(&s), "--disable-features=msWebOOUI,msPdfOOUI --autoplay-policy=document-user-activation-required");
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
