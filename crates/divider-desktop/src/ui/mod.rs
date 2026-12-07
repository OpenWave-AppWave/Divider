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
pub mod sidebar;
pub mod task;
pub mod theme;
pub mod updates_view;
pub mod vault;
pub mod workspace;

use std::borrow::Cow;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

use crate::cli::Options;
use crate::glass::Glass;
use crate::settings::Settings;
use crate::ui::theme::Look;
use crate::ui::workspace::{Kind, Workspace};

gpui_kit::assets::icon_assets!(ExtraIcons, [Film, Key, Music, Pin, PinOff]);

/// The component icon bundle plus the icons spec 011 adds (sign-in key, pin toggle) and the
/// media card's glyphs (spec 022).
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

/// Opens the window and runs until it closes (or the benchmark exits the process).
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
            let mut window_options = TitleBar::window_options();
            window_options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1440.), px(900.)),
                cx,
            )));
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
            let level = match kind {
                Kind::Live => Settings::load().terminal_level(),
                Kind::Demo | Kind::Bench => crate::glass::TERMINAL_DEFAULT,
            };
            let opaque = options.opaque;
            let result = gpui_kit::open_window(window_options, cx, move |window, cx| {
                let solid = opaque || !platform::glass_available();
                let look = Look::new(
                    theme::mode_for(window.appearance()),
                    Glass::new(level, solid),
                    kind == Kind::Bench || platform::reduced_motion(),
                );
                window.set_background_appearance(look.window_background());
                theme::install(look, window, cx);
                let bench = options.bench.clone();
                let replays = options.replays.clone();
                let remote = options.remote.clone();
                let rolled_back = options.rolled_back.clone();
                let workspace = cx.new(|cx| {
                    let mut workspace = Workspace::new(kind, opaque, level, window, cx);
                    if kind == Kind::Live {
                        workspace.set_rolled_back(rolled_back);
                        // After "Restart to update": the previous run's panes (spec 013).
                        let restart = crate::updater::restart_path().and_then(|p| {
                            crate::updater::take_restart(&p, crate::roster::now_ms())
                        });
                        if replays.is_empty() && remote.is_none() {
                            match restart {
                                Some(record) if !record.panes.is_empty() => {
                                    workspace.watch_local(cx);
                                    workspace.restore(record, window, cx);
                                }
                                // This computer: its daemon's sessions outlive the app (spec 006).
                                _ => workspace.reopen("local", window, cx),
                            }
                        } else {
                            workspace.watch_local(cx);
                        }
                        if let Some(host) = &remote {
                            workspace.add_remote(host, window, cx);
                        }
                        for path in &replays {
                            workspace.add_replay(path, window, cx);
                        }
                        // Pinned and recent hosts, watched quietly (spec 011 startup policy).
                        workspace.start_hosts(cx);
                    }
                    workspace
                });
                if let Some(bench) = bench {
                    crate::bench::runner::start(workspace.clone(), bench, remote, window, cx);
                }
                workspace
            });
            if let Err(error) = result {
                eprintln!("divider: cannot open the window: {error}");
                std::process::exit(2);
            }
        });
}
