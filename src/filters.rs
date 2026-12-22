//! Ad-block filter lists: download, cache, and build the blocking engine.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    thread,
    time::{Duration, SystemTime},
};

use adblock::{
    lists::{FilterSet, ParseOptions},
    request::Request,
    Engine,
};

/// Filter lists that are downloaded and kept up to date automatically.
pub const LISTS: &[(&str, &str, &str)] = &[
    ("EasyList", "easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    ("EasyPrivacy", "easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt"),
    (
        "Peter Lowe's list",
        "peter-lowe.txt",
        "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext",
    ),
    (
        "uBlock filters",
        "ublock-filters.txt",
        "https://ublockorigin.github.io/uAssets/filters/filters.txt",
    ),
];

/// Your own rules, in Adblock Plus syntax. Created on first run.
pub const CUSTOM_LIST: &str = "my-filters.txt";

/// Requests that must not be blocked even though a list blocks them.
/// - YouTube's playback-quality reports (/api/stats/qoe: buffering, resolution, not what you watch).
///   Since May 2026 YouTube answers a session whose qoe reports all fail with
///   "An error occurred. Please try again later. (Playback ID …)" until the page is reloaded.
const BUILT_IN_EXCEPTIONS: &str = "@@||youtube.com/api/stats/qoe\n@@||youtube-nocookie.com/api/stats/qoe\n";

const MAX_AGE: Duration = Duration::from_secs(4 * 24 * 60 * 60);

pub type SharedEngine = Arc<RwLock<Option<Engine>>>;

pub struct LoadReport {
    pub lists: Vec<String>,
    pub errors: Vec<String>,
}

fn is_stale(path: &Path) -> bool {
    match fs::metadata(path).and_then(|m| m.modified()) {
        Ok(modified) => SystemTime::now()
            .duration_since(modified)
            .map(|age| age > MAX_AGE)
            .unwrap_or(false),
        Err(_) => true,
    }
}

fn download(url: &str) -> Result<String, String> {
    let response = ureq::get(url)
        .timeout(Duration::from_secs(30))
        .call()
        .map_err(|e| e.to_string())?;
    let mut text = String::new();
    std::io::Read::read_to_string(&mut response.into_reader(), &mut text).map_err(|e| e.to_string())?;
    Ok(text)
}

fn ensure_custom_list(dir: &Path) -> PathBuf {
    let path = dir.join(CUSTOM_LIST);
    if !path.exists() {
        let _ = fs::write(
            &path,
            "! My own ad-block rules (Adblock Plus / uBlock syntax).\n\
             ! One rule per line. Lines starting with ! are comments.\n\
             ! Examples:\n\
             !   ||annoying-ads.example.com^        block a whole domain\n\
             !   example.com##.sidebar-promo        hide an element on one site\n\
             !   @@||example.com^$document          never block anything on example.com\n",
        );
    }
    path
}

/// Builds the engine on a background thread. `force_update` re-downloads every list.
pub fn load_engine(
    dir: PathBuf,
    shared: SharedEngine,
    force_update: bool,
    on_done: impl FnOnce(LoadReport) + Send + 'static,
) {
    thread::spawn(move || {
        let _ = fs::create_dir_all(&dir);
        let mut report = LoadReport { lists: vec![], errors: vec![] };
        let mut set = FilterSet::new(false);

        for (name, file, url) in LISTS {
            let path = dir.join(file);
            if force_update || is_stale(&path) {
                match download(url) {
                    Ok(text) => {
                        let _ = fs::write(&path, text);
                    }
                    Err(e) => report.errors.push(format!("{name}: download failed ({e})")),
                }
            }
            match fs::read_to_string(&path) {
                Ok(text) => {
                    set.add_filter_list(text, ParseOptions::default());
                    report.lists.push(name.to_string());
                }
                Err(_) => report.errors.push(format!("{name}: not available")),
            }
        }

        // Oxide's own exceptions, after the lists so they win.
        set.add_filter_list(BUILT_IN_EXCEPTIONS.to_string(), ParseOptions::default());

        let custom = ensure_custom_list(&dir);
        if let Ok(text) = fs::read_to_string(&custom) {
            set.add_filter_list(text, ParseOptions::default());
            report.lists.push("My filters".to_string());
        }

        let engine = Engine::new_with_filter_set(set);
        if let Ok(mut slot) = shared.write() {
            *slot = Some(engine);
        }
        on_done(report);
    });
}

/// Should this network request be blocked?
pub fn should_block(engine: &Engine, url: &str, source_url: &str, request_type: &str) -> bool {
    match Request::new(url, source_url, request_type, "GET") {
        Ok(request) => engine.check_network_request(&request).should_block(),
        Err(_) => false,
    }
}

/// Element-hiding rules for a page. Returns (css, exceptions, generichide).
pub fn cosmetic_for_url(engine: &Engine, url: &str) -> (String, HashSet<String>, bool) {
    let resources = engine.url_cosmetic_resources(url);
    let css = selectors_to_css(resources.hide_selectors.iter());
    (css, resources.exceptions, resources.generichide)
}

/// Generic element-hiding rules that match the classes and ids found on a page.
pub fn generic_css(
    engine: &Engine,
    classes: &[String],
    ids: &[String],
    exceptions: &HashSet<String>,
) -> String {
    let selectors = engine.hidden_class_id_selectors(classes, ids, exceptions);
    selectors_to_css(selectors.iter())
}

fn selectors_to_css<'a>(selectors: impl Iterator<Item = &'a String>) -> String {
    // One rule per selector, so a single selector the browser doesn't understand can't break the rest.
    let mut css = String::new();
    for selector in selectors {
        css.push_str(selector);
        css.push_str("{display:none!important}\n");
    }
    css
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_qoe_reports_are_never_blocked() {
        let mut set = FilterSet::new(false);
        set.add_filter_list("||youtube.com/api/stats/qoe?\n||youtube.com/api/stats/ads\n".to_string(), ParseOptions::default());
        set.add_filter_list(BUILT_IN_EXCEPTIONS.to_string(), ParseOptions::default());
        let engine = Engine::new_with_filter_set(set);
        let page = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
        assert!(!should_block(&engine, "https://www.youtube.com/api/stats/qoe?event=streamingstats&fmt=248", page, "xmlhttprequest"));
        assert!(should_block(&engine, "https://www.youtube.com/api/stats/ads?ver=2", page, "xmlhttprequest"));
    }
}
