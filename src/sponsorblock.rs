//! SponsorBlock: skips sponsor reads, self-promotion and other segments in YouTube videos, using the
//! community database at sponsor.ajay.app (data under CC BY-NC-SA 4.0, https://sponsor.ajay.app).
//!
//! The lookup is adapted from Stream Tube Desktop by Avaneesh Inamdar
//! (https://github.com/Avaneesh-Inamdar/Stream-Tube-Desktop, src/api/services.rs), MIT License:
//!
//!   Copyright (c) 2026 Avaneesh Inamdar
//!   Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
//!   associated documentation files (the "Software"), to deal in the Software without restriction, including
//!   without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//!   copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the
//!   following conditions: The above copyright notice and this permission notice shall be included in all
//!   copies or substantial portions of the Software.
//!   THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT
//!   LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO
//!   EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
//!   IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
//!   THE USE OR OTHER DEALINGS IN THE SOFTWARE.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const SERVER: &str = "https://sponsor.ajay.app";

/// The segment categories Oxide offers: id, name, the color SponsorBlock uses for it.
pub const CATEGORIES: &[(&str, &str, &str)] = &[
    ("sponsor", "Sponsor", "#00d400"),
    ("selfpromo", "Unpaid/Self Promotion", "#ffff00"),
    ("interaction", "Interaction Reminder (subscribe, like)", "#cc00ff"),
    ("intro", "Intro animation", "#00ffff"),
    ("outro", "Endcards/Credits", "#0202ed"),
    ("preview", "Preview/Recap", "#008fd6"),
    ("hook", "Hook/Greetings", "#395699"),
    ("filler", "Filler Tangent", "#7300ff"),
    ("music_offtopic", "Music: Non-Music Section", "#ff9900"),
];

/// The categories skipped unless the user picks others.
pub fn default_categories() -> Vec<String> {
    vec!["sponsor".into(), "selfpromo".into()]
}

/// A YouTube video id: 11 letters, digits, - or _.
pub fn valid_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The first 4 hex digits of the video id's SHA-256. SponsorBlock is only told this prefix, and answers
/// with the segments of every video sharing it, so it doesn't learn which video you're watching.
fn sha_prefix(id: &str) -> String {
    Sha256::digest(id.as_bytes()).iter().take(2).map(|b| format!("{b:02x}")).collect()
}

/// The segments of a video, in every category Oxide offers (the page skips only the ones the user chose).
/// Each one: {category, action ("skip", "mute", "full" or "poi"), start, end, uuid, color, name}.
pub fn segments(video_id: &str) -> Result<Vec<Value>, String> {
    if !valid_video_id(video_id) {
        return Ok(Vec::new());
    }
    let cats = format!("[{}]", CATEGORIES.iter().map(|c| format!("\"{}\"", c.0)).collect::<Vec<_>>().join(","));
    let url = format!(
        "{SERVER}/api/skipSegments/{}?categories={}&actionTypes=%5B%22skip%22,%22mute%22,%22full%22,%22poi%22%5D",
        sha_prefix(video_id),
        url::form_urlencoded::byte_serialize(cats.as_bytes()).collect::<String>()
    );
    let response = match ureq::get(&url).timeout(std::time::Duration::from_secs(8)).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => return Ok(Vec::new()), // nothing marked for any of these videos
        Err(e) => return Err(e.to_string()),
    };
    let text = response.into_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for entry in v.as_array().into_iter().flatten() {
        if entry.get("videoID").and_then(Value::as_str) != Some(video_id) {
            continue;
        }
        for seg in entry.get("segments").and_then(Value::as_array).into_iter().flatten() {
            let pair = seg.get("segment").and_then(Value::as_array);
            let (Some(start), Some(end)) = (
                pair.and_then(|a| a.first()).and_then(Value::as_f64),
                pair.and_then(|a| a.get(1)).and_then(Value::as_f64),
            ) else {
                continue;
            };
            let category = seg.get("category").and_then(Value::as_str).unwrap_or("");
            let Some(info) = CATEGORIES.iter().find(|c| c.0 == category) else { continue };
            out.push(json!({
                "category": category,
                "action": seg.get("actionType").and_then(Value::as_str).unwrap_or("skip"),
                "start": start,
                "end": end,
                "uuid": seg.get("UUID").and_then(Value::as_str).unwrap_or(""),
                "color": info.2,
                "name": info.1,
            }));
        }
    }
    out.sort_by(|a, b| a["start"].as_f64().partial_cmp(&b["start"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    Ok(out)
}

/// Tells SponsorBlock a segment was skipped (anonymous; it counts toward the stats of whoever marked it,
/// as the SponsorBlock extension and Stream Tube do).
pub fn report_viewed(uuid: &str) {
    if uuid.is_empty() || uuid.len() > 100 || !uuid.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return;
    }
    let _ = ureq::post(&format!("{SERVER}/api/viewedVideoSponsorTime?UUID={uuid}"))
        .timeout(std::time::Duration::from_secs(8))
        .call();
}
