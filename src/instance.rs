//! One Oxide window at a time: when Oxide is started again (from a shortcut, or because another
//! app opened a link), the new copy hands its links to the running one and quits.
//! The running copy listens on a local-only TCP port, written to `instance.port` in the data folder.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

const MAGIC: &str = "OXIDE-OPEN/1";

/// Turns a command-line argument into a URL to open: web addresses as they are, files as file:/// URLs.
pub fn arg_to_url(arg: &str) -> Option<String> {
    let arg = arg.trim().trim_matches('"');
    if arg.starts_with("http://") || arg.starts_with("https://") {
        return Some(arg.to_string());
    }
    let path = PathBuf::from(arg);
    if path.is_file() {
        let full = fs::canonicalize(&path).unwrap_or(path);
        let text = full.to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/");
        return Some(format!("file:///{}", text.trim_start_matches('/')));
    }
    None
}

/// Links passed on the command line.
pub fn urls_from_args() -> Vec<String> {
    std::env::args().skip(1).filter(|a| !a.starts_with("--")).filter_map(|a| arg_to_url(&a)).collect()
}

/// If Oxide is already running, gives it `urls` (or asks it to come to the front) and returns true.
pub fn forward_to_running(data_dir: &Path, urls: &[String]) -> bool {
    let Ok(port) = fs::read_to_string(data_dir.join("instance.port")) else { return false };
    let Ok(port) = port.trim().parse::<u16>() else { return false };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) else { return false };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1500)));
    let mut message = format!("{MAGIC}\n");
    for url in urls {
        message.push_str(url);
        message.push('\n');
    }
    message.push_str("END\n");
    if stream.write_all(message.as_bytes()).is_err() {
        return false;
    }
    // Wait for the running copy to confirm, so a stale port file isn't mistaken for a running Oxide.
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).is_ok() && reply.trim() == "OK"
}

/// Starts listening for links from later copies. `on_open` gets the links (possibly none: "come to the front").
pub fn listen(data_dir: &Path, on_open: impl Fn(Vec<String>) + Send + 'static) {
    let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) else { return };
    let Ok(addr) = listener.local_addr() else { return };
    let _ = fs::write(data_dir.join("instance.port"), addr.port().to_string());
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() || line.trim() != MAGIC {
                continue;
            }
            let mut urls = Vec::new();
            for _ in 0..50 {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim() == "END" {
                    break;
                }
                // Only web pages and local files; nothing else gets opened.
                let url = line.trim();
                if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file:///") {
                    urls.push(url.to_string());
                }
                // An installed site app to open (from its Start menu shortcut).
                if let Some(id) = url.strip_prefix("oxide-app:") {
                    if !id.is_empty() && id.len() < 100 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                        urls.push(url.to_string());
                    }
                }
            }
            let _ = (&stream).write_all(b"OK\n");
            on_open(urls);
        }
    });
}
