//! Settings › Integration: finding files from any app (`anywhere`, a plain
//! setting), and the opt-in "default file explorer", "system
//! Open/Save dialogs" and Win+E switches. Their truth lives in the OS
//! (registry on Windows, XDG files on Linux), not in the settings file, so
//! every read and write goes
//! through `filex::shell_integration` on the background executor.

use super::*;
use filex::shell_integration::{self as shell, Integration};

impl Workspace {
    /// Re-read what is registered. Called when the Integration page opens
    /// and after every change.
    pub(super) fn refresh_integration_status(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let status = cx
                .background_executor()
                .spawn(async { shell::status() })
                .await;
            this.update(cx, |this, cx| {
                this.integration_status = Some(status);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn set_integration(&mut self, which: Integration, on: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if on {
                        shell::register(which, &std::env::current_exe()?)
                    } else {
                        shell::unregister(which)
                    }
                })
                .await;
            fa::track(ev::IntegrationChanged {
                integration: match which {
                    Integration::DefaultExplorer => ev::IntegrationKind::DefaultExplorer,
                    Integration::Dialogs => ev::IntegrationKind::Dialogs,
                    Integration::WinE => ev::IntegrationKind::WinE,
                },
                on,
                ok: result.is_ok(),
            });
            this.update(cx, |this, cx| {
                if let Err(err) = result {
                    tracing::warn!("integration change failed: {err:#}");
                    this.notice = Some(format!("couldn't change the integration: {err:#}").into());
                }
                this.refresh_integration_status(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_integration(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let support = shell::support();
        let status = self.integration_status.unwrap_or_default();
        let windows = cfg!(target_os = "windows");
        let rows = [
            (
                Integration::DefaultExplorer,
                support.default_explorer,
                status.default_explorer,
                "default-explorer",
                "Default file explorer",
                if windows {
                    "Open folders and drives in filex instead of File Explorer. \
                     Places filex can't show, like Control Panel, still open in File Explorer."
                } else {
                    "Open folders in filex, and show downloads from your browser in filex."
                },
            ),
            (
                Integration::WinE,
                support.win_e,
                status.win_e,
                "win-e",
                "Open filex with Win+E",
                "Runs a small helper in the background that watches for this shortcut. \
                 While an app running as administrator is in front, Win+E still opens \
                 File Explorer.",
            ),
            (
                Integration::Dialogs,
                support.dialogs,
                status.dialogs,
                "system-dialogs",
                "Use filex for Open and Save dialogs (experimental)",
                if windows {
                    "Other apps show filex when you open or save a file. Apps that add their \
                     own controls to the dialog, and apps running as administrator, keep the \
                     standard dialog."
                } else {
                    "Apps that ask the desktop for a file dialog show filex. Needs \
                     xdg-desktop-portal 1.20 or newer; older versions keep the standard dialog."
                },
            ),
        ];
        let mut group = Vec::new();
        if anywhere::supported() {
            let settings = self.settings.read(cx).settings();
            let on = settings.find_anywhere;
            let keys = shortcuts::hint(anywhere::SHORTCUT, &settings.keyboard_shortcuts);
            let description = match anywhere::problem(cx).filter(|_| on) {
                Some(problem) => problem,
                None => format!(
                    "Press {keys} in any app to find a file, then open it or drag it out. \
                     Filex keeps running when you close its window; {} quits it.",
                    shortcuts::hint("quit", &settings.keyboard_shortcuts)
                )
                .into(),
            };
            group.push(
                ui::settings_pane::toggle_row(
                    theme,
                    "find-anywhere",
                    "Find files from any app",
                    description,
                    on,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.update_settings(cx, |s| s.find_anywhere = !s.find_anywhere);
                }))
                .into_any_element(),
            );
        }
        for (which, supported, on, id, title, description) in rows {
            if !supported {
                continue;
            }
            group.push(
                ui::settings_pane::toggle_row(theme, id, title, description, on)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.set_integration(which, !on, cx)),
                    )
                    .into_any_element(),
            );
        }
        ui::settings_pane::group(theme, group)
    }
}
