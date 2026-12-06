use super::*;

const MP4: &str = r#"{
  "streams": [
    {"index": 0, "codec_name": "h264", "profile": "High", "codec_type": "video", "width": 1920,
     "height": 1080, "avg_frame_rate": "30000/1001", "r_frame_rate": "30000/1001",
     "disposition": {"attached_pic": 0}},
    {"index": 1, "codec_name": "aac", "codec_type": "audio", "sample_rate": "48000", "channels": 2,
     "channel_layout": "stereo", "bit_rate": "128000", "disposition": {"attached_pic": 0}}
  ],
  "format": {"filename": "file:/x/demo.mp4", "format_name": "mov,mp4,m4a,3gp,3g2,mj2",
    "format_long_name": "QuickTime / MOV", "duration": "10.010000", "bit_rate": "2500000",
    "tags": {"TITLE": "Demo"}}
}"#;

const MKV: &str = r#"{
  "streams": [
    {"codec_name": "vp9", "codec_type": "video", "width": 1280, "height": 720, "avg_frame_rate": "0/0",
     "r_frame_rate": "25/1"},
    {"codec_name": "opus", "codec_type": "audio", "sample_rate": "48000", "channels": 6, "channel_layout": "5.1"},
    {"codec_name": "opus", "codec_type": "audio", "sample_rate": "48000", "channels": 2},
    {"codec_name": "subrip", "codec_type": "subtitle"},
    {"codec_name": "ass", "codec_type": "subtitle"}
  ],
  "format": {"format_name": "matroska,webm", "duration": "N/A"}
}"#;

const MP3: &str = r#"{
  "streams": [
    {"codec_name": "mp3", "codec_type": "audio", "sample_rate": "44100", "channels": 2, "bit_rate": "320000"},
    {"codec_name": "mjpeg", "codec_type": "video", "width": 500, "height": 500,
     "disposition": {"attached_pic": 1}}
  ],
  "format": {"format_name": "mp3", "duration": "215.5", "bit_rate": "320000",
    "tags": {"title": "Song", "artist": "Band", "album": "Album"}}
}"#;

const PHONE: &str = r#"{
  "streams": [
    {"codec_name": "hevc", "codec_type": "video", "width": 1920, "height": 1080, "avg_frame_rate": "30/1",
     "side_data_list": [{"side_data_type": "Display Matrix", "rotation": -90}]}
  ],
  "format": {"format_name": "mov,mp4", "duration": "3.2"}
}"#;

const WAV: &str = r#"{"streams": [{"codec_name": "pcm_s16le", "codec_type": "audio",
  "sample_rate": "8000", "channels": 1}], "format": {"format_name": "wav", "duration": "1.0"}}"#;

/// A 1 × 1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

#[test]
fn mp4_details() {
    let i = parse_ffprobe(MP4.as_bytes(), 100, 5).unwrap();
    assert_eq!((i.size, i.mtime_ms), (100, 5));
    assert_eq!(i.container.as_deref(), Some("mov"));
    assert_eq!(i.container_long.as_deref(), Some("QuickTime / MOV"));
    assert_eq!(i.duration_ms, Some(10_010));
    assert_eq!(i.bit_rate, Some(2_500_000));
    assert_eq!(i.title.as_deref(), Some("Demo"));
    let v = i.video.unwrap();
    assert_eq!((v.codec.as_str(), v.width, v.height), ("h264", 1920, 1080));
    assert_eq!(v.profile.as_deref(), Some("High"));
    assert_eq!(v.fps_milli, Some(29_970));
    assert_eq!(v.rotation, 0);
    let a = i.audio.unwrap();
    assert_eq!(a.codec, "aac");
    assert_eq!((a.sample_rate, a.channels), (Some(48_000), Some(2)));
    assert_eq!(a.bit_rate, Some(128_000));
    assert!(!i.cover);
}

