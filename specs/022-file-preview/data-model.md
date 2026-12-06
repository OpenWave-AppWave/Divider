# Data Model: File Preview (spec 022)

Types are Rust sketches; names are binding for the contracts, fields may gain private helpers.

## Protocol (`divider-proto::media`)

```rust
pub const STREAM_MEDIA_PROBE: &str = "media.probe";
pub const POSTER_MAX_WIDTH: u32 = 640;
pub const POSTER_MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const TEXT_MAX: usize = 200;          // tags and names, cut at a char boundary with "…"

#[derive(Serialize, Deserialize, Default)]
pub struct MediaParams {
    pub path: String,                     // absolute host path or ~ (015 path rules)
    #[serde(default = "yes")] pub poster: bool,
}

#[derive(Serialize, Deserialize, Default)]
pub struct MediaInfo {
    pub size: u64,                        // bytes (stat)
    pub mtime_ms: u64,                    // stat at probe time (lets the card notice a changed file)
    pub container: Option<String>,        // ffprobe format_name first entry, e.g. "mov", "matroska"
    pub container_long: Option<String>,   // format_long_name, ≤ TEXT_MAX
    pub duration_ms: Option<u64>,
    pub bit_rate: Option<u64>,            // bits/s
    pub video: Option<VideoStream>,       // first stream with codec_type=video and not attached_pic
    pub audio: Option<AudioStream>,       // first audio stream
    pub other_video: u32, pub other_audio: u32, pub subtitles: u32,
    pub cover: bool,                      // an attached picture exists
    pub title: Option<String>, pub artist: Option<String>, pub album: Option<String>,
    pub poster: PosterPlan,               // what follows the header
}

#[derive(Serialize, Deserialize)]
pub struct VideoStream { pub codec: String, pub profile: Option<String>, pub width: u32, pub height: u32,
    pub fps_milli: Option<u32> /* avg_frame_rate × 1000 */, pub rotation: i16 /* display matrix, degrees */ }

#[derive(Serialize, Deserialize)]
pub struct AudioStream { pub codec: String, pub sample_rate: Option<u32>, pub channels: Option<u16>,
    pub channel_layout: Option<String>, pub bit_rate: Option<u64> }

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PosterPlan { #[default] None, Follows, NoTool /* ffmpeg missing */ }

#[derive(Serialize, Deserialize)]
pub struct PosterHeader { pub format: String /* "png" */, pub size: u64, pub width: u32, pub height: u32 }

#[derive(Serialize, Deserialize)]
pub struct PosterFailed { pub poster_error: String /* "timeout" | "failed: <first stderr line>" */ }
```

`rpc.rs`: `capability::MEDIA = "media"` (requires `streams`, `files`); codes `MEDIA_UNSUPPORTED = 140`,
`MEDIA_NO_TOOL = 141` (data `{tool, tried}`), `MEDIA_PROBE_FAILED = 142`, `MEDIA_TIMEOUT = 143`,
`MEDIA_BUSY = 144`; 145–149 reserved.

## Host (`divider-core::media`)

```rust
struct Tools { ffprobe: Option<PathBuf>, ffmpeg: Option<PathBuf>, checked: Instant }  // re-check after 60 s when missing
struct MediaService { tools: Mutex<Tools>, slots: Semaphore /* 2 */, queued: AtomicU32 /* ≤ 8 */ }
fn parse_ffprobe(json: &[u8], size: u64, mtime_ms: u64) -> Result<MediaInfo, String>;  // pure, tested
fn poster_seek(duration_ms: Option<u64>, cover_only: bool) -> Duration;                // min(10 %, 10 s); 0
struct Limits { probe: 10 s, poster: 15 s, probe_out: 1 MiB, poster_out: 2 MiB, stderr: 4 KiB }
```

Lifecycle of one stream: validate params (015 path rules) → stat (regular file, else `WRONG_KIND`) →
acquire slot (queue ≤ 8 else `MEDIA_BUSY`) → ffprobe → header → (poster plan `Follows`) ffmpeg →
`PosterHeader` + bytes or `PosterFailed` → END. Cancel/connection end → kill the running child (group/
job), release the slot. Nothing persisted.

