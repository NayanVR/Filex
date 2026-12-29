//! Application entry point: logging, telemetry, and the main window.

use super::*;
use filex::launch::Browse;

/// Run the browsing UI, landing on `browse`. A target is classified
/// (file vs folder) here, before any window exists, so neither the
/// hand-off nor the first frame waits on the file system.
pub fn run(browse: Browse) {
    let process_started = std::time::Instant::now();
    let _logging_guard = filex::diagnostics::logging::init("filex");
    filex::diagnostics::telemetry::install_panic_hook("filex");
    // PostHog analytics + error tracking (UI process only; on-by-default,
    // opt-out). The `share_diagnostics` setting is consent and gates the
    // whole integration, so read it from disk before the app exists.
    // Builds without the `analytics` feature have no transport, which is
    // how the `filex-indexd` daemon is built.
    let settings = filex::settings::default_settings_file()
        .and_then(|file| filex::settings::Settings::load(&file).ok());
    let consent = settings.as_ref().is_some_and(|s| s.share_diagnostics);
    let analytics = fa::init("filex", env!("CARGO_PKG_VERSION"), consent);
    let launch = analytics::launch_kind(&browse);
    let browse = browse.normalize();
    let Some(primary) = startup::claim_instance(&browse) else {
        return;
    };
    // A startup line at the default level, so a blank log file means "not
    // writing", not "nothing happened". Names the log directory, and
    // slow-op warnings land here without any RUST_LOG.
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "filex starting — slow operations (>{SLOW_OP_MS}ms) log at warn; \
         set RUST_LOG=filex=debug for per-scan timing"
    );
    let app = gpui_platform::application().with_assets(ui::assets::Assets);
    // A click on the Dock icon while Filex runs without a window (macOS).
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            show(Browse::Default, cx);
        }
    });
    app.run(move |cx: &mut App| {
        init_app(cx);
        anywhere::start(settings.as_ref(), cx);
        #[cfg(target_os = "windows")]
        std::thread::spawn(|| {
            let started = std::env::current_exe()
                .map_err(anyhow::Error::from)
                .and_then(|exe| filex::hotkey::windows::ensure_running(&exe));
            if let Err(error) = started {
                tracing::warn!("the Win+E helper is not running: {error:#}");
            }
        });
        // Launches forwarded by later `filex <path>` runs arrive on the
        // single-instance thread; hop them onto the UI thread here.
        let (launch_tx, mut launch_rx) = futures::channel::mpsc::unbounded::<Browse>();
        if let Some(primary) = primary {
            primary.serve(move |browse| {
                launch_tx.unbounded_send(browse).ok();
            });
        }
        let window = open_workspace_window(WINDOW_SIZE, None, cx, |workspace, cx| {
            workspace.apply_launch(browse, false, cx)
        });
        if let Some(started) = analytics {
            analytics::track_launch(
                launch,
                started,
                settings.as_ref(),
                process_started.elapsed(),
            );
        }
        cx.spawn(async move |cx| {
            use futures::StreamExt as _;
            if let Err(error) = window.await {
                tracing::error!(%error, "failed to open the main window");
                cx.update(|cx| cx.quit());
                return;
            }
            while let Some(browse) = launch_rx.next().await {
                tracing::info!("forwarded launch");
                cx.update(|cx| show(browse, cx));
            }
        })
        .detach();
    });
    // Windows returns here once every window is gone; macOS never does.
    #[cfg(all(target_os = "windows", feature = "updater"))]
    services::install_update_on_exit();
}

const WINDOW_SIZE: gpui::Size<Pixels> = size(px(1120.), px(760.));

