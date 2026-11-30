//! The GPUI application: window, glass title bar, dock, Pryzmat look.

pub mod pane;
pub mod platform;
pub mod prompt;
pub mod theme;
pub mod workspace;

use std::borrow::Cow;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

use crate::cli::Options;
use crate::ui::pane::TerminalPane;
use crate::ui::workspace::Workspace;

/// The bundled fonts (OFL, `assets/fonts`).
const FONTS: &[&[u8]] = &[
    include_bytes!("../../assets/fonts/InstrumentSans-Regular.ttf"),
    include_bytes!("../../assets/fonts/InstrumentSans-Medium.ttf"),
    include_bytes!("../../assets/fonts/InstrumentSans-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/MonaspaceNeon-Regular.otf"),
    include_bytes!("../../assets/fonts/MonaspaceNeon-Bold.otf"),
    include_bytes!("../../assets/fonts/MonaspaceNeon-Italic.otf"),
    include_bytes!("../../assets/fonts/MonaspaceNeon-BoldItalic.otf"),
];

/// Opens the window and runs until it closes (or the benchmark exits the process).
pub fn run(options: Options) {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            if let Err(error) = cx
                .text_system()
                .add_fonts(FONTS.iter().map(|f| Cow::Borrowed(*f)).collect())
            {
                eprintln!("divider: bundled fonts not loaded: {error}");
            }
            cx.bind_keys(crate::terminal::default_key_bindings());
            let mut window_options = TitleBar::window_options();
            window_options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1440.), px(900.)),
                cx,
            )));
            let opaque = options.opaque;
            let result = gpui_kit::open_window(window_options, cx, move |window, cx| {
                let look = theme::current(opaque, window);
                window.set_background_appearance(look.window_background());
                theme::install(look, window, cx);
                let bench = options.bench.clone();
                let replays = options.replays.clone();
                let remote = options.remote.clone();
                let workspace = cx.new(|cx| {
                    let mut workspace = Workspace::new(opaque, window, cx);
                    if bench.is_none() {
                        if replays.is_empty() && remote.is_none() {
                            // This computer: its daemon's sessions outlive the app (spec 006);
                            // on Windows the PowerShell pane until spec 007.
                            if cfg!(windows) {
                                let pane = cx.new(|cx| TerminalPane::local(window, cx));
                                workspace.add_pane(pane, window, cx);
                            } else {
                                workspace.reopen("local", true, window, cx);
                            }
                        }
                        if let Some(host) = &remote {
                            workspace.add_remote(host, window, cx);
                        }
                        for path in &replays {
                            workspace.add_replay(path, window, cx);
                        }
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
