//! SVG with our own `usvg` options (spec 022 research R3): every `href`
//! to a file, a share or the network is refused (usvg's default resolver
//! reads files on the PC, and a UNC path makes Windows connect to SMB);
//! only embedded PNG/JPEG/GIF/WebP `data:` pictures within the pixel bound
//! stay. Rendering is bounded to 8,192 px per side.

use std::io::Cursor;
use std::sync::{Arc, LazyLock};

use image::Frame;
use resvg::tiny_skia;
use usvg::{ImageHrefResolver, ImageKind, Options, Tree};

use super::image::{Bounds, Note, Picture, to_bgra};

/// The PC's fonts for SVG text, loaded once (read by the renderer only).
static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut db = usvg::fontdb::Database::new();
    db.load_system_fonts();
    Arc::new(db)
});

pub fn system_fonts() -> Arc<usvg::fontdb::Database> {
    FONTS.clone()
}
/// An embedded raster picture, when it is one we allow and within bounds.
fn data_image(data: Arc<Vec<u8>>) -> Option<ImageKind> {
    let format = image::guess_format(&data).ok()?;
    let (w, h) = image::ImageReader::with_format(Cursor::new(data.as_slice()), format)
        .into_dimensions()
        .ok()?;
    if u64::from(w) * u64::from(h) > Bounds::default().max_pixels {
        return None;
    }
    Some(match format {
        image::ImageFormat::Png => ImageKind::PNG(data),
        image::ImageFormat::Jpeg => ImageKind::JPEG(data),
        image::ImageFormat::Gif => ImageKind::GIF(data),
        image::ImageFormat::WebP => ImageKind::WEBP(data),
        _ => return None,
    })
}

/// Options that never resolve a reference outside the document.
pub fn options(fonts: Arc<usvg::fontdb::Database>) -> Options<'static> {
    Options {
        resources_dir: None,
        fontdb: fonts,
        image_href_resolver: ImageHrefResolver {
            resolve_data: Box::new(|_mime, data, _| data_image(data)),
            resolve_string: Box::new(|_, _| None),
        },
        ..Options::default()
    }
}

pub fn parse(bytes: &[u8], opts: &Options) -> Result<Tree, String> {
    Tree::from_data(bytes, opts).map_err(|e| e.to_string())
}

/// The drawing's own size in CSS pixels.
pub fn intrinsic(tree: &Tree) -> (f32, f32) {
    let s = tree.size();
    (s.width(), s.height())
}

