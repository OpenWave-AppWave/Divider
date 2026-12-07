//! File preview on the host (spec 022 contracts/protocol.md,
//! media-stream.md): the `media.probe` stream kind (video and audio
//! details from the host's ffprobe/ffmpeg) and the `serve.*` methods (a
//! static server for "Open in browser", research R17). Every object
//! ignores unknown fields; optional fields are omitted.

use serde::{Deserialize, Serialize};

/// Stream kind: details and an optional poster of one media file.
pub const STREAM_MEDIA_PROBE: &str = "media.probe";
/// Posters are at most this wide (px).
pub const POSTER_MAX_WIDTH: u32 = 640;
/// Posters are at most this large (PNG bytes).
pub const POSTER_MAX_BYTES: u64 = 2 * 1024 * 1024;
/// Tags and names are cut to this many characters.
pub const TEXT_MAX: usize = 200;

fn yes() -> bool {
    true
}

/// `media.probe` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaParams {
    /// Absolute host path or `~` (015 path rules).
    pub path: String,
    #[serde(default = "yes")]
    pub poster: bool,
}

/// What follows the header line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PosterPlan {
    #[default]
    None,
    Follows,
    /// A picture exists but ffmpeg is missing.
    NoTool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoStream {
    pub codec: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub width: u32,
    pub height: u32,
    /// `avg_frame_rate` × 1000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps_milli: Option<u32>,
    /// Display rotation, degrees.
    #[serde(default)]
    pub rotation: i16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStream {
    pub codec: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_layout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<u64>,
}

/// The header line of `media.probe`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MediaInfo {
    pub size: u64,
    pub mtime_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_long: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Bits per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<VideoStream>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioStream>,
    #[serde(default)]
    pub other_video: u32,
    #[serde(default)]
    pub other_audio: u32,
    #[serde(default)]
    pub subtitles: u32,
    /// An attached picture (cover art) exists.
    #[serde(default)]
    pub cover: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default)]
    pub poster: PosterPlan,
}

/// The line before the poster's PNG bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PosterHeader {
    pub format: String,
    pub size: u64,
    pub width: u32,
    pub height: u32,
}

/// The line sent instead of a poster: `"timeout"` or `"failed: <reason>"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PosterFailed {
    pub poster_error: String,
}

/// `serve.start` params: a regular HTML file whose folder is served.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServeParams {
    pub path: String,
}

/// `serve.start` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServeResult {
    pub id: u64,
    /// The host port, bound on 127.0.0.1.
    pub port: u16,
    /// `/<token>/<file name percent-encoded>`.
    pub url_path: String,
}

/// `serve.stop` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServeStopParams {
    pub id: u64,
}

/// Cuts `s` to [`TEXT_MAX`] characters (with "…").
pub fn cut_text(s: &str) -> String {
    match s.char_indices().nth(TEXT_MAX) {
        None => s.to_owned(),
        Some((i, _)) => format!("{}…", &s[..i]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn poster_param_defaults_to_true() {
        let p: MediaParams = serde_json::from_value(json!({"path": "~/a.mp4"})).unwrap();
        assert!(p.poster);
        let p: MediaParams =
            serde_json::from_value(json!({"path": "~/a.mp4", "poster": false, "x": 1})).unwrap();
        assert!(!p.poster);
    }

    #[test]
    fn info_round_trips_and_ignores_unknown_fields() {
        let info = MediaInfo {
            size: 10,
            mtime_ms: 5,
            container: Some("mov".into()),
            duration_ms: Some(42_000),
            video: Some(VideoStream {
                codec: "h264".into(),
                profile: Some("High".into()),
                width: 1920,
                height: 1080,
                fps_milli: Some(29_970),
                rotation: 90,
            }),
            audio: Some(AudioStream {
                codec: "aac".into(),
                sample_rate: Some(48_000),
                channels: Some(2),
                channel_layout: Some("stereo".into()),
                bit_rate: None,
            }),
            subtitles: 1,
            poster: PosterPlan::NoTool,
            ..MediaInfo::default()
        };
        let mut v = serde_json::to_value(&info).unwrap();
        assert_eq!(v["poster"], "no_tool");
        assert!(v.get("title").is_none());
        v["future"] = json!(true);
        let back: MediaInfo = serde_json::from_value(v).unwrap();
        assert_eq!(back, info);
        let bare: MediaInfo = serde_json::from_value(json!({"size": 1, "mtime_ms": 2})).unwrap();
        assert_eq!(bare.poster, PosterPlan::None);
    }

    #[test]
    fn poster_lines_and_serve_types_round_trip() {
        let h = PosterHeader {
            format: "png".into(),
            size: 3,
            width: 640,
            height: 360,
        };
        let back: PosterHeader = serde_json::from_str(&serde_json::to_string(&h).unwrap()).unwrap();
        assert_eq!(back, h);
        let f: PosterFailed = serde_json::from_value(json!({"poster_error": "timeout"})).unwrap();
        assert_eq!(f.poster_error, "timeout");
        let r = ServeResult {
            id: 7,
            port: 41234,
            url_path: "/abc/index.html".into(),
        };
        let back: ServeResult = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn text_is_cut_at_a_char_boundary() {
        let long = "ż".repeat(TEXT_MAX + 5);
        let cut = cut_text(&long);
        assert_eq!(cut.chars().count(), TEXT_MAX + 1);
        assert!(cut.ends_with('…'));
        assert_eq!(cut_text("short"), "short");
    }
}
