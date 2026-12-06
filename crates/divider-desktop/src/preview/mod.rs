//! File previews (spec 022): which view a file gets, and the bounded,
//! GPUI-free rules behind every preview (decoding, zoom, links, CSV, PDF,
//! media labels, the preview cache). Views live in `ui::preview*`.

pub mod cache;
pub mod csv;
pub mod image;
pub mod links;
pub mod markdown;
pub mod media;
pub mod pdf;
pub mod svg;
pub mod zoom;

/// Images, PDF and CSV are previewed up to this size (= the editor's read limit).
pub const PREVIEW_MAX: u64 = 64 * 1024 * 1024;
/// Rendered Markdown/HTML text up to this size (also for large-view files).
pub const RENDER_TEXT_MAX: u64 = 4 * 1024 * 1024;
/// Images inside a Markdown/HTML document, each.
pub const DOC_IMAGE_MAX: u64 = 16 * 1024 * 1024;
/// Images loaded per Markdown/HTML document.
pub const DOC_IMAGES: usize = 50;
/// Play over this size asks first (owner, round 13 follow-up).
pub const PLAY_CONFIRM: u64 = 500 * 1000 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    WebP,
    Bmp,
    Tiff,
    Ico,
}

impl ImageFormat {
    pub fn label(self) -> &'static str {
        match self {
            ImageFormat::Png => "PNG",
            ImageFormat::Jpeg => "JPEG",
            ImageFormat::Gif => "GIF",
            ImageFormat::WebP => "WebP",
            ImageFormat::Bmp => "BMP",
            ImageFormat::Tiff => "TIFF",
            ImageFormat::Ico => "ICO",
        }
    }

    pub fn of(f: ::image::ImageFormat) -> Option<ImageFormat> {
        Some(match f {
            ::image::ImageFormat::Png => ImageFormat::Png,
            ::image::ImageFormat::Jpeg => ImageFormat::Jpeg,
            ::image::ImageFormat::Gif => ImageFormat::Gif,
            ::image::ImageFormat::WebP => ImageFormat::WebP,
            ::image::ImageFormat::Bmp => ImageFormat::Bmp,
            ::image::ImageFormat::Tiff => ImageFormat::Tiff,
            ::image::ImageFormat::Ico => ImageFormat::Ico,
            _ => return None,
        })
    }

    pub fn to_image(self) -> ::image::ImageFormat {
        match self {
            ImageFormat::Png => ::image::ImageFormat::Png,
            ImageFormat::Jpeg => ::image::ImageFormat::Jpeg,
            ImageFormat::Gif => ::image::ImageFormat::Gif,
            ImageFormat::WebP => ::image::ImageFormat::WebP,
            ImageFormat::Bmp => ::image::ImageFormat::Bmp,
            ImageFormat::Tiff => ::image::ImageFormat::Tiff,
            ImageFormat::Ico => ::image::ImageFormat::Ico,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    Image(ImageFormat),
    Svg,
    Markdown,
    Html,
    Csv { tsv: bool },
    Pdf,
    Video,
    Audio,
}

impl PreviewKind {
    /// "PNG image", "PDF file"… for messages.
    pub fn noun(self) -> String {
        match self {
            PreviewKind::Image(f) => format!("{} image", f.label()),
            PreviewKind::Svg => "SVG image".into(),
            PreviewKind::Markdown => "Markdown file".into(),
            PreviewKind::Html => "HTML file".into(),
            PreviewKind::Csv { tsv: true } => "TSV file".into(),
            PreviewKind::Csv { tsv: false } => "CSV file".into(),
            PreviewKind::Pdf => "PDF file".into(),
            PreviewKind::Video => "video".into(),
            PreviewKind::Audio => "audio file".into(),
        }
    }

    /// Text kinds open through the editor's read path.
    pub fn is_text(self) -> bool {
        matches!(
            self,
            PreviewKind::Svg | PreviewKind::Markdown | PreviewKind::Html
        )
    }
}

fn extension(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() || !ext.is_empty()).then(|| ext.to_ascii_lowercase())
}

