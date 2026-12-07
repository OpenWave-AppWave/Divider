//! Bounded image decoding (spec 022 data-model.md "Image", research R3):
//! the header is checked before any pixel is decoded, allocations are
//! capped, animations stop at a frame budget, big pictures are reduced to
//! what the GPU atlas takes, and frames come out as BGRA for GPUI.

use std::io::Cursor;

use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageReader, Limits, RgbaImage};

use super::ImageFormat;

/// What one picture may cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    /// Pixels per frame (100 megapixels).
    pub max_pixels: u64,
    /// Bytes the decoder may allocate (512 MiB).
    pub max_alloc: u64,
    /// Bytes of all animation frames (256 MiB).
    pub max_anim: u64,
    /// Longest shown side (8,192 px).
    pub max_side: u32,
}

impl Default for Bounds {
    fn default() -> Self {
        Bounds {
            max_pixels: 100_000_000,
            max_alloc: 512 * 1024 * 1024,
            max_anim: 256 * 1024 * 1024,
            max_side: 8192,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// Shown smaller than its real size.
    Reduced,
    /// An animation over the frame budget: only its first frame.
    FirstFrameOnly,
}

/// A decoded picture: BGRA frames (with their delays) at most `max_side`
/// on a side, the real upright size and the shown size.
pub struct Picture {
    pub frames: Vec<Frame>,
    pub size: (u32, u32),
    pub shown: (u32, u32),
    pub label: &'static str,
    pub notes: Vec<Note>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("frames", &self.frames.len())
            .field("size", &self.size)
            .field("shown", &self.shown)
            .field("label", &self.label)
            .field("notes", &self.notes)
            .finish()
    }
}

impl Picture {
    pub fn animated(&self) -> bool {
        self.frames.len() > 1
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    TooLarge { w: u32, h: u32 },
    NotValid(String),
}

impl DecodeError {
    /// The message's two lines.
    pub fn lines(&self) -> (String, String) {
        match self {
            DecodeError::TooLarge { w, h } => (
                "Too large to preview".into(),
                format!("{w} × {h} px — more than 100 megapixels"),
            ),
            DecodeError::NotValid(why) => ("Not a valid image".into(), why.clone()),
        }
    }
}

fn invalid(e: impl std::fmt::Display) -> DecodeError {
    DecodeError::NotValid(e.to_string())
}

fn limits(b: &Bounds) -> Limits {
    let mut l = Limits::default();
    l.max_image_width = Some(32_768);
    l.max_image_height = Some(32_768);
    l.max_alloc = Some(b.max_alloc);
    l
}

/// RGBA → BGRA in place.
pub fn to_bgra(px: &mut [u8]) {
    for p in px.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
}

/// Reduces `img` so its longest side is at most `max_side`.
fn fit(img: RgbaImage, max_side: u32) -> (RgbaImage, bool) {
    let (w, h) = img.dimensions();
    let long = w.max(h);
    if long <= max_side {
        return (img, false);
    }
    let scale = max_side as f64 / long as f64;
    let nw = ((w as f64 * scale).round() as u32).max(1);
    let nh = ((h as f64 * scale).round() as u32).max(1);
    (
        image::imageops::resize(&img, nw, nh, FilterType::Triangle),
        true,
    )
}

/// Decodes `bytes` within `bounds` (on a background thread).
pub fn decode(bytes: &[u8], bounds: &Bounds) -> Result<Picture, DecodeError> {
    let format = image::guess_format(bytes)
        .ok()
        .and_then(ImageFormat::of)
        .ok_or_else(|| invalid("unknown or unsupported image format"))?;
    let (w, h) = ImageReader::with_format(Cursor::new(bytes), format.to_image())
        .into_dimensions()
        .map_err(invalid)?;
    if u64::from(w) * u64::from(h) > bounds.max_pixels {
        return Err(DecodeError::TooLarge { w, h });
    }
    let label = format.label();
    let animated = match format {
        ImageFormat::Gif => {
            let mut d = GifDecoder::new(Cursor::new(bytes)).map_err(invalid)?;
            d.set_limits(limits(bounds)).map_err(invalid)?;
            Some(frames(d.into_frames(), (w, h), bounds)?)
        }
        ImageFormat::WebP => {
            let mut d = WebPDecoder::new(Cursor::new(bytes)).map_err(invalid)?;
            if d.has_animation() {
                d.set_limits(limits(bounds)).map_err(invalid)?;
                Some(frames(d.into_frames(), (w, h), bounds)?)
            } else {
                None
            }
        }
        _ => None,
    };
    // A one-frame result (or an animation over budget) is drawn as a still
    // picture, keeping the note.
    let mut carried = Vec::new();
    if let Some((mut list, mut notes)) = animated {
        if list.len() <= 1 {
            carried = notes;
        } else {
            let (fw, fh) = list[0].buffer().dimensions();
            let mut shown = (fw, fh);
            if fw.max(fh) > bounds.max_side {
                // A huge animation: its first frame, reduced.
                let (img, _) = fit(list.swap_remove(0).into_buffer(), bounds.max_side);
                shown = img.dimensions();
                list = vec![Frame::new(img)];
                notes.extend([Note::FirstFrameOnly, Note::Reduced]);
            }
            for f in &mut list {
                to_bgra(f.buffer_mut());
            }
            return Ok(Picture {
                frames: list,
                size: (fw, fh),
                shown,
                label,
                notes,
            });
        }
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format.to_image());
    reader.limits(limits(bounds));
    let mut decoder = reader.into_decoder().map_err(invalid)?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(invalid)?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    let rgba = img.into_rgba8();
    let size = rgba.dimensions();
    let (mut rgba, reduced) = fit(rgba, bounds.max_side);
    let shown = rgba.dimensions();
    to_bgra(&mut rgba);
    Ok(Picture {
        frames: vec![Frame::new(rgba)],
        size,
        shown,
        label,
        notes: {
            if reduced {
                carried.push(Note::Reduced);
            }
            carried
        },
    })
}

/// Collects animation frames until their total passes `max_anim`; then
/// only the first frame stays.
fn frames(
    it: image::Frames<'_>,
    (w, h): (u32, u32),
    bounds: &Bounds,
) -> Result<(Vec<Frame>, Vec<Note>), DecodeError> {
    let per = u64::from(w) * u64::from(h) * 4;
    let mut out = Vec::new();
    let mut total = 0u64;
    for f in it {
        let f = f.map_err(invalid)?;
        total += per.max(f.buffer().len() as u64);
        if total > bounds.max_anim && !out.is_empty() {
            out.truncate(1);
            return Ok((out, vec![Note::FirstFrameOnly]));
        }
        out.push(f);
    }
    if out.is_empty() {
        return Err(invalid("the animation has no frames"));
    }
    Ok((out, Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::GifEncoder;
    use image::{Delay, ImageEncoder, Rgba};

    fn png(img: &RgbaImage) -> Vec<u8> {
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(
                img.as_raw(),
                img.width(),
                img.height(),
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        out
    }

    fn crc(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for b in data {
            c ^= u32::from(*b);
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }

    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc(&body).to_be_bytes());
    }

    /// A PNG whose header claims `w × h` with almost no data.
    fn bomb(w: u32, h: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = w.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(
            &mut out,
            b"IDAT",
            &[0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01],
        );
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn a_decompression_bomb_is_refused_from_its_header() {
        let started = std::time::Instant::now();
        assert_eq!(
            decode(&bomb(30_000, 30_000), &Bounds::default()).unwrap_err(),
            DecodeError::TooLarge {
                w: 30_000,
                h: 30_000
            }
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn transparent_png_becomes_bgra_with_alpha() {
        let mut img = RgbaImage::new(2, 1);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, Rgba([0, 0, 255, 0]));
        let p = decode(&png(&img), &Bounds::default()).unwrap();
        assert_eq!(p.label, "PNG");
        assert_eq!((p.size, p.shown), ((2, 1), (2, 1)));
        assert_eq!(
            p.frames[0].buffer().as_raw(),
            &vec![0, 0, 255, 255, 255, 0, 0, 0]
        );
        assert!(p.notes.is_empty());
    }

    #[test]
    fn wide_images_are_reduced_with_the_real_size_kept() {
        let img = RgbaImage::new(9000, 100);
        let p = decode(&png(&img), &Bounds::default()).unwrap();
        assert_eq!(p.size, (9000, 100));
        assert_eq!(p.shown.0, 8192);
        assert_eq!(p.notes, vec![Note::Reduced]);
    }

    fn gif(frames: u32, side: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = GifEncoder::new(&mut out);
            for i in 0..frames {
                let img = RgbaImage::from_pixel(side, side, Rgba([(i * 20) as u8, 0, 0, 255]));
                e.encode_frame(Frame::from_parts(
                    img,
                    0,
                    0,
                    Delay::from_numer_denom_ms(50, 1),
                ))
                .unwrap();
            }
        }
        out
    }

    #[test]
    fn animations_play_within_the_budget_and_fall_back_to_one_frame() {
        let small = decode(&gif(3, 16), &Bounds::default()).unwrap();
        assert_eq!(small.frames.len(), 3);
        assert!(small.animated());
        let tight = Bounds {
            max_anim: 3 * 16 * 16 * 4 - 1,
            ..Bounds::default()
        };
        let cut = decode(&gif(10, 16), &tight).unwrap();
        assert_eq!(cut.frames.len(), 1);
        assert_eq!(cut.notes, vec![Note::FirstFrameOnly]);
    }

    /// A JPEG with an EXIF orientation tag (6: rotate 90° clockwise).
    fn rotated_jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([10, 200, 30]));
        let mut plain = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut plain)
            .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        let tiff: &[u8] = &[
            b'M', b'M', 0, 42, 0, 0, 0, 8, // header, IFD at 8
            0, 1, // one entry
            0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, // Orientation = 6
            0, 0, 0, 0, // no next IFD
        ];
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(tiff);
        let mut out = plain[..2].to_vec();
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&app1);
        out.extend_from_slice(&plain[2..]);
        out
    }