## Client (`divider-client`)

```rust
pub struct MediaProbe { pub info: MediaInfo, pub poster: Option<Vec<u8>>, pub poster_error: Option<String> }
impl Client {
    pub async fn media_probe(&self, path: &str, poster: bool) -> Result<MediaProbe, Error>;   // one retry after reconnect
    pub fn has_media(&self) -> bool;
    pub async fn read_bytes(&self, path: &str, max: u64, progress: impl FnMut(u64, u64)) -> Result<ReadFile, Error>;
    // ReadFile::Content for any file ≤ max (binary included); Skipped{size,binary,etag} when larger
}
```

## Desktop pure logic (`divider-desktop::preview`)

### Kind

```rust
pub enum PreviewKind { Image(ImageFormat), Svg, Markdown, Html, Csv { tsv: bool }, Pdf, Video, Audio }
pub enum ImageFormat { Png, Jpeg, Gif, WebP, Bmp, Tiff, Ico }
pub fn kind_for_name(name: &str) -> Option<PreviewKind>;       // extension table (contracts/desktop.md), case-insensitive
pub fn confirm(kind: PreviewKind, head: &[u8]) -> Confirmed;   // Image by magic (may switch format), Pdf "%PDF-" in first 1024 B
pub enum Confirmed { Ok(PreviewKind), NotValid { text: bool } }
pub const PREVIEW_MAX: u64 = 64 * 1024 * 1024;                 // = editor READ_MAX
pub const RENDER_TEXT_MAX: u64 = 4 * 1024 * 1024;
pub fn openable_externally(name: &str) -> bool;                 // allowlist = every extension of kind_for_name
```

### Image

```rust
pub struct Bounds { max_pixels: u64 /* 100 M */, max_alloc: u64 /* 512 MiB */, max_anim: u64 /* 256 MiB */, max_side: u32 /* 8192 */ }
pub struct Picture {
    pub frames: Vec<image::Frame>,       // BGRA, ≤ max_side, delays kept
    pub size: (u32, u32),                // real, upright
    pub shown: (u32, u32),               // after reduction
    pub format: ImageFormat,
    pub notes: Vec<Note>,                // Reduced, FirstFrameOnly
}
pub enum DecodeError { TooLarge { w: u32, h: u32 }, NotValid(String), Unsupported }
pub fn decode(bytes: &[u8], bounds: &Bounds) -> Result<Picture, DecodeError>;   // background thread
```

`ui` wraps `frames` into one `Arc<RenderImage>` per picture (built once; zoom never re-decodes).

### SVG

```rust
pub fn options(fonts: Arc<usvg::fontdb::Database>) -> usvg::Options<'static>;   // resolve_string → None, data: rasters only
pub fn parse(bytes: &[u8], opts: &usvg::Options) -> Result<usvg::Tree, String>;
pub fn intrinsic(tree: &usvg::Tree) -> (f32, f32);
pub fn render(tree: &usvg::Tree, scale: f32, max_side: u32) -> Result<Picture, String>;   // re-run on zoom change (150 ms debounce)
```

### Zoom

```rust
pub struct ZoomState { pub mode: ZoomMode, pub pan: (f32, f32) }
pub enum ZoomMode { Fit, Actual, Percent(f32) }                 // Percent clamped 1..=3200
pub const STEPS: &[f32] = &[1.,2.,3.,5.,8.,10.,15.,20.,25.,33.,50.,67.,75.,100.,125.,150.,200.,300.,400.,600.,800.,1200.,1600.,2400.,3200.];
pub fn fit_percent(img: (u32,u32), view: (f32,f32), scale_factor: f32) -> f32;   // min(100 at actual size, contain)
pub fn effective_percent(state: &ZoomState, img, view, scale_factor) -> f32;
pub fn step(current: f32, up: bool) -> f32;
pub fn zoom_at(state: &ZoomState, new_percent: f32, anchor: (f32,f32), img, view, sf) -> ZoomState;  // keeps the image point under the pointer
pub fn clamp_pan(state: &ZoomState, img, view, sf) -> (f32, f32);                // centred when smaller than the view
```