/// The view a file name asks for (contracts/desktop.md "Opening files" 1).
pub fn kind_for_name(name: &str) -> Option<PreviewKind> {
    use PreviewKind::*;
    Some(match extension(name)?.as_str() {
        "png" => Image(ImageFormat::Png),
        "jpg" | "jpeg" | "jpe" => Image(ImageFormat::Jpeg),
        "gif" => Image(ImageFormat::Gif),
        "webp" => Image(ImageFormat::WebP),
        "bmp" | "dib" => Image(ImageFormat::Bmp),
        "tif" | "tiff" => Image(ImageFormat::Tiff),
        "ico" => Image(ImageFormat::Ico),
        "svg" => Svg,
        "md" | "markdown" | "mdown" | "mkd" => Markdown,
        "html" | "htm" | "xhtml" => Html,
        "csv" => Csv { tsv: false },
        "tsv" => Csv { tsv: true },
        "pdf" => Pdf,
        "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "flv" | "mpg" | "mpeg" | "3gp"
        | "ogv" => Video,
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "wma" | "aif"
        | "aiff" => Audio,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmed {
    Ok(PreviewKind),
    /// The content is not that kind; `text` when it reads as text.
    NotValid {
        text: bool,
    },
}

/// Whether bytes read as text: valid UTF-8 (a cut last character allowed)
/// without NUL in the first 8 KiB.
pub fn looks_like_text(head: &[u8]) -> bool {
    let head = &head[..head.len().min(8192)];
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none(),
    }
}

/// Confirms a kind from the leading bytes: raster images by their magic
/// (which may name another raster format), PDF by `%PDF-` within the first
/// 1024 bytes; other kinds pass.
pub fn confirm(kind: PreviewKind, head: &[u8]) -> Confirmed {
    match kind {
        PreviewKind::Image(_) => match ::image::guess_format(head).ok().and_then(ImageFormat::of) {
            Some(f) => Confirmed::Ok(PreviewKind::Image(f)),
            None => Confirmed::NotValid {
                text: looks_like_text(head),
            },
        },
        PreviewKind::Pdf => {
            let first = &head[..head.len().min(1024)];
            if first.windows(5).any(|w| w == b"%PDF-") {
                Confirmed::Ok(kind)
            } else {
                Confirmed::NotValid {
                    text: looks_like_text(head),
                }
            }
        }
        k => Confirmed::Ok(k),
    }
}

/// "Open with system app" / Play allowlist: every previewable extension,
/// never programs, scripts or shortcuts.
pub fn openable_externally(name: &str) -> bool {
    kind_for_name(name).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_in_both_cases() {
        for (name, kind) in [
            ("a.png", PreviewKind::Image(ImageFormat::Png)),
            ("A.JPG", PreviewKind::Image(ImageFormat::Jpeg)),
            ("x.Jpe", PreviewKind::Image(ImageFormat::Jpeg)),
            ("x.dib", PreviewKind::Image(ImageFormat::Bmp)),
            ("x.TIF", PreviewKind::Image(ImageFormat::Tiff)),
            ("favicon.ico", PreviewKind::Image(ImageFormat::Ico)),
            ("i.SVG", PreviewKind::Svg),
            ("README.md", PreviewKind::Markdown),
            ("notes.MKD", PreviewKind::Markdown),
            ("r.xhtml", PreviewKind::Html),
            ("d.tsv", PreviewKind::Csv { tsv: true }),
            ("d.CSV", PreviewKind::Csv { tsv: false }),
            ("p.pdf", PreviewKind::Pdf),
            ("v.webm", PreviewKind::Video),
            ("v.3GP", PreviewKind::Video),
            ("s.opus", PreviewKind::Audio),
            ("s.AIFF", PreviewKind::Audio),
        ] {
            assert_eq!(kind_for_name(name), Some(kind), "{name}");
        }
        for none in [
            "main.ts",
            "x.rs",
            "Makefile",
            "archive.tar.gz",
            "noext",
            ".bashrc",
        ] {
            assert_eq!(kind_for_name(none), None, "{none}");
        }
    }

    #[test]
    fn content_decides_raster_format_and_pdf() {
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0];
        jpeg.extend_from_slice(&[0; 32]);
        assert_eq!(
            confirm(PreviewKind::Image(ImageFormat::Png), &jpeg),
            Confirmed::Ok(PreviewKind::Image(ImageFormat::Jpeg))
        );
        assert_eq!(
            confirm(PreviewKind::Image(ImageFormat::Png), b"hello, this is text"),
            Confirmed::NotValid { text: true }
        );
        assert_eq!(
            confirm(PreviewKind::Image(ImageFormat::Png), &[0, 1, 2, 3, 0, 9]),
            Confirmed::NotValid { text: false }
        );
        let mut pdf = b"\xEF\xBB\xBFjunk".to_vec();
        pdf.extend_from_slice(&[b' '; 900]);
        pdf.extend_from_slice(b"%PDF-1.7\n");
        assert_eq!(
            confirm(PreviewKind::Pdf, &pdf),
            Confirmed::Ok(PreviewKind::Pdf)
        );
        let mut late = vec![b' '; 1100];
        late.extend_from_slice(b"%PDF-1.7");
        assert_eq!(
            confirm(PreviewKind::Pdf, &late),
            Confirmed::NotValid { text: true }
        );
        assert_eq!(
            confirm(PreviewKind::Markdown, b"\0"),
            Confirmed::Ok(PreviewKind::Markdown)
        );
    }

    #[test]
    fn allowlist_refuses_programs_and_scripts() {
        for bad in [
            "x.exe", "x.bat", "x.cmd", "x.ps1", "x.vbs", "x.js", "x.hta", "x.lnk", "x.msi",
            "x.scr", "x.jar", "x.reg", "x.sh", "noext",
        ] {
            assert!(!openable_externally(bad), "{bad}");
        }
        for ok in [
            "a.png", "a.pdf", "a.html", "a.mp4", "a.csv", "a.md", "a.svg",
        ] {
            assert!(openable_externally(ok), "{ok}");
        }
    }
}
