//! PDF pages (spec 022 data-model.md "PDF", research R4): the layout of a
//! continuous page list, zoom, which pages are visible, the render queue,
//! and a worker thread that owns the parsed document (hayro's types are
//! not `Send`) and renders one page at a time, newest request first, with
//! panics caught per page.

use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::time::Duration;

/// A page not drawn in this long is shown as failed (the worker goes on).
pub const PAGE_TIMEOUT: Duration = Duration::from_secs(10);
/// Rendered pages are at most this many device pixels on a side.
pub const MAX_PAGE_SIDE: u32 = 8192;
/// Gap between pages (logical px).
pub const GAP: f32 = 8.0;
pub const MIN_PERCENT: f32 = 10.0;
pub const MAX_PERCENT: f32 = 800.0;
/// Logical pixels per point at 100 % (96 dpi / 72).
const PX_PER_PT: f32 = 96.0 / 72.0;

#[derive(Debug, Clone, PartialEq)]
pub struct PdfLayout {
    /// Page sizes in points, as displayed (rotation applied).
    pub pages: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PdfZoom {
    FitWidth,
    FitPage,
    Percent(f32),
}

impl PdfLayout {
    fn widest(&self) -> f32 {
        self.pages.iter().map(|p| p.0).fold(1.0, f32::max)
    }

    fn tallest(&self) -> f32 {
        self.pages.iter().map(|p| p.1).fold(1.0, f32::max)
    }