/// Bring Filex up on `browse`: a new tab in the window, or a new window when
/// it was closed.
pub(super) fn show(browse: Browse, cx: &mut App) {
    let window = (cx.windows().iter()).find_map(|window| window.downcast::<Workspace>());
    let shown = window.is_some_and(|window| {
        window
            .update(cx, |workspace, window, cx| {
                window.activate_window();
                workspace.apply_launch(browse.clone(), true, cx);
            })
            .is_ok()
    });
    if shown {
        cx.activate(true);
        return;
    }
    open_workspace_window(WINDOW_SIZE, None, cx, |workspace, cx| {
        workspace.apply_launch(browse, false, cx)
    })
    .detach_and_log_err(cx);
}

/// App-wide setup shared by the browser and the picker: fonts, a first
/// theme, Quit, and the lifecycle logging.
pub(super) fn init_app(cx: &mut App) {
    // Register the bundled UI font before anything renders.
    ui::fonts::register(cx);
    // A default theme so `cx.theme()` is valid from the first frame;
    // the workspace refines it against the real window appearance as
    // soon as a window exists (see `open_workspace_window`).
    cx.set_global(Theme::dark());
    cx.on_action(|_: &Quit, cx| {
        tracing::info!("quit requested (Quit action)");
        cx.quit();
    });
    // Every way the app can go away is logged, so "the window
    // disappeared" can be told apart from a crash (no line at all).
    cx.on_window_closed(|cx, _| {
        let remaining = cx.windows().len();
        tracing::info!(remaining, "window closed");
        if remaining == 0 && !anywhere::stays_running(cx) {
            cx.quit();
        }
    })
    .detach();
    cx.on_app_quit(|_| {
        // The session summary and anything unsent go to the spool on disk
        // (sent next launch). Local I/O only, never the network.
        fa::shutdown();
        async {
            tracing::info!("filex exiting");
        }
    })
    .detach();
}

/// Open a window holding a fresh [`Workspace`], wired to the OS
/// appearance. `setup` runs once the workspace exists, before the first
/// frame.
pub(super) fn open_workspace_window(
    window_size: gpui::Size<Pixels>,
    title: Option<SharedString>,
    cx: &mut App,
    setup: impl FnOnce(&mut Workspace, &mut Context<Workspace>) + 'static,
) -> gpui::Task<anyhow::Result<gpui::WindowHandle<Workspace>>> {
    let bounds = Bounds::centered(None, window_size, cx);
    let mut titlebar = platform::titlebar_options();
    if title.is_some() {
        titlebar.title = title;
    }
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(860.), px(520.))),
            titlebar: Some(titlebar),
            app_id: Some("dev.filex.app".into()),
            ..Default::default()
        },
        |window, cx| {
            cx.activate(true);
            let workspace = cx.new(|cx| {
                let mut workspace = Workspace::new(cx);
                setup(&mut workspace, cx);
                // Focus the workspace, not the search box, so the
                // app starts on the file list and single-key
                // shortcuts work at once. `/` moves focus in. A Save
                // picker starts in its file-name box instead.
                let focus = workspace.initial_focus(cx);
                window.focus(&focus, cx);
                workspace
            });
            // A window now exists, so its OS appearance is known:
            // resolve the theme against it, and keep it in sync as
            // the user flips the OS between light and dark.
            workspace.update(cx, |ws, cx| {
                ws.appearance = window.appearance();
                ws.apply_theme(cx);
            });
            // Losing focus mid-drag (Alt+Tab) hands the drag to the
            // OS; focus changes log at debug (RUST_LOG=filex=debug).
            workspace.update(cx, |_, cx| {
                cx.observe_window_activation(window, |ws, window, cx| {
                    let active = window.is_window_active();
                    tracing::debug!(active, "window activation");
                    if !active {
                        ws.deactivated_mid_drag(window, cx);
                    } else {
                        ws.check_edited_copies(cx);
                    }
                })
                .detach();
            });
            window
                .observe_window_appearance({
                    let workspace = workspace.downgrade();
                    move |window, cx| {
                        workspace
                            .update(cx, |ws, cx| {
                                ws.appearance = window.appearance();
                                ws.apply_theme(cx);
                            })
                            .ok();
                    }
                })
                .detach();
            workspace
        },
    )
}
