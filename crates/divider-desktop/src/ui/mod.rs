//! The GPUI application: window, glass title bar, sidebar, dock, the Obserwatorium look.

pub mod changes;
pub mod dock_chrome;
pub mod editor;
pub mod editor_large;
pub mod editor_lsp;
pub mod files;
pub mod history;
pub mod hosts_view;
pub mod marks;
pub mod palette_view;
pub mod pane;
pub mod platform;
pub mod ports_view;
pub mod preview;
pub mod preview_pdf;
pub mod preview_table;
pub mod preview_text;
pub mod prompt;
pub mod quake;
pub mod shell;
pub mod sidebar;
pub mod task;
pub mod theme;
pub mod updates_view;
pub mod vault;
pub mod window;
pub mod workspace;

use std::borrow::Cow;

use gpui_kit::*;

use crate::cli::Options;
use crate::settings::Settings;
use crate::ui::shell::{Shell, WindowKind};
use crate::ui::window::Place;
use crate::ui::workspace::Kind;
use crate::windowing::{placement, state};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [Film, Key, Music, Pin, PinOff, FilePen, GitBranch]
);

/// The component icon bundle plus the icons spec 011 adds (sign-in key, pin toggle), the
/// media card's glyphs (spec 022) and the agent counter and tab-set marks (spec 024).
struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut all = gpui_kit::assets::Assets.list(path)?;
        all.extend(ExtraIcons.list(path)?);
        Ok(all)
    }
}

/// The bundled fonts (Geist 1.9.2, SIL OFL 1.1, `assets/fonts`).
const FONTS: &[&[u8]] = &[
    include_bytes!("../../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../../assets/fonts/GeistMono-Bold.ttf"),
    include_bytes!("../../assets/fonts/GeistMono-Italic.ttf"),
    include_bytes!("../../assets/fonts/GeistMono-BoldItalic.ttf"),
];

/// Opens the remembered windows (or the first one) and runs until Divider quits (or the
/// benchmark exits the process).
pub fn run(options: Options) {
    gpui_kit::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            if let Err(error) = cx
                .text_system()
                .add_fonts(FONTS.iter().map(|f| Cow::Borrowed(*f)).collect())
            {
                eprintln!("divider: bundled fonts not loaded: {error}");
            }
            cx.bind_keys(crate::terminal::default_key_bindings());
            let workspace_keys = workspace::key_bindings(options.demo, cx);
            cx.bind_keys(workspace_keys);
            let kind = if options.bench.is_some() {
                Kind::Bench
            } else if options.demo {
                Kind::Demo
            } else {
                Kind::Live
            };
            // The demo and the benchmark always show the default glass; only normal use reads
            // the owner's slider value.
            if kind == Kind::Live {
                crate::paste::set_image_paste_keys(Settings::load().image_paste_keys);
                crate::ports::set_auto_forward(Settings::load().ports_auto_forward);
                // Preview cache sweep (spec 022 research R10): age, then size, off the UI thread.
                std::thread::spawn(|| {
                    crate::preview::cache::sweep_now(&crate::preview::cache::root(), &[]);
                });
            }
            // The window state belongs to one process (FR-010); the demo, the benchmark,
            // replays and `--remote` leave it alone (FR-011).
            let persist =
                kind == Kind::Live && options.replays.is_empty() && options.remote.is_none();
            let lock = if persist {
                state::lock_path()
                    .zip(state::windows_path())
                    .and_then(|(lock, path)| state::WindowLock::acquire(&lock).map(|l| (l, path)))
            } else {
                None
            };
            let saved = lock.as_ref().and_then(|(_, path)| state::load(path));
            let owner = lock.is_some();
            let shell = Shell::install(kind, options.opaque, lock, cx);
            if kind == Kind::Live {
                let rolled_back = options.rolled_back.clone();
                shell.update(cx, |s, _| s.set_rolled_back(rolled_back));
            }
            let (monitors, displays) = window::monitors(cx);
            let mut quake_record = None;
            match saved {
                Some(file) if !file.windows.is_empty() => {
                    if let Some(q) = file.quake {
                        shell.update(cx, |s, _| s.quake_height = q.height);
                        quake_record = Some(q.window);
                    }
                    // Back to front, so the front window opens last and ends in front.
                    for record in file.windows.into_iter().rev() {
                        let place = placement::resolve(record.placement.as_ref(), &monitors)
                            .map(|o| Place::on(o, &displays));
                        let id = record.id;
                        window::open(
                            &shell,
                            WindowKind::Normal,
                            id,
                            place,
                            cx,
                            move |ws, window, cx| {
                                ws.apply_record(record, window, cx);
                            },
                        );
                    }
                }
                _ => {
                    let place =
                        placement::resolve(None, &monitors).map(|o| Place::on(o, &displays));
                    let replays = options.replays.clone();
                    let remote = options.remote.clone();
                    let id = state::new_id(&[]);
                    let opened = window::open(
                        &shell,
                        WindowKind::Normal,
                        id,
                        place,
                        cx,
                        move |ws, window, cx| {
                            if kind != Kind::Live {
                                return;
                            }
                            // After an update from a build before spec 021: its `restart.json`.
                            let restart = crate::updater::restart_path().and_then(|p| {
                                crate::updater::take_restart(&p, crate::roster::now_ms())
                            });
                            if replays.is_empty() && remote.is_none() {
                                match restart {
                                    Some(record) if !record.panes.is_empty() => {
                                        ws.watch_local(cx);
                                        ws.restore(record, window, cx);
                                    }
                                    // This computer: its daemon's sessions outlive the app (spec 006).
                                    _ => ws.reopen("local", window, cx),
                                }
                            } else {
                                ws.watch_local(cx);
                            }
                            if let Some(host) = &remote {
                                ws.add_remote(host, window, cx);
                            }
                            for path in &replays {
                                ws.add_replay(path, window, cx);
                            }
                        },
                    );
                    let Some((handle, workspace)) = opened else {
                        std::process::exit(2);
                    };
                    if let Some(bench) = options.bench.clone() {
                        let remote = options.remote.clone();
                        let _ = handle.update(cx, |_, window, cx| {
                            crate::bench::runner::start(workspace, bench, remote, window, cx);
                        });
                    }
                }
            }
            // This computer and the pinned and recent hosts, watched quietly (spec 011 startup
            // policy); restored windows watch their own hosts as they open.
            shell.update(cx, |s, cx| {
                s.watch("local", divider_client::PromptPolicy::Initial, cx);
                s.start_hosts(cx);
            });
            // The quake key belongs to the process that owns the window state (Windows).
            if owner {
                quake::start(quake_record, cx);
            }
        });
}
