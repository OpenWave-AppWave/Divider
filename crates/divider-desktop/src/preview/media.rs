//! The media card's words (spec 022 data-model.md "Media card"): durations,
//! codecs, channels, rates and the facts list for a video or an audio file.

use divider_client::MediaInfo;

use crate::files::human_size;

/// "0:42", "12:03", "1:02:03".
pub fn duration_label(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// ffprobe codec names in words.
pub fn codec_label(name: &str) -> String {
    match name {
        "h264" => "H.264".into(),
        "hevc" => "HEVC (H.265)".into(),
        "vp8" => "VP8".into(),
        "vp9" => "VP9".into(),
        "av1" => "AV1".into(),
        "mpeg4" => "MPEG-4".into(),
        "mpeg2video" => "MPEG-2".into(),
        "prores" => "ProRes".into(),
        "theora" => "Theora".into(),
        "mjpeg" => "Motion JPEG".into(),
        "aac" => "AAC".into(),
        "mp3" => "MP3".into(),
        "opus" => "Opus".into(),
        "vorbis" => "Vorbis".into(),
        "flac" => "FLAC".into(),
        "alac" => "ALAC".into(),
        "ac3" => "AC-3".into(),
        "eac3" => "E-AC-3".into(),
        "wmav2" => "WMA".into(),
        "pcm_s16le" | "pcm_s16be" => "PCM 16-bit".into(),
        "pcm_s24le" | "pcm_s24be" => "PCM 24-bit".into(),
        "pcm_s32le" | "pcm_f32le" => "PCM 32-bit".into(),
        "pcm_u8" => "PCM 8-bit".into(),
        other => other.to_uppercase(),
    }
}

/// "Mono", "Stereo", "5.1", "8 channels".
pub fn channels_label(n: u16, layout: Option<&str>) -> String {
    match (n, layout) {
        (1, _) => "Mono".into(),
        (2, _) => "Stereo".into(),
        (_, Some(l)) if l.starts_with(|c: char| c.is_ascii_digit()) => {
            l.split('(').next().unwrap_or(l).to_owned()
        }
        (n, _) => format!("{n} channels"),
    }
}

/// "29.97 fps", "25 fps".
pub fn fps_label(milli: u32) -> String {
    if milli.is_multiple_of(1000) {
        format!("{} fps", milli / 1000)
    } else {
        let s = format!("{:.2}", f64::from(milli) / 1000.0);
        format!("{} fps", s.trim_end_matches('0').trim_end_matches('.'))
    }
}

/// "2.5 Mb/s", "128 kb/s".
pub fn rate_label(bits: u64) -> String {
    if bits >= 1_000_000 {
        let s = format!("{:.1}", bits as f64 / 1e6);
        format!("{} Mb/s", s.trim_end_matches(".0"))
    } else {
        format!("{} kb/s", (bits as f64 / 1000.0).round() as u64)
    }
}

/// "48 kHz", "44.1 kHz".
pub fn sample_rate_label(hz: u32) -> String {
    let s = format!("{:.1}", f64::from(hz) / 1000.0);
    format!("{} kHz", s.trim_end_matches(".0"))
}

/// The facts list (label, value) of the card; missing details are left out.
pub fn facts(info: &MediaInfo, video: bool) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Some(d) = info.duration_ms {
        out.push(("Duration", duration_label(d)));
    }
    if video {
        if let Some(v) = &info.video {
            let mut res = format!("{} × {}", v.width, v.height);
            if v.rotation != 0 {
                res.push_str(&format!(" · rotated {}°", v.rotation));
            }
            out.push(("Resolution", res));
            if let Some(f) = v.fps_milli {
                out.push(("Frame rate", fps_label(f)));
            }
            let mut codec = codec_label(&v.codec);
            if let Some(p) = &v.profile {
                codec.push(' ');
                codec.push_str(p);
            }
            out.push(("Video", codec));
        }
        if let Some(a) = &info.audio {
            let mut parts = vec![codec_label(&a.codec)];
            if let Some(r) = a.sample_rate {
                parts.push(sample_rate_label(r));
            }
            if let Some(c) = a.channels {
                parts.push(channels_label(c, a.channel_layout.as_deref()));
            }
            out.push(("Audio", parts.join(" · ")));
        }
        if let Some(c) = &info.container {
            out.push(("Container", container_label(c)));
        }
    } else {
        for (label, v) in [
            ("Title", &info.title),
            ("Artist", &info.artist),
            ("Album", &info.album),
        ] {
            if let Some(v) = v {
                out.push((label, v.clone()));
            }
        }
        if let Some(a) = &info.audio {
            out.push(("Codec", codec_label(&a.codec)));
            if let Some(r) = a.sample_rate {
                out.push(("Sample rate", sample_rate_label(r)));
            }
            if let Some(c) = a.channels {
                out.push(("Channels", channels_label(c, a.channel_layout.as_deref())));
            }
        }
    }
    out.push(("Size", human_size(info.size)));
    if let Some(b) = info
        .bit_rate
        .or(info.audio.as_ref().and_then(|a| a.bit_rate))
    {
        out.push(("Bit rate", rate_label(b)));
    }
    if video {
        let mut more = Vec::new();
        if info.other_audio > 0 {
            more.push(plural(info.other_audio, "audio track"));
        }
        if info.other_video > 0 {
            more.push(plural(info.other_video, "video track"));
        }
        if info.subtitles > 0 {
            more.push(plural(info.subtitles, "subtitle"));
        }
        if !more.is_empty() {
            out.push(("Also", format!("+{}", more.join(" · "))));
        }
    }
    out
}