/// Rasterises at `scale` (CSS px → device px), reduced so neither side
/// passes `max_side`.
pub fn render(tree: &Tree, scale: f32, max_side: u32) -> Result<Picture, String> {
    let (w, h) = intrinsic(tree);
    let mut scale = scale.max(0.001);
    let long = w.max(h) * scale;
    let mut notes = Vec::new();
    if long > max_side as f32 {
        scale *= max_side as f32 / long;
        notes.push(Note::Reduced);
    }
    let pw = ((w * scale).round() as u32).clamp(1, max_side);
    let ph = ((h * scale).round() as u32).clamp(1, max_side);
    let mut pixmap =
        tiny_skia::Pixmap::new(pw, ph).ok_or_else(|| "the drawing has no size".to_owned())?;
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut px: Vec<u8> = Vec::with_capacity((pw * ph * 4) as usize);
    for p in pixmap.pixels() {
        let c = p.demultiply();
        px.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    to_bgra(&mut px);
    let buf = image::RgbaImage::from_raw(pw, ph, px).ok_or("bad pixel buffer")?;
    Ok(Picture {
        frames: vec![Frame::new(buf)],
        size: (w.round().max(1.0) as u32, h.round().max(1.0) as u32),
        shown: (pw, ph),
        label: "SVG",
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> Options<'static> {
        options(Arc::new(usvg::fontdb::Database::new()))
    }

    fn images(tree: &Tree) -> usize {
        fn walk(g: &usvg::Group, n: &mut usize) {
            for c in g.children() {
                match c {
                    usvg::Node::Image(_) => *n += 1,
                    usvg::Node::Group(g) => walk(g, n),
                    _ => {}
                }
            }
        }
        let mut n = 0;
        walk(tree.root(), &mut n);
        n
    }

    fn png_data_url() -> String {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        use std::fmt::Write;
        // Hand-rolled base64 (the test needs no extra crate).
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in out.chunks(3) {
            let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for i in 0..4 {
                if i <= c.len() {
                    s.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        let mut url = String::new();
        write!(url, "data:image/png;base64,{s}").unwrap();
        url
    }

    #[test]
    fn references_outside_the_document_are_never_resolved() {
        let dir = std::env::temp_dir().join(format!("svg-refs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let local = dir.join("secret.png");
        image::RgbaImage::new(1, 1).save(&local).unwrap();
        #[cfg(unix)]
        let fifo = {
            // Reading a FIFO without a writer would hang the test.
            let f = dir.join("fifo.png");
            let c = std::ffi::CString::new(f.to_string_lossy().as_bytes()).unwrap();
            // SAFETY: a plain mkfifo on a path we own.
            assert_eq!(unsafe { libc_mkfifo(c.as_ptr()) }, 0);
            f
        };
        #[cfg(not(unix))]
        let fifo = local.clone();
        for href in [
            local.to_string_lossy().into_owned(),
            format!("file://{}", local.display()),
            fifo.to_string_lossy().into_owned(),
            r"\\host\share\x.png".to_owned(),
            "http://example.com/x.png".to_owned(),
            "secret.png".to_owned(),
        ] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image href="{href}" width="10" height="10"/><image xlink:href="{href}" width="10" height="10"/></svg>"#
            );
            let t = parse(svg.as_bytes(), &opts()).unwrap();
            assert_eq!(images(&t), 0, "{href}");
        }
    }

    #[cfg(unix)]
    unsafe fn libc_mkfifo(path: *const std::ffi::c_char) -> i32 {
        unsafe extern "C" {
            fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
        }
        unsafe { mkfifo(path, 0o600) }
    }

    #[test]
    fn data_rasters_are_drawn_and_nested_svg_is_refused() {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="{}" width="4" height="4"/></svg>"#,
            png_data_url()
        );
        let t = parse(svg.as_bytes(), &opts()).unwrap();
        assert_eq!(images(&t), 1);
        let p = render(&t, 1.0, 8192).unwrap();
        // Red (BGRA) in the middle.
        let px = p.frames[0].buffer().get_pixel(2, 2).0;
        assert_eq!(px, [0, 0, 255, 255]);
        let nested = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="data:image/svg+xml;utf8,&lt;svg xmlns='http://www.w3.org/2000/svg'/&gt;" width="4" height="4"/></svg>"#;
        assert_eq!(images(&parse(nested.as_bytes(), &opts()).unwrap()), 0);
    }

    #[test]
    fn entity_expansion_is_bounded() {
        let mut svg =
            String::from(r#"<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY a "aaaaaaaaaa">"#);
        for i in 1..10 {
            let prev = (b'a' + i - 1) as char;
            let cur = (b'a' + i) as char;
            svg.push_str(&format!(
                r#"<!ENTITY {cur} "{}">"#,
                format!("&{prev};").repeat(10)
            ));
        }
        svg.push_str(r#"]><svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text>&j;</text></svg>"#);
        let started = std::time::Instant::now();
        let _ = parse(svg.as_bytes(), &opts());
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn huge_view_boxes_are_clamped_and_zoom_scales() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100000" height="100000"><rect width="100000" height="100000" fill="blue"/></svg>"#;
        let t = parse(svg.as_bytes(), &opts()).unwrap();
        let p = render(&t, 1.0, 8192).unwrap();
        assert_eq!(p.shown, (8192, 8192));
        assert_eq!(p.size, (100_000, 100_000));
        assert_eq!(p.notes, vec![Note::Reduced]);
        let icon = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><circle cx="12" cy="12" r="10"/></svg>"#;
        let t = parse(icon.as_bytes(), &opts()).unwrap();
        assert_eq!(intrinsic(&t), (24.0, 24.0));
        assert_eq!(render(&t, 4.0, 8192).unwrap().shown, (96, 96));
    }
}