#[test]
fn mkv_counts_extra_streams_and_skips_unknown_numbers() {
    let i = parse_ffprobe(MKV.as_bytes(), 1, 1).unwrap();
    assert_eq!(i.container.as_deref(), Some("matroska"));
    assert_eq!(i.duration_ms, None);
    assert_eq!(i.video.as_ref().unwrap().fps_milli, Some(25_000));
    assert_eq!(
        i.audio.as_ref().unwrap().channel_layout.as_deref(),
        Some("5.1")
    );
    assert_eq!((i.other_audio, i.subtitles, i.other_video), (1, 2, 0));
}

#[test]
fn mp3_cover_is_not_a_video_stream() {
    let i = parse_ffprobe(MP3.as_bytes(), 1, 1).unwrap();
    assert!(i.cover);
    assert!(i.video.is_none());
    assert_eq!(i.duration_ms, Some(215_500));
    assert_eq!(
        (i.title.as_deref(), i.artist.as_deref(), i.album.as_deref()),
        (Some("Song"), Some("Band"), Some("Album"))
    );
}

#[test]
fn rotation_and_wav() {
    let i = parse_ffprobe(PHONE.as_bytes(), 1, 1).unwrap();
    assert_eq!(i.video.unwrap().rotation, 270);
    let w = parse_ffprobe(WAV.as_bytes(), 1, 1).unwrap();
    assert_eq!(w.audio.unwrap().codec, "pcm_s16le");
    assert!(w.video.is_none());
}