fn plural(n: u32, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

/// ffprobe's first container name in words.
pub fn container_label(name: &str) -> String {
    match name {
        "mov" => "MP4 / MOV".into(),
        "matroska" => "Matroska (MKV / WebM)".into(),
        "avi" => "AVI".into(),
        "asf" => "ASF (WMV)".into(),
        "flv" => "FLV".into(),
        "mpeg" | "mpegts" => "MPEG".into(),
        "ogg" => "Ogg".into(),
        other => other.to_uppercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use divider_client::{AudioStream, VideoStream};

    #[test]
    fn labels() {
        assert_eq!(duration_label(0), "0:00");
        assert_eq!(duration_label(59_999), "0:59");
        assert_eq!(duration_label(723_000), "12:03");
        assert_eq!(duration_label(3_723_000), "1:02:03");
        assert_eq!(codec_label("h264"), "H.264");
        assert_eq!(codec_label("hevc"), "HEVC (H.265)");
        assert_eq!(codec_label("pcm_s16le"), "PCM 16-bit");
        assert_eq!(codec_label("weird"), "WEIRD");
        assert_eq!(channels_label(1, None), "Mono");
        assert_eq!(channels_label(2, Some("stereo")), "Stereo");
        assert_eq!(channels_label(6, Some("5.1(side)")), "5.1");
        assert_eq!(channels_label(8, None), "8 channels");
        assert_eq!(fps_label(29_970), "29.97 fps");
        assert_eq!(fps_label(25_000), "25 fps");
        assert_eq!(fps_label(23_976), "23.98 fps");
        assert_eq!(rate_label(2_500_000), "2.5 Mb/s");
        assert_eq!(rate_label(3_000_000), "3 Mb/s");
        assert_eq!(rate_label(128_000), "128 kb/s");
        assert_eq!(sample_rate_label(48_000), "48 kHz");
        assert_eq!(sample_rate_label(44_100), "44.1 kHz");
    }

    #[test]
    fn video_and_audio_facts() {
        let info = MediaInfo {
            size: 412 * 1024 * 1024,
            duration_ms: Some(3_723_000),
            container: Some("mov".into()),
            video: Some(VideoStream {
                codec: "h264".into(),
                profile: Some("High".into()),
                width: 1080,
                height: 1920,
                fps_milli: Some(29_970),
                rotation: 90,
            }),
            audio: Some(AudioStream {
                codec: "aac".into(),
                sample_rate: Some(48_000),
                channels: Some(2),
                channel_layout: None,
                bit_rate: None,
            }),
            other_audio: 2,
            subtitles: 1,
            ..MediaInfo::default()
        };
        let f = facts(&info, true);
        let get = |k| f.iter().find(|(l, _)| *l == k).map(|(_, v)| v.as_str());
        assert_eq!(get("Duration"), Some("1:02:03"));
        assert_eq!(get("Resolution"), Some("1080 × 1920 · rotated 90°"));
        assert_eq!(get("Frame rate"), Some("29.97 fps"));
        assert_eq!(get("Video"), Some("H.264 High"));
        assert_eq!(get("Audio"), Some("AAC · 48 kHz · Stereo"));
        assert_eq!(get("Container"), Some("MP4 / MOV"));
        assert_eq!(get("Size"), Some("412 MB"));
        assert_eq!(get("Also"), Some("+2 audio tracks · 1 subtitle"));
        assert_eq!(get("Bit rate"), None);
        let song = MediaInfo {
            size: 5_000_000,
            title: Some("Song".into()),
            audio: Some(AudioStream {
                codec: "mp3".into(),
                sample_rate: Some(44_100),
                channels: Some(2),
                channel_layout: None,
                bit_rate: Some(320_000),
            }),
            ..MediaInfo::default()
        };
        let f = facts(&song, false);
        let labels: Vec<&str> = f.iter().map(|(l, _)| *l).collect();
        assert_eq!(
            labels,
            [
                "Title",
                "Codec",
                "Sample rate",
                "Channels",
                "Size",
                "Bit rate"
            ]
        );
    }
}
