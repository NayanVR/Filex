//! SFTP and FTP servers in the workspace (docs/design-remote-fs.md): what a
//! signed-in server looks like in the sidebar, files opened from one, and
//! edits to them saved back. Signing in is `connect.rs`; copying, moving and
//! deleting go through [`ops`] like everything else.

use super::*;
use filex::remote::copies::{self, OpenCopy};

/// "Save the edited copy to the server?"
pub(super) struct EditedPrompt {
    remote: PathBuf,
    /// Someone changed the server's file meanwhile.
    conflict: bool,
}

/// A signed-in server, listed with the network drives.
pub(super) fn as_drive(server: &remote::Server) -> Drive {
    Drive {
        name: server.label(),
        path: server.root(),
        kind: DriveKind::Network,
        capacity: None,
        share: None,
    }
}

/// A file the system can read for `path`: itself, or a server file's local
/// copy. Blocking.
pub(super) fn readable(path: &Path) -> anyhow::Result<PathBuf> {
    if is_remote(path) {
        copies::preview(path)
    } else {
        Ok(path.to_path_buf())
    }
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

impl Workspace {
    /// Say that `what` can't be done when any of `paths` is on a server.
    pub(super) fn refuse_on_server(
        &mut self,
        paths: &[PathBuf],
        what: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let refused = paths.iter().any(|path| is_remote(path));
        if refused {
            self.notice = Some(format!("{what} isn’t available on servers").into());
            cx.notify();
        }
        refused
    }

    /// Open a server's file in its default app, through a local copy.
    /// Downloading is a job, so a big file shows progress and can be
    /// canceled.
    pub(super) fn open_from_server(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let name = file_name(&path);
        fa::track(ev::FileOpened {
            kind: ev::FileKind::of(&name, false),
            source: ev::OpenSource::Browse,
            app: ev::OpenApp::Default,
            ok: None,
        });
        // An edit not yet on the server is newer than what is there.
        let edited = self.open_copies.iter().find(|copy| copy.remote == path);
        let edited = edited.cloned();
        let progress = std::sync::Arc::new(ops::OpProgress::default());
        let job = self.push_job(format!("opening {name}"), progress.clone(), &path, cx);
        cx.spawn(async move |this, cx| {
            let opened = cx
                .background_executor()
                .spawn(async move {
                    match edited.filter(OpenCopy::is_edited) {
                        Some(copy) => Ok(copy),
                        None => OpenCopy::download(&path, &progress),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.jobs.retain(|other| other.id != job);
                match opened {
                    Ok(copy) => {
                        if let Err(err) = open_with_default_app(&copy.local) {
                            this.notice = Some(format!("couldn't open {name}: {err}").into());
                        }
                        this.open_copies.retain(|other| other.remote != copy.remote);
                        this.open_copies.push(copy);
                    }
                    Err(err) if err.is::<ops::OpCanceled>() => {
                        this.notice = Some("canceled".into());
                    }
                    Err(err) => {
                        this.notice = Some(format!("couldn't open {name}: {err:#}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn push_job(
        &mut self,
        label: String,
        progress: std::sync::Arc<ops::OpProgress>,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.next_job_id;
        self.next_job_id += 1;
        self.jobs.push(Job {
            id,
            label: label.into(),
            progress,
            paths: vec![path.to_path_buf()],
        });
        self.spawn_job_ticker(id, cx);
        cx.notify();
        id
    }

    /// Back in Filex, perhaps from the app a server's file was opened in:
    /// offer to save what changed.
    pub(super) fn check_edited_copies(&mut self, cx: &mut Context<Self>) {
        if self.open_copies.is_empty() || self.edited_prompt.is_some() {
            return;
        }
        let copies = self.open_copies.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let copy = copies.into_iter().find(OpenCopy::is_edited)?;
                    Some(EditedPrompt {
                        conflict: copy.server_changed(),
                        remote: copy.remote,
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                if found.is_some() && this.edited_prompt.is_none() {
                    this.edited_prompt = found;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Answer the prompt: save the copy to the server, or leave it.
    pub(super) fn resolve_edited(&mut self, save: bool, cx: &mut Context<Self>) {
        let Some(prompt) = self.edited_prompt.take() else {
            return;
        };
        cx.notify();
        let remote = prompt.remote;
        let Some(copy) = self.open_copies.iter_mut().find(|c| c.remote == remote) else {
            return;
        };
        let mut sending = copy.clone();
        // Not again for this edit, whether it is being sent or declined.
        copy.settle();
        if !save {
            let kept = display_path(&sending.local);
            self.notice = Some(format!("Not saved to the server. Your copy: {kept}").into());
            // There may be more than one edited file.
            self.check_edited_copies(cx);
            return;
        }
        let name = file_name(&remote);
        let progress = std::sync::Arc::new(ops::OpProgress::default());
        let job = self.push_job(format!("saving {name}"), progress.clone(), &remote, cx);
        cx.spawn(async move |this, cx| {
            let (sent, copy) = cx
                .background_executor()
                .spawn(async move { (sending.save_back(&progress), sending) })
                .await;
            this.update(cx, |this, cx| {
                this.jobs.retain(|other| other.id != job);
                this.notice = Some(match &sent {
                    Ok(()) => format!("Saved {name} to the server").into(),
                    Err(err) => format!(
                        "Couldn’t save {name} to the server: {err:#}. Your copy: {}",
                        display_path(&copy.local)
                    )
                    .into(),
                });
                // After a failure this still counts as edited, so the next
                // visit asks again.
                if let Some(slot) = this.open_copies.iter_mut().find(|c| c.local == copy.local) {
                    *slot = copy;
                }
                if sent.is_ok() {
                    this.check_edited_copies(cx);
                }
                this.refresh_after_op(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_edited_modal(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let prompt = self.edited_prompt.as_ref()?;
        let theme = *cx.theme();
        let name = file_name(&prompt.remote);
        let server = remote::RemotePath::of(&prompt.remote)?.server.label();
        let (message, save, variant) = if prompt.conflict {
            (
                format!(
                    "The file on {server} has changed or gone since you opened it. Saving \
                     replaces it with your copy."
                ),
                "Replace",
                ui::button::Variant::Danger,
            )
        } else {
            (
                format!("You changed it after opening it from {server}."),
                "Save to Server",
                ui::button::Variant::Primary,
            )
        };
        let answer = |save: bool| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| this.resolve_edited(save, cx))
        };
        Some(ui::modal::present(
            "edited-backdrop-in",
            // No click-away: this is someone's work.
            ui::modal::backdrop(&theme, "edited-backdrop").child(
                ui::modal::panel(&theme, "edited-panel")
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(ui::modal::intro(
                        ui::modal::glyph(&theme, "icons/server.svg", ui::modal::Tone::Neutral),
                        ui::modal::title(&theme, format!("Save “{name}” to the server?")),
                        ui::modal::message(&theme, message),
                    ))
                    .child(
                        ui::modal::buttons(&theme)
                            .child(
                                ui::modal::button(
                                    &theme,
                                    "edited-leave",
                                    "Don’t Save",
                                    ui::button::Variant::Secondary,
                                )
                                .on_click(answer(false)),
                            )
                            .child(
                                ui::modal::button(&theme, "edited-save", save, variant)
                                    .on_click(answer(true)),
                            ),
                    ),
            ),
        ))
    }

    /// Fetch a server's file, then show it in Quick Look if it is still the
    /// selected one: opening the viewer (`open`), or only while it stays up.
    pub(super) fn quick_look_server_file(&self, path: PathBuf, open: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let copy = cx
                .background_executor()
                .spawn({
                    let path = path.clone();
                    async move { copies::preview(&path) }
                })
                .await;
            this.update(cx, |this, cx| {
                if this.lead_item().map(|(lead, ..)| lead).as_ref() != Some(&path) {
                    return;
                }
                match (copy, &this.quick_look) {
                    (Ok(copy), Some(viewer)) if open => viewer.show(vec![copy], 0),
                    (Ok(copy), Some(viewer)) => viewer.update(vec![copy], 0),
                    (Err(err), _) => {
                        this.notice = Some(format!("Couldn’t open preview: {err:#}").into());
                    }
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A server's folder that wouldn't open, with the way to sign in again.
    pub(super) fn render_server_error(
        &self,
        err: SharedString,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = *cx.theme();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .items_center()
            .child(ui::pane::message_state(
                &theme,
                "icons/triangle-alert.svg",
                "Unable to open this folder",
                err,
            ))
            .child(
                div().flex_none().pb_6().child(
                    ui::button::button(
                        &theme,
                        "server-reconnect",
                        "Connect…",
                        ui::button::Variant::Primary,
                        ui::button::Size::Regular,
                    )
                    .on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            let address = display_path(&this.cwd);
                            this.open_connect(Some(address), None, window, cx);
                            this.submit_connect(window, cx);
                        },
                    )),
                ),
            )
            .into_any_element()
    }
}