#[test]
fn garbage_is_an_error_and_long_tags_are_cut() {
    assert!(parse_ffprobe(b"", 1, 1).is_err());
    assert!(parse_ffprobe(b"not json", 1, 1).is_err());
    assert!(parse_ffprobe(b"{}", 1, 1).is_err());
    let long = "x".repeat(500);
    let j = format!(r#"{{"format": {{"format_name": "mp3", "tags": {{"title": "{long}"}}}}}}"#);
    let i = parse_ffprobe(j.as_bytes(), 1, 1).unwrap();
    assert_eq!(i.title.unwrap().chars().count(), 201);
}

#[test]
fn poster_time() {
    assert_eq!(
        poster_seek(Some(10_000), false),
        Duration::from_millis(1000)
    );
    assert_eq!(poster_seek(Some(3_600_000), false), Duration::from_secs(10));
    assert_eq!(poster_seek(None, false), Duration::ZERO);
    assert_eq!(poster_seek(Some(10_000), true), Duration::ZERO);
}

#[test]
fn png_header_size() {
    assert_eq!(png_size(PNG), Some((1, 1)));
    assert_eq!(png_size(b"GIF89a"), None);
}

#[tokio::test]
async fn two_run_eight_wait_the_rest_are_busy() {
    let gate = Gate::new(SLOTS);
    let a = gate.enter().unwrap().acquire().await;
    let b = gate.enter().unwrap().acquire().await;
    let waiting: Vec<_> = (0..WAITING).map(|_| gate.enter().unwrap()).collect();
    assert!(gate.enter().is_none());
    drop(waiting);
    assert!(gate.enter().is_some());
    drop((a, b));
}

// ---------------------------------------------------------------- tools

#[cfg(unix)]
mod tools {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("media-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[tokio::test]
    async fn probe_passes_the_whitelist_and_file_url() {
        let d = dir("probe");
        std::fs::write(d.join("out.json"), MP4).unwrap();
        let tool = script(
            &d,
            "ffprobe",
            &format!(
                "printf '%s\\n' \"$@\" > {0}/args; env > {0}/env; cat {0}/out.json",
                d.display()
            ),
        );
        let media = d.join("-odd name.mp4");
        std::fs::write(&media, b"x").unwrap();
        let info = probe(&tool, &media, &d, None, 1, 2).await.unwrap();
        assert_eq!(info.duration_ms, Some(10_010));
        let args = std::fs::read_to_string(d.join("args")).unwrap();
        assert!(args.contains("-protocol_whitelist\nfile\n"), "{args}");
        assert!(
            args.ends_with(&format!("-i\nfile:{}\n", media.display())),
            "{args}"
        );
        let env = std::fs::read_to_string(d.join("env")).unwrap();
        assert!(env.contains("LC_ALL=C"));
        assert!(!env.contains("DIVIDER_"), "{env}");
    }

    #[tokio::test]
    async fn probe_failures_carry_codes() {
        let d = dir("fail");
        let media = d.join("a.mp4");
        std::fs::write(&media, b"x").unwrap();
        let bad = script(&d, "bad", "echo 'Invalid data found' >&2; exit 1");
        let e = probe(&bad, &media, &d, None, 1, 1).await.unwrap_err();
        assert_eq!(e.code, code::MEDIA_PROBE_FAILED);
        assert_eq!(e.data.unwrap()["stderr"], "Invalid data found");
        let junk = script(&d, "junk", "echo not-json");
        let e = probe(&junk, &media, &d, None, 1, 1).await.unwrap_err();
        assert_eq!(e.code, code::MEDIA_PROBE_FAILED);
    }

    #[tokio::test]
    async fn a_hung_tool_and_its_children_are_killed_at_the_limit() {
        let d = dir("hang");
        let marker = d.join("child-alive");
        let tool = script(
            &d,
            "hang",
            &format!("(sleep 3; touch {}) & sleep 30", marker.display()),
        );
        let started = Instant::now();
        let r = run(&tool, &[], &d, None, Duration::from_millis(300), 1024).await;
        assert!(matches!(r, Err(RunError::Timeout)));
        assert!(started.elapsed() < Duration::from_secs(3));
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!marker.exists(), "the background child survived");
    }

    #[tokio::test]
    async fn too_much_output_fails() {
        let d = dir("much");
        let tool = script(&d, "much", "head -c 5000 /dev/zero");
        let r = run(&tool, &[], &d, None, Duration::from_secs(5), 1000).await;
        assert!(matches!(r, Err(RunError::TooMuch)));
    }

    #[tokio::test]
    async fn poster_png_and_failures() {
        let d = dir("poster");
        std::fs::write(d.join("p.png"), PNG).unwrap();
        let media = d.join("a.mp4");
        std::fs::write(&media, b"x").unwrap();
        let ok = script(
            &d,
            "ok",
            &format!(
                "printf '%s\\n' \"$@\" > {0}/args; cat {0}/p.png",
                d.display()
            ),
        );
        let got = poster(&ok, &media, &d, None, Duration::from_millis(1500)).await;
        assert_eq!(
            got,
            PosterOutcome::Png {
                bytes: PNG.to_vec(),
                width: 1,
                height: 1
            }
        );
        let args = std::fs::read_to_string(d.join("args")).unwrap();
        assert!(args.contains("-ss\n1.500\n"), "{args}");
        assert!(args.contains("-nostdin\n"));
        let none = script(&d, "none", "echo oops >&2; exit 1");
        assert_eq!(
            poster(&none, &media, &d, None, Duration::ZERO).await,
            PosterOutcome::Failed("failed: oops".into())
        );
        let text = script(&d, "text", "echo hello");
        assert_eq!(
            poster(&text, &media, &d, None, Duration::ZERO).await,
            PosterOutcome::Failed("failed: no picture".into())
        );
    }

    #[tokio::test]
    async fn tools_are_found_on_the_given_path_and_rechecked_when_missing() {
        let d = dir("lookup");
        let home = d.clone();
        let lsp = LspService::new(home.clone(), d.join("log"), None, Box::new(Vec::new));
        let svc = MediaService::new(home, lsp);
        svc.set_test_path(Some(d.clone().into_os_string()));
        let (probe, mpeg, _) = svc.tools().await;
        assert!(probe.is_none() && mpeg.is_none());
        script(&d, "ffprobe", "true");
        // Within a minute of a miss: not looked up again.
        assert!(svc.tools().await.0.is_none());
        svc.set_test_path(Some(d.clone().into_os_string()));
        let (probe, mpeg, _) = svc.tools().await;
        assert_eq!(probe, Some(d.join("ffprobe")));
        assert!(mpeg.is_none());
    }
}