    #[test]
    fn exif_rotation_is_applied() {
        let p = decode(&rotated_jpeg(40, 20), &Bounds::default()).unwrap();
        assert_eq!(p.label, "JPEG");
        assert_eq!(p.size, (20, 40));
    }

    #[test]
    fn broken_and_foreign_bytes_are_not_valid() {
        assert!(matches!(
            decode(b"hello world", &Bounds::default()),
            Err(DecodeError::NotValid(_))
        ));
        let mut broken = png(&RgbaImage::new(64, 64));
        broken.truncate(broken.len() / 2);
        assert!(matches!(
            decode(&broken, &Bounds::default()),
            Err(DecodeError::NotValid(_))
        ));
    }

    #[test]
    fn ico_and_bmp_decode() {
        let img = RgbaImage::from_pixel(16, 16, Rgba([1, 2, 3, 255]));
        let mut ico = Vec::new();
        image::codecs::ico::IcoEncoder::new(&mut ico)
            .write_image(img.as_raw(), 16, 16, image::ExtendedColorType::Rgba8)
            .unwrap();
        assert_eq!(decode(&ico, &Bounds::default()).unwrap().label, "ICO");
        let mut bmp = Vec::new();
        image::codecs::bmp::BmpEncoder::new(&mut bmp)
            .write_image(img.as_raw(), 16, 16, image::ExtendedColorType::Rgba8)
            .unwrap();
        assert_eq!(decode(&bmp, &Bounds::default()).unwrap().size, (16, 16));
    }
}
