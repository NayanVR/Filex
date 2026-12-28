//! "Connect to Server…" (FIL-59): a dialog for a share address that
//! connects through [`filex::connect`] on a thread of its own (the OS may
//! sit in a sign-in prompt for minutes) and opens the share once mounted.
//! Opened from the sidebar's Drives section, the This PC page, and the
//! location field when a typed share isn't connected.
//!
//! The same dialog signs in to SFTP and FTP servers (FIL-71) through
//! [`filex::remote`], asking for what the server wants to know: whether to
//! trust it, then a user name and password.
//!
//! Disconnect / Eject (FIL-60) is a network or removable drive's
//! right-click action in the same two places, also on its own thread.

use super::*;
use filex::connect::{ConnectError, ConnectRequest};
use filex::network::ShareAddress;
use filex::remote::{ConnectProblem, RemoteUrl, Scheme, SignIn, secrets};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct ConnectDialog {
    input: gpui::Entity<SearchInput>,
    user: gpui::Entity<SearchInput>,
    password: gpui::Entity<SearchInput>,
    state: ConnectState,
    _subscriptions: [gpui::Subscription; 3],
}

/// The dialog's state apart from its widgets, so its rules are testable
/// without a window.
#[derive(Default)]
struct ConnectState {
    /// Why the dialog opened (a typed share that isn't connected yet), or
    /// why the last attempt failed.
    message: Option<SharedString>,
    failed: bool,
    /// The running attempt's cancel flag; `Some` while connecting.
    pending: Option<Arc<AtomicBool>>,
    /// Windows: map to a drive letter rather than open by UNC path.
    map_drive_letter: bool,
    /// What a server wants to know before it lets anyone in, and the
    /// address it was asked about: editing that withdraws the question.
    question: Option<(String, Question)>,
    /// Keep the password in the system's keychain.
    remember: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Question {
    SignIn,
    Trust { fingerprint: String },
}

/// What [`ConnectState::begin`] decided to do.
enum Attempt {
    Share(ConnectRequest),
    Server {
        url: RemoteUrl,
        sign_in: SignIn,
        remember: bool,
    },
}

impl ConnectState {
    /// The question on screen for the address `text`.
    fn question(&self, text: &str) -> Option<&Question> {
        let (asked, question) = self.question.as_ref()?;
        (asked == text).then_some(question)
    }

    /// Start an attempt for `text`: what to do and its cancel flag, or
    /// `None` (with the hint shown) when it isn't an address. Nothing
    /// starts while an attempt is already running.
    fn begin(
        &mut self,
        text: &str,
        user: &str,
        password: &str,
    ) -> Option<(Attempt, Arc<AtomicBool>)> {
        if self.pending.is_some() {
            return None;
        }
        let attempt = if let Some(mut url) = RemoteUrl::parse(text) {
            // Typed for this server, not one the address named before.
            let answered = self.question(text).is_some();
            if answered && !user.trim().is_empty() {
                url.server.user = user.trim().to_owned();
            }
            Attempt::Server {
                sign_in: SignIn {
                    password: (answered && !password.is_empty()).then(|| password.to_owned()),
                    approved: match self.question(text) {
                        Some(Question::Trust { fingerprint }) => Some(fingerprint.clone()),
                        _ => None,
                    },
                },
                url,
                remember: self.remember,
            }
        } else if let Some(address) = ShareAddress::parse(text) {
            Attempt::Share(ConnectRequest {
                address,
                map_drive_letter: self.map_drive_letter,
            })
        } else {
            self.message = Some(ADDRESS_HINT.into());
            self.failed = true;
            return None;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.pending = Some(cancel.clone());
        self.message = None;
        self.failed = false;
        Some((attempt, cancel))
    }

    /// Take a server's answer to the attempt for `text`: the folder to open,
    /// or what it asked or complained about.
    fn finish_server(
        &mut self,
        attempt: &Arc<AtomicBool>,
        text: &str,
        result: Result<PathBuf, ConnectProblem>,
    ) -> Option<PathBuf> {
        let running = self.pending.as_ref()?;
        if !Arc::ptr_eq(running, attempt) {
            return None;
        }
        let problem = match result {
            Ok(path) => {
                self.pending = None;
                return Some(path);
            }
            Err(problem) => problem,
        };
        self.pending = None;
        // The first request for a password isn't a complaint.
        let answered = self.question(text) == Some(&Question::SignIn);
        self.failed = !matches!(problem, ConnectProblem::UnknownServer { .. })
            && (answered || !matches!(problem, ConnectProblem::SignIn(_)));
        let is_ftps = RemoteUrl::parse(text).is_some_and(|url| url.server.scheme == Scheme::Ftps);
        let (message, question) = match problem {
            ConnectProblem::UnknownServer { fingerprint, kind } => {
                let message = format!(
                    "You haven’t connected to this server before. If you can, check that its \
                     {kind} fingerprint is:\n{fingerprint}"
                );
                (message, Some(Question::Trust { fingerprint }))
            }
            // Certificates run out and get replaced; host keys don't.
            ConnectProblem::ChangedServer { fingerprint } if is_ftps => {
                let message = format!(
                    "This server’s certificate isn’t the one you approved. It may have been \
                     renewed, or someone may be posing as the server. Continue only if its new \
                     fingerprint is:\n{fingerprint}"
                );
                (message, Some(Question::Trust { fingerprint }))
            }
            ConnectProblem::SignIn(message) => (message, Some(Question::SignIn)),
            problem => (problem.to_string(), self.question.take().map(|(_, q)| q)),
        };
        self.message = Some(message.into());
        self.question = question.map(|question| (text.to_owned(), question));
        None
    }

    /// Take `attempt`'s result: the folder to open on success. A result
    /// from an attempt that isn't the running one is ignored.
    fn finish(
        &mut self,
        attempt: &Arc<AtomicBool>,
        result: Result<PathBuf, ConnectError>,
    ) -> Option<PathBuf> {
        if !self
            .pending
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(p, attempt))
        {
            return None;
        }
        self.pending = None;
        match result {
            Ok(path) => return Some(path),
            Err(ConnectError::Cancelled) => {}
            Err(ConnectError::Failed(message)) => {
                self.message = Some(message.into());
                self.failed = true;
            }
        }
        None
    }