"Actual size" = one image pixel per device pixel: logical size = pixels / scale_factor.

### Links and images in documents

```rust
pub enum ImageRef { Host(String /* absolute host path */), Data { mime: String, bytes: Vec<u8> }, Blocked { reason: Blocked } }
pub enum LinkTarget { Host(String), External(String /* http/https/mailto */), None }
pub fn resolve_image(src: &str, doc_dir: &str, platform: HostPlatform) -> ImageRef;
pub fn resolve_link(href: &str, doc_dir: &str, platform: HostPlatform) -> LinkTarget;
pub fn normalise(dir: &str, rel: &str, platform: HostPlatform) -> Option<String>;   // percent-decodes, strips ?query/#fragment, resolves . and .., rejects leaving root, drive/UNC/absolute
pub struct DocImages { max: 50, each_max: 16 MiB, data_max: 4 MiB }
```

### Markdown

```rust
pub struct BlockMap { starts: Vec<u32> /* source line of each top-level block */ }
pub fn block_map(source: &str) -> BlockMap;            // from markdown::to_mdast positions
pub fn block_for_line(map: &BlockMap, top_line: u32) -> usize;
pub fn debounce(len: usize) -> Duration;              // 300 ms, 600 ms above 1 MiB
```

### CSV

```rust
pub enum Encoding { Utf8, Utf8Bom, Utf16Le, Utf16Be, Legacy(&'static encoding_rs::Encoding) }
pub fn detect_encoding(bytes: &[u8]) -> Encoding;      // BOM → UTF-8 check → chardetng
pub fn decode(bytes: &[u8], enc: Encoding) -> String; // lossy, replacement characters counted
pub enum Delimiter { Comma, Semicolon, Tab, Pipe }
pub fn sniff(text: &str, tsv: bool) -> Delimiter;
pub struct Table {
    text: String,
    records: Vec<u32>,        // index into `fields` where each record starts
    fields: Vec<(u32, u32)>,  // byte ranges into `text` (unquoted content kept as-is in a side buffer when unescaping is needed)
    unescaped: String,        // cells whose content differs from the raw slice (doubled quotes)
    pub columns: u32, pub truncated: Truncation,
}
pub struct Truncation { pub rows: bool, pub columns: bool, pub cells: u32 }
pub fn parse(text: String, d: Delimiter, cancel: &AtomicBool) -> Result<Table, Cancelled>;   // limits 1,000,000 × 1,000
impl Table { pub fn cell(&self, row: u32, col: u32) -> &str; pub fn rows(&self) -> u32; }
pub enum SortDir { Asc, Desc }
pub fn sort(table: &Table, col: u32, dir: SortDir, header: bool) -> Vec<u32>;   // permutation; numbers before text
pub fn column_widths(table: &Table, sample: u32) -> Vec<f32>;                   // chars, clamped
pub fn column_name(i: u32) -> String;                                           // A…Z, AA…
```

### PDF

```rust
pub struct PdfLayout { pub pages: Vec<(f32, f32)> /* points */, pub gap: f32 }
pub enum PdfZoom { FitWidth, FitPage, Percent(f32) /* 10..=800 */ }
pub fn page_scale(layout, zoom, view_width, view_height, sf) -> f32;
pub fn visible_pages(layout, scale, scroll_y, view_h) -> Range<usize>;   // plus one neighbour each side
pub fn page_at(layout, scale, scroll_y) -> usize;                        // "Page N of M"
pub struct RenderRequest { pub page: usize, pub scale: f32, pub generation: u64 }
pub struct Queue { /* newest-first, dedups by page, drops stale generations */ }
pub enum PageState { Pending, Ready(Arc<RenderImage-equivalent bytes>), Failed(String) }
pub enum OpenError { Encrypted, Damaged(String), TooLarge }
pub struct Worker { tx: Sender<RenderRequest>, rx: Receiver<(RenderRequest, Result<Bitmap, String>)> } // thread holds hayro::Pdf; catch_unwind per page
pub const PAGE_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_PAGE_SIDE: u32 = 8192;
```

### Media card