    /// The top of each page and the total height at `scale` (px per pt).
    pub fn tops(&self, scale: f32) -> (Vec<f32>, f32) {
        let mut y = 0.0;
        let tops = self
            .pages
            .iter()
            .map(|p| {
                let t = y;
                y += p.1 * scale + GAP;
                t
            })
            .collect();
        (tops, (y - GAP).max(0.0))
    }
}

/// Logical pixels per point.
pub fn page_scale(layout: &PdfLayout, zoom: PdfZoom, view_w: f32, view_h: f32) -> f32 {
    let pad = 2.0 * GAP;
    let fit_w = (view_w - pad).max(1.0) / layout.widest();
    match zoom {
        PdfZoom::FitWidth => fit_w,
        PdfZoom::FitPage => fit_w.min((view_h - pad).max(1.0) / layout.tallest()),
        PdfZoom::Percent(p) => p.clamp(MIN_PERCENT, MAX_PERCENT) / 100.0 * PX_PER_PT,
    }
}

/// The percentage a scale shows.
pub fn percent_of(scale: f32) -> f32 {
    scale / PX_PER_PT * 100.0
}

/// Pages touching the view, plus one neighbour on each side.
pub fn visible_pages(layout: &PdfLayout, scale: f32, scroll_y: f32, view_h: f32) -> Range<usize> {
    let (tops, _) = layout.tops(scale);
    if tops.is_empty() {
        return 0..0;
    }
    let bottom = scroll_y + view_h;
    let first = tops.partition_point(|t| *t <= scroll_y).saturating_sub(1);
    let last = tops.partition_point(|t| *t < bottom).max(first + 1);
    first.saturating_sub(1)..(last + 1).min(tops.len())
}

/// The page at the top third of the view ("Page N of M").
pub fn page_at(layout: &PdfLayout, scale: f32, scroll_y: f32, view_h: f32) -> usize {
    let (tops, _) = layout.tops(scale);
    tops.partition_point(|t| *t <= scroll_y + view_h / 3.0)
        .saturating_sub(1)
}

/// "57" → page index 56 when 1 ≤ 57 ≤ `count`.
pub fn parse_page(input: &str, count: usize) -> Option<usize> {
    let n: usize = input.trim().parse().ok()?;
    (1..=count).contains(&n).then(|| n - 1)
}

/// The next zoom step.
pub fn step(percent: f32, up: bool) -> f32 {
    const STEPS: [f32; 14] = [
        10., 25., 33., 50., 67., 75., 100., 125., 150., 200., 300., 400., 600., 800.,
    ];
    if up {
        STEPS
            .iter()
            .copied()
            .find(|s| *s > percent + 0.5)
            .unwrap_or(MAX_PERCENT)
    } else {
        STEPS
            .iter()
            .rev()
            .copied()
            .find(|s| *s < percent - 0.5)
            .unwrap_or(MIN_PERCENT)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderRequest {
    pub page: usize,
    /// Device pixels per point.
    pub scale: f32,
    pub generation: u64,
}

/// What the view wants rendered: the newest wish replaces older ones.
#[derive(Debug, Default)]
pub struct Queue {
    generation: u64,
    scale: f32,
    pages: Vec<usize>,
}

impl Queue {
    /// `pages` in priority order (visible first) at `scale`.
    pub fn set(&mut self, generation: u64, scale: f32, pages: Vec<usize>) {
        let mut seen = Vec::with_capacity(pages.len());
        for p in pages {
            if !seen.contains(&p) {
                seen.push(p);
            }
        }
        *self = Queue {
            generation,
            scale,
            pages: seen,
        };
    }

    pub fn next(&mut self) -> Option<RenderRequest> {
        if self.pages.is_empty() {
            return None;
        }
        Some(RenderRequest {
            page: self.pages.remove(0),
            scale: self.scale,
            generation: self.generation,
        })
    }
}

/// A rendered page in BGRA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    pub request: RenderRequest,
    pub result: Result<Bitmap, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    Encrypted,
    Damaged(String),
}

enum Msg {
    Want(u64, f32, Vec<usize>),
}

/// A document's worker thread; dropping it ends the thread after the page
/// it is drawing.
pub struct Worker {
    tx: mpsc::Sender<Msg>,
    pub results: mpsc::Receiver<Rendered>,
}

impl Worker {
    /// Parses `bytes` on a new thread; the page sizes or why it failed.
    pub fn open(bytes: Vec<u8>) -> Result<(Worker, PdfLayout), OpenError> {
        let (tx, rx) = mpsc::channel::<Msg>();
        let (out_tx, out_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("pdf".into())
            .spawn(move || run(bytes, &rx, &out_tx, &ready_tx))
            .map_err(|e| OpenError::Damaged(e.to_string()))?;
        let layout = ready_rx
            .recv()
            .unwrap_or_else(|_| Err(OpenError::Damaged("the PDF reader stopped".into())))?;
        Ok((
            Worker {
                tx,
                results: out_rx,
            },
            layout,
        ))
    }

    /// Replaces the wished pages (priority order) at `scale` device px/pt.
    pub fn want(&self, generation: u64, scale: f32, pages: Vec<usize>) {
        let _ = self.tx.send(Msg::Want(generation, scale, pages));
    }
}

fn open_pdf(bytes: Vec<u8>) -> Result<hayro::hayro_syntax::Pdf, OpenError> {
    match catch_unwind(AssertUnwindSafe(|| hayro::hayro_syntax::Pdf::new(bytes))) {
        Ok(Ok(pdf)) => Ok(pdf),
        Ok(Err(hayro::hayro_syntax::LoadPdfError::Decryption(_))) => Err(OpenError::Encrypted),
        Ok(Err(_)) => Err(OpenError::Damaged("the file is not a readable PDF".into())),
        Err(_) => Err(OpenError::Damaged("the PDF reader failed".into())),
    }
}

fn run(
    bytes: Vec<u8>,
    rx: &mpsc::Receiver<Msg>,
    out: &mpsc::Sender<Rendered>,
    ready: &mpsc::Sender<Result<PdfLayout, OpenError>>,
) {
    let pdf = match open_pdf(bytes) {
        Ok(p) => p,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let pages = pdf.pages();
    if pages.is_empty() {
        let _ = ready.send(Err(OpenError::Damaged("the PDF has no pages".into())));
        return;
    }
    let layout = PdfLayout {
        pages: pages.iter().map(|p| p.render_dimensions()).collect(),
    };
    if ready.send(Ok(layout)).is_err() {
        return;
    }
    let cache = hayro::RenderCache::new();
    let settings = hayro::hayro_interpret::InterpreterSettings::default();
    let mut queue = Queue::default();
    loop {
        // Take every wish that arrived; block only when nothing is left.
        let mut msg = if queue.pages.is_empty() {
            match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            }
        } else {
            None
        };
        loop {
            if let Some(Msg::Want(g, s, p)) = msg.take() {
                queue.set(g, s, p);
            }
            match rx.try_recv() {
                Ok(m) => msg = Some(m),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
        let Some(req) = queue.next() else { continue };
        let result = match pages.get(req.page) {
            None => Err("no such page".to_owned()),
            Some(page) => catch_unwind(AssertUnwindSafe(|| {
                render(page, &cache, &settings, req.scale)
            }))
            .unwrap_or_else(|_| Err("the page could not be drawn".into())),
        };
        if out
            .send(Rendered {
                request: req,
                result,
            })
            .is_err()
        {
            return;
        }
    }
}

fn render<'a>(
    page: &'a hayro::hayro_syntax::page::Page<'a>,
    cache: &hayro::RenderCache<'a>,
    settings: &hayro::hayro_interpret::InterpreterSettings,
    scale: f32,
) -> Result<Bitmap, String> {
    let (w, h) = page.render_dimensions();
    let mut s = scale.max(0.01);
    let long = w.max(h) * s;
    if long > MAX_PAGE_SIDE as f32 {
        s *= MAX_PAGE_SIDE as f32 / long;
    }
    if w * s < 1.0 || h * s < 1.0 {
        return Err("the page has no size".into());
    }
    let pixmap = hayro::render(
        page,
        cache,
        settings,
        &hayro::RenderSettings::default(),
        &hayro::PixmapSettings {
            x_scale: s,
            y_scale: s,
            bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        },
    );
    let (width, height) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
    let mut bgra = pixmap.take_rgba8(hayro::vello_cpu::peniko::ImageAlphaType::AlphaPremultiplied);
    super::image::to_bgra(&mut bgra);
    Ok(Bitmap {
        width,
        height,
        bgra,
    })
}

#[cfg(test)]
pub(crate) mod fixtures {
    /// A PDF with one page per `(width, height, content)`, offsets computed.
    pub fn pdf(pages: &[(u32, u32, &str)]) -> Vec<u8> {
        let mut objs: Vec<String> = Vec::new();
        let n = pages.len();
        // 1 catalog, 2 pages, 3 font, then (page, content) pairs.
        objs.push("<< /Type /Catalog /Pages 2 0 R >>".into());
        let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 4 + 2 * i)).collect();
        objs.push(format!(
            "<< /Type /Pages /Kids [{}] /Count {n} >>",
            kids.join(" ")
        ));
        objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
        for (i, (w, h, content)) in pages.iter().enumerate() {
            objs.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",
                5 + 2 * i
            ));
            objs.push(format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ));
        }
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes(),
        );
        for off in offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objs.len() + 1
            )
            .as_bytes(),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> PdfLayout {
        PdfLayout {
            pages: vec![
                (600.0, 800.0),
                (600.0, 800.0),
                (800.0, 600.0),
                (600.0, 800.0),
            ],
        }
    }

    #[test]
    fn scales_and_tops() {
        let l = layout();
        assert_eq!(page_scale(&l, PdfZoom::FitWidth, 816.0, 500.0), 1.0);
        assert_eq!(page_scale(&l, PdfZoom::FitPage, 816.0, 416.0), 0.5);
        assert!(
            (percent_of(page_scale(&l, PdfZoom::Percent(100.0), 1.0, 1.0)) - 100.0).abs() < 0.01
        );
        assert!(
            (percent_of(page_scale(&l, PdfZoom::Percent(5000.0), 1.0, 1.0)) - 800.0).abs() < 0.01
        );
        let (tops, total) = l.tops(1.0);
        assert_eq!(tops, vec![0.0, 808.0, 1616.0, 2224.0]);
        assert_eq!(total, 3024.0);
    }

    #[test]
    fn visible_pages_include_neighbours() {
        let l = layout();
        assert_eq!(visible_pages(&l, 1.0, 0.0, 500.0), 0..2);
        assert_eq!(visible_pages(&l, 1.0, 900.0, 500.0), 0..3);
        assert_eq!(visible_pages(&l, 1.0, 1700.0, 1000.0), 1..4);
        assert_eq!(
            visible_pages(&PdfLayout { pages: vec![] }, 1.0, 0.0, 10.0),
            0..0
        );
        assert_eq!(page_at(&l, 1.0, 0.0, 600.0), 0);
        assert_eq!(page_at(&l, 1.0, 700.0, 600.0), 1);
        assert_eq!(page_at(&l, 1.0, 5000.0, 600.0), 3);
    }

    #[test]
    fn go_to_page_and_steps() {
        assert_eq!(parse_page(" 57 ", 100), Some(56));
        assert_eq!(parse_page("0", 100), None);
        assert_eq!(parse_page("101", 100), None);
        assert_eq!(parse_page("x", 100), None);
        assert_eq!(step(100.0, true), 125.0);
        assert_eq!(step(100.0, false), 75.0);
        assert_eq!(step(800.0, true), 800.0);
        assert_eq!(step(10.0, false), 10.0);
    }

    #[test]
    fn the_newest_wish_wins_and_pages_are_unique() {
        let mut q = Queue::default();
        q.set(1, 1.0, vec![3, 4, 3]);
        assert_eq!(q.next().map(|r| (r.page, r.generation)), Some((3, 1)));
        q.set(2, 2.0, vec![7]);
        let r = q.next().unwrap();
        assert_eq!((r.page, r.scale, r.generation), (7, 2.0, 2));
        assert_eq!(q.next(), None);
    }

    #[test]
    fn worker_renders_pages_of_different_sizes() {
        let text = "BT /F1 24 Tf 20 100 Td (Hello PDF) Tj ET";
        let vector = "0 0 1 rg 10 10 100 50 re f";
        let bytes = fixtures::pdf(&[(200, 300, text), (400, 200, vector)]);
        let (w, layout) = Worker::open(bytes).unwrap();
        assert_eq!(layout.pages, vec![(200.0, 300.0), (400.0, 200.0)]);
        w.want(1, 2.0, vec![1, 0]);
        let a = w.results.recv_timeout(PAGE_TIMEOUT).unwrap();
        let b = w.results.recv_timeout(PAGE_TIMEOUT).unwrap();
        assert_eq!(a.request.page, 1);
        let bm = a.result.unwrap();
        assert_eq!((bm.width, bm.height), (800, 400));
        // The blue rectangle (BGRA) near the bottom-left corner.
        let y = 400 - 40;
        let i = ((y * 800 + 60) * 4) as usize;
        assert_eq!(&bm.bgra[i..i + 4], &[255, 0, 0, 255]);
        let text_page = b.result.unwrap();
        assert_eq!((text_page.width, text_page.height), (400, 600));
        assert!(
            text_page.bgra.chunks(4).any(|p| p[0] < 128),
            "no text drawn"
        );
    }

    #[test]
    fn huge_pages_are_capped() {
        let bytes = fixtures::pdf(&[(14_400, 14_400, "")]);
        let (w, _) = Worker::open(bytes).unwrap();
        w.want(1, 4.0, vec![0]);
        let bm = w
            .results
            .recv_timeout(PAGE_TIMEOUT)
            .unwrap()
            .result
            .unwrap();
        assert_eq!((bm.width, bm.height), (MAX_PAGE_SIDE, MAX_PAGE_SIDE));
    }

    #[test]
    fn damaged_and_locked_files_say_why() {
        assert!(matches!(
            Worker::open(b"%PDF-1.4\nnot a pdf at all".to_vec()),
            Err(OpenError::Damaged(_))
        ));
        assert!(matches!(
            Worker::open(Vec::new()),
            Err(OpenError::Damaged(_))
        ));
        // A broken xref offset: repaired or refused, never a panic.
        let mut broken = fixtures::pdf(&[(100, 100, "")]);
        let at = broken.windows(9).position(|w| w == b"startxref").unwrap();
        broken.truncate(at);
        broken.extend_from_slice(b"startxref\n999999\n%%EOF\n");
        let _ = Worker::open(broken);
        let locked = include_bytes!("../../tests/fixtures/preview/locked.pdf");
        assert_eq!(
            Worker::open(locked.to_vec()).err(),
            Some(OpenError::Encrypted)
        );
    }
}