    /// Abandon the running attempt, if any.
    fn cancel(&mut self) {
        if let Some(cancel) = self.pending.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

const ADDRESS_HINT: &str = if cfg!(windows) {
    "Enter an address, like \\\\server\\share, sftp://server or ftps://server."
} else {
    "Enter an address, like smb://server/share, sftp://server or ftps://server."
};

impl Workspace {
    /// Open the dialog, optionally filled in with an address and a note
    /// saying why (the location field's "isn't connected").
    pub(super) fn open_connect(
        &mut self,
        address: Option<String>,
        note: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connect.is_some() {
            return;
        }
        let input = cx.new(SearchInput::new);
        input.update(cx, |input, cx| {
            input.set_tab_stop();
            input.set_propagate_empty(false);
            input.set_placeholder(
                if cfg!(windows) {
                    "\\\\server\\share"
                } else {
                    "smb://server/share"
                },
                cx,
            );
            if let Some(address) = address {
                input.set_text(address, cx);
                input.select_all_text(cx);
            }
        });
        let mut field = |placeholder: &'static str| {
            let field = cx.new(SearchInput::new);
            field.update(cx, |input, cx| {
                input.set_tab_stop();
                input.set_propagate_empty(false);
                input.set_placeholder(placeholder, cx);
            });
            field
        };
        let user = field("User name");
        let password = field("Password or key passphrase");
        password.update(cx, |input, _| input.set_masked());
        let subscriptions = [&input, &user, &password].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
                SearchInputEvent::Dismissed => this.cancel_connect(window, cx),
                // A question is only about the address it was asked for.
                SearchInputEvent::Changed(_) => cx.notify(),
                _ => {}
            })
        });
        window.focus(&input.focus_handle(cx), cx);
        self.connect = Some(ConnectDialog {
            input,
            user,
            password,
            state: ConnectState {
                message: note,
                ..Default::default()
            },
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    /// Close the dialog, abandoning any attempt still running.
    pub(super) fn cancel_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut dialog) = self.connect.take() else {
            return;
        };
        dialog.state.cancel();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn submit_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.connect.as_mut() else {
            return;
        };
        let text = dialog.input.read(cx).text().to_owned();
        let user = dialog.user.read(cx).text().to_owned();
        let password = dialog.password.read(cx).text().to_owned();
        // The Connect button goes away while connecting; Escape must still work.
        window.focus(&dialog.input.focus_handle(cx), cx);
        let Some((attempt, cancel)) = dialog.state.begin(&text, &user, &password) else {
            cx.notify();
            return;
        };
        let request = match attempt {
            Attempt::Share(request) => request,
            Attempt::Server {
                url,
                sign_in,
                remember,
            } => {
                self.sign_in_to_server(text, url, sign_in, remember, cancel, window, cx);
                return;
            }
        };
        let (tx, rx) = futures::channel::oneshot::channel();
        filex::connect::connect_on_thread(
            filex::connect::connector(),
            request,
            cancel.clone(),
            move |result| {
                let _ = tx.send(result);
            },
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.finish_connect(&cancel, result, window, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Connect to an SFTP or FTP server on a thread of its own: it can take
    /// several timeouts, and can't be interrupted.
    #[allow(clippy::too_many_arguments)]
    fn sign_in_to_server(
        &mut self,
        text: String,
        url: RemoteUrl,
        sign_in: SignIn,
        remember: bool,
        cancel: Arc<AtomicBool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let protocol = ev::ServerProtocol::of(url.server.scheme);
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn({
            let cancel = cancel.clone();
            move || {
                let _ = tx.send(sign_in_blocking(&url, sign_in, remember, &cancel));
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                // Questions aren't outcomes.
                let outcome = match &result {
                    Ok(_) => Some(ev::ConnectOutcome::Connected),
                    Err(ConnectProblem::Failed(_) | ConnectProblem::ChangedServer { .. }) => {
                        Some(ev::ConnectOutcome::Failed)
                    }
                    Err(_) => None,
                };
                if let Some(outcome) = outcome {
                    fa::track(ev::ServerConnect { outcome, protocol });
                }
                let Some(dialog) = this.connect.as_mut() else {
                    return;
                };
                if let Some(path) = dialog.state.finish_server(&cancel, &text, result) {
                    this.connect = None;
                    window.focus(&this.focus_handle, cx);
                    this.refresh_drives(cx);
                    this.navigate(path, NavVia::ConnectServer, cx);
                } else if dialog.state.question(&text) == Some(&Question::SignIn) {
                    let named = RemoteUrl::parse(&text).is_some_and(|u| !u.server.user.is_empty());
                    let has_user = named || !dialog.user.read(cx).is_empty();
                    let next = if has_user {
                        &dialog.password
                    } else {
                        &dialog.user
                    };
                    next.update(cx, |input, cx| input.select_all_text(cx));
                    window.focus(&next.focus_handle(cx), cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn finish_connect(
        &mut self,
        attempt: &Arc<AtomicBool>,
        result: Result<PathBuf, ConnectError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.connect.as_mut() else {
            return;
        };
        fa::track(ev::ServerConnect {
            outcome: match &result {
                Ok(_) => ev::ConnectOutcome::Connected,
                Err(ConnectError::Cancelled) => ev::ConnectOutcome::Cancelled,
                Err(ConnectError::Failed(_)) => ev::ConnectOutcome::Failed,
            },
            protocol: ev::ServerProtocol::Share,
        });
        if let Some(path) = dialog.state.finish(attempt, result) {
            self.connect = None;
            window.focus(&self.focus_handle, cx);
            self.refresh_drives(cx);
            self.navigate(path, NavVia::ConnectServer, cx);
        }
        cx.notify();
    }

    /// Disconnect the network drive (or eject the removable one) at
    /// `mount` off the UI thread, unless a running file operation is using
    /// it. Leaves the drive's folders for This PC (Windows) or home, since
    /// they're about to vanish.
    pub(super) fn disconnect_drive(&mut self, mount: PathBuf, cx: &mut Context<Self>) {
        let label = filex::listing::location_label(&mount);
        let eject = self
            .drives
            .iter()
            .any(|d| d.path == mount && d.kind == DriveKind::Removable);
        let (verb, doing, done) = if eject {
            ("eject", "Ejecting", "Ejected")
        } else {
            ("disconnect", "Disconnecting", "Disconnected")
        };
        if jobs_touch(&self.jobs, &mount) {
            self.notice = Some(
                format!("Can’t {verb} {label} while files are being copied or moved there").into(),
            );
            cx.notify();
            return;
        }
        if let Some(place) = remote::RemotePath::of(&mount) {
            remote::disconnect(&place.server);
            if self.cwd.starts_with(&mount) {
                self.leave_disconnected_share(cx);
            }
            self.notice = Some(format!("Disconnected {label}").into());
            self.refresh_drives(cx);
            cx.notify();
            return;
        }
        self.notice = Some(format!("{doing} {label}…").into());
        cx.notify();
        let (tx, rx) = futures::channel::oneshot::channel();
        filex::connect::disconnect_on_thread(
            filex::connect::connector(),
            mount.clone(),
            eject,
            move |result| {
                let _ = tx.send(result);
            },
        );
        cx.spawn(async move |this, cx| {
            let Ok(result) = rx.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.notice = Some(match result {
                    Ok(()) => {
                        if this.cwd.starts_with(&mount) {
                            this.leave_disconnected_share(cx);
                        }
                        format!("{done} {label}").into()
                    }
                    Err(error) => error.to_string().into(),
                });
                this.refresh_drives(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Go somewhere that still exists once the share on screen is gone.
    fn leave_disconnected_share(&mut self, cx: &mut Context<Self>) {
        let away = if cfg!(windows) {
            Some(filex::drives::this_pc())
        } else {
            self.user_dirs.get("home").map(Path::to_path_buf)
        };
        if let Some(away) = away {
            self.navigate(away, NavVia::Other, cx);
        }
    }

    pub(super) fn render_connect_modal(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let dialog = self.connect.as_ref()?;
        let theme = *cx.theme();
        let busy = dialog.state.pending.is_some();
        let text = dialog.input.read(cx).text();
        let question = dialog.state.question(text);
        let url = RemoteUrl::parse(text);
        let field = |input: &gpui::Entity<SearchInput>, wrong: bool| {
            div()
                .w_full()
                .px_2()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(if wrong { theme.warn } else { theme.border })
                .text_sm()
                .child(input.clone())
        };
        let signing_in = question == Some(&Question::SignIn);
        let failed = dialog.state.failed;
        // Who, unless the address says so already.
        let ask_user = url.as_ref().is_some_and(|url| url.server.user.is_empty());
        let user = (signing_in && ask_user).then(|| field(&dialog.user, failed));
        let password = signing_in.then(|| field(&dialog.password, failed));
        let is_server = url.is_some();
        let clear_text = url.is_some_and(|url| url.server.scheme == Scheme::Ftp);
        let warning = (signing_in && clear_text).then(|| {
            ui::modal::message(
                &theme,
                "FTP sends your password and files unencrypted. If the server also offers \
                 SFTP or FTPS, use that.",
            )
        });
        let remember = signing_in.then(|| {
            ui::settings_pane::toggle_row(
                &theme,
                "connect-remember",
                "Remember password",
                if cfg!(target_os = "macos") {
                    "Kept in your Keychain."
                } else if cfg!(windows) {
                    "Kept in Windows Credential Manager."
                } else {
                    "Kept in your desktop’s keyring."
                },
                dialog.state.remember,
            )
            .px_0()
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if let Some(dialog) = this.connect.as_mut() {
                    dialog.state.remember = !dialog.state.remember;
                    cx.notify();
                }
            }))
        });
        let go = match question {
            Some(Question::Trust { .. }) => "Trust and Connect",
            Some(Question::SignIn) => "Sign In",
            None => "Connect",
        };
        let message = dialog.state.message.clone().map(|message| {
            div()
                .w_full()
                .text_sm()
                .text_color(if dialog.state.failed {
                    theme.warn
                } else {
                    theme.text_dim
                })
                .child(message)
        });
        let connect = if busy {
            ui::button::disabled_button(
                &theme,
                "connect-go",
                "Connecting…",
                ui::button::Size::Regular,
            )
            .min_w(px(84.))
        } else {
            ui::modal::button(&theme, "connect-go", go, ui::button::Variant::Primary).on_click(
                cx.listener(|this, _: &ClickEvent, window, cx| this.submit_connect(window, cx)),
            )
        };
        Some(ui::modal::present(
            "connect-backdrop-in",
            ui::modal::backdrop(&theme, "connect-backdrop")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.cancel_connect(window, cx);
                }))
                .child(
                    ui::modal::panel(&theme, "connect-panel")
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "enter" {
                                cx.stop_propagation();
                                this.submit_connect(window, cx);
                            }
                        }))
                        .child(ui::modal::title(&theme, "Connect to Server"))
                        .child(ui::modal::message(&theme, ADDRESS_HINT))
                        .child(field(&dialog.input, failed && !signing_in))
                        .children(message)
                        .children(user)
                        .children(password)
                        .children(warning)
                        .children(remember)
                        .when(cfg!(windows) && !is_server, |panel| {
                            panel.child(
                                ui::settings_pane::toggle_row(
                                    &theme,
                                    "connect-drive-letter",
                                    "Map to a drive letter",
                                    "Give the share the next free letter, like Z:, until you sign out.",
                                    dialog.state.map_drive_letter,
                                )
                                .px_0()
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    if let Some(dialog) = this.connect.as_mut() {
                                        dialog.state.map_drive_letter = !dialog.state.map_drive_letter;
                                        cx.notify();
                                    }
                                })),
                            )
                        })
                        .child(
                            ui::modal::buttons(&theme)
                                .child(
                                    ui::modal::button(&theme, "connect-cancel", "Cancel", ui::button::Variant::Secondary)
                                        .on_click(cx.listener(
                                            |this, _: &ClickEvent, window, cx| {
                                                this.cancel_connect(window, cx);
                                            },
                                        )),
                                )
                                .child(connect),
                        ),
                ),
        ))
    }
}