```rust
pub struct MediaCard { pub kind: Video|Audio, pub state: Probing | Ready(MediaProbe) | NoTool { host } | Old { host } | Failed(String),
                       pub play: PlayState }
pub enum PlayState { Idle, Downloading { done: u64, total: u64 }, Opening, Failed(String) }
pub fn duration_label(ms: u64) -> String;          // "0:42", "12:03", "1:02:03"
pub fn codec_label(name: &str) -> String;          // h264 → "H.264", hevc → "HEVC (H.265)", vp9 → "VP9", av1 → "AV1", aac → "AAC", pcm_s16le → "PCM 16-bit", unknown → uppercase
pub fn channels_label(n: u16, layout: Option<&str>) -> String;   // "Mono", "Stereo", "5.1", "8 channels"
pub fn facts(probe: &MediaProbe) -> Vec<(String /* label */, String /* value */)>;
```

### Preview cache

```rust
pub fn root() -> PathBuf;                                       // temp_dir()/Divider/open
pub fn key(host: &str, path: &str, size: u64, mtime_ms: u64) -> String;   // 16 hex of SHA-256(host \0 path \0 size \0 mtime_ms)
pub fn entry_path(root: &Path, key: &str, name: &str, windows: bool) -> PathBuf;   // 015 local_name_for
pub struct Entry { pub dir: PathBuf, pub size: u64, pub used: SystemTime, pub partial: bool }
pub fn plan_sweep(entries: &[Entry], now: SystemTime, max_bytes: u64 /* 2 GiB */, max_age: Duration /* 7 d */, keep: &[PathBuf] /* running downloads + the entry just made */) -> Vec<PathBuf>;
pub fn mark_downloaded(path: &Path) -> io::Result<()>;          // Windows: ":Zone.Identifier" ZoneId=3; elsewhere no-op
pub const OPEN_MAX: u64 = 4 * 1024 * 1024 * 1024;
```

### Settings (`desktop.json`, serde defaults)

| Field | Type | Default |
|---|---|---|
| `preview.markdown_side` | bool | true (Ctrl+K V toggles and persists) |
| `preview.html_view` | `"page"` \| `"code"` | `"page"` (the switch persists) |

### Editor card integration (`ui/editor.rs`)

```rust
pub enum Body { Loading { progress: Option<(u64, u64)> }, Editor(..), Large{..}, Summary{..}, Failed(String),
                Preview(PreviewBody) }               // NEW
pub enum PreviewBody { Image(Entity<ImageView>), Pdf(Entity<PdfView>), Table(Entity<TableView>), Media(Entity<MediaView>),
                       Rendered(Entity<RenderedView>) /* Markdown preview-only, HTML page */ }
pub enum ViewSwitch { None, SvgImageCode(bool), Markdown(MdMode /* Code | Side | Preview */), Html(HtmlView), Csv(CsvView /* Table | Code */) }
```

`Document` gains `kind: Option<PreviewKind>`, `switch: ViewSwitch`; the text kinds keep their
`EditorState` (Code) alongside the rendered entity, created lazily on first switch.

### Terminal links (`terminal/links.rs`)

```rust
pub enum FileLink { Host(String /* host path */), OtherMachine(String), NotFile }
pub fn file_link(url: &str, host_names: &[&str]) -> FileLink;   // "", "localhost", host's names → Host
```

## State transitions

**Preview document**: `Loading{progress}` → `Ready(view)` | `Failed(reason)` | `Summary` (too large);
`Ready` + `fs.changed` → re-read in background, swap on success (keep `ZoomState`/page/scroll/sort),
keep old on failure with a note; `fs.changed` deleted → `Ready` + "Deleted on disk" bar; disconnect →
unchanged until reconnect re-check.

**Media card**: `Probing` → `Ready` | `NoTool` | `Old` | `Failed`; reconnect during `Probing` → retry
once. `PlayState`: `Idle` → (cache hit) `Opening` → `Idle`; `Idle` → `Downloading` → `Opening` →
`Idle`; `Downloading` + Cancel/tab close → partial removed → `Idle`; error → `Failed` (Play again
allowed).

**PDF page**: `Pending` → `Ready` | `Failed`; zoom change → generation + 1, visible pages re-requested,
old bitmaps shown scaled until replaced.