/// Sign in, with the remembered password when none was typed. Blocking.
fn sign_in_blocking(
    url: &RemoteUrl,
    mut sign_in: SignIn,
    remember: bool,
    cancel: &AtomicBool,
) -> Result<PathBuf, ConnectProblem> {
    let typed = sign_in.password.clone();
    if typed.is_none() {
        sign_in.password = secrets::load(&url.server);
    }
    let remembered = typed.is_none() && sign_in.password.is_some();
    let path = remote::connect(url, sign_in).map_err(|err| {
        let problem = match err.downcast_ref::<ConnectProblem>() {
            Some(problem) => problem.clone(),
            None => ConnectProblem::Failed(format!("{err:#}")),
        };
        if remembered && matches!(problem, ConnectProblem::SignIn(_)) {
            secrets::forget(&url.server);
        }
        problem
    })?;
    if cancel.load(Ordering::Relaxed) {
        remote::disconnect(&url.server);
    } else if remember
        && let Some(password) = typed
        && !secrets::save(&url.server, &password)
    {
        tracing::warn!("the password wasn't remembered");
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(paths: &[&str]) -> Job {
        Job {
            id: 1,
            label: "copying".into(),
            progress: Default::default(),
            paths: paths.iter().map(PathBuf::from).collect(),
        }
    }

    /// FIL-60: a share is busy while a job reads from or writes to it.
    #[test]
    fn a_share_in_use_by_a_job_is_not_disconnected() {
        let mount = Path::new("/mnt/nas");
        let jobs = [
            job(&["/home/me/a.txt", "/home/me/backup"]),
            job(&["/mnt/nas/films/x.mkv", "/home/me/Videos"]),
        ];
        assert!(jobs_touch(&jobs, mount));
        assert!(!jobs_touch(&jobs[..1], mount));
        assert!(
            !jobs_touch(&[job(&["/mnt/nas-old/x"])], mount),
            "a sibling with the same prefix"
        );
        assert!(!jobs_touch(&[], mount));
    }

    fn failed(state: &ConnectState) -> Option<&str> {
        state.failed.then_some(state.message.as_deref()).flatten()
    }

    fn begin(state: &mut ConnectState) -> Option<(Attempt, Arc<AtomicBool>)> {
        state.begin("smb://nas/media", "", "")
    }

    /// The whole conversation with a server: trust, sign in, done.
    #[test]
    fn a_server_asks_for_trust_then_a_password() {
        const ADDRESS: &str = "sftp://nas";
        let mut state = ConnectState::default();
        let go = |state: &mut ConnectState, text: &str, user: &str, password: &str| {
            let Some((Attempt::Server { url, sign_in, .. }, attempt)) =
                state.begin(text, user, password)
            else {
                panic!("a server")
            };
            (url.server.user, sign_in, attempt)
        };
        // Leftover fields aren't sent anywhere before the server asks.
        let (user, sign_in, attempt) = go(&mut state, ADDRESS, "me", "secret");
        assert_eq!((user.as_str(), sign_in.password), ("", None));
        let unknown = ConnectProblem::UnknownServer {
            fingerprint: "SHA256:abc".into(),
            kind: "Ed25519 key",
        };
        assert_eq!(state.finish_server(&attempt, ADDRESS, Err(unknown)), None);
        assert_eq!(failed(&state), None, "a question, not a failure");
        assert!(state.message.as_ref().unwrap().contains("SHA256:abc"));

        let (_, sign_in, attempt) = go(&mut state, ADDRESS, "", "");
        assert_eq!(sign_in.approved.as_deref(), Some("SHA256:abc"));
        let ask = ConnectProblem::SignIn("Enter your user name.".into());
        assert_eq!(
            state.finish_server(&attempt, ADDRESS, Err(ask.clone())),
            None
        );
        assert_eq!(failed(&state), None);
        assert_eq!(state.question(ADDRESS), Some(&Question::SignIn));

        // Another address gets neither the password nor the question.
        assert_eq!(state.question("sftp://evil"), None);
        let (_, sign_in, attempt) = go(&mut state, "sftp://evil", "me", "secret");
        assert_eq!(sign_in.password, None);
        state.pending = Some(attempt);
        state.cancel();

        let (user, sign_in, attempt) = go(&mut state, ADDRESS, " me ", "wrong");
        assert_eq!((user.as_str(), sign_in.approved), ("me", None));
        assert_eq!(state.finish_server(&attempt, ADDRESS, Err(ask)), None);
        assert!(failed(&state).is_some(), "now it is a complaint");
        let (_, sign_in, attempt) = go(&mut state, ADDRESS, "me", "secret");
        assert_eq!(sign_in.password.as_deref(), Some("secret"));
        let place = Some(PathBuf::from("/x"));
        assert_eq!(
            state.finish_server(&attempt, ADDRESS, Ok("/x".into())),
            place
        );
    }

    #[test]
    fn a_changed_host_key_is_refused_and_a_changed_certificate_asked_about() {
        for (address, asks) in [("sftp://nas", false), ("ftps://nas", true)] {
            let mut state = ConnectState::default();
            let (_, attempt) = state.begin(address, "", "").unwrap();
            let changed = ConnectProblem::ChangedServer {
                fingerprint: "SHA256:new".into(),
            };
            assert_eq!(state.finish_server(&attempt, address, Err(changed)), None);
            assert!(failed(&state).unwrap().contains("posing"));
            assert_eq!(state.question(address).is_some(), asks, "{address}");
        }
    }

    #[test]
    fn an_address_that_isnt_a_share_shows_the_hint_and_starts_nothing() {
        let mut state = ConnectState::default();
        assert!(state.begin("not a share", "", "").is_none());
        assert_eq!(failed(&state), Some(ADDRESS_HINT));
        assert!(state.pending.is_none());
    }

    #[test]
    fn one_attempt_runs_at_a_time_and_success_hands_back_the_folder() {
        let mut state = ConnectState {
            map_drive_letter: true,
            ..Default::default()
        };
        let (Attempt::Share(request), attempt) = begin(&mut state).unwrap() else {
            panic!("a share")
        };
        assert!(request.map_drive_letter);
        assert_eq!(request.address.to_url(), "smb://nas/media");
        assert!(begin(&mut state).is_none(), "already connecting");
        assert_eq!(
            state.finish(&attempt, Ok(PathBuf::from("/mnt/media"))),
            Some(PathBuf::from("/mnt/media"))
        );
        assert!(state.pending.is_none());
    }

    #[test]
    fn a_failure_is_shown_and_a_retry_clears_it() {
        let mut state = ConnectState::default();
        let (_, attempt) = begin(&mut state).unwrap();
        let error = ConnectError::Failed("Couldn’t reach the server “nas”.".into());
        assert_eq!(state.finish(&attempt, Err(error)), None);
        assert_eq!(failed(&state), Some("Couldn’t reach the server “nas”."));
        assert!(begin(&mut state).is_some());
        assert_eq!(failed(&state), None);
    }

    #[test]
    fn results_from_abandoned_attempts_are_ignored() {
        let mut state = ConnectState::default();
        let (_, first) = begin(&mut state).unwrap();
        state.cancel();
        assert!(first.load(Ordering::Relaxed), "the OS call is told to stop");
        let (_, second) = begin(&mut state).unwrap();
        assert_eq!(state.finish(&first, Ok(PathBuf::from("/stale"))), None);
        assert!(
            state.pending.is_some(),
            "the newer attempt is still running"
        );
        assert_eq!(state.finish(&second, Err(ConnectError::Cancelled)), None);
        assert_eq!(failed(&state), None, "a dismissed prompt isn't an error");
    }
}
