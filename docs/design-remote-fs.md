# SFTP and FTP servers (FIL-69 to FIL-75)

Status: **built (2026-12-28)**, tested against a real `sshd` and an in-test
FTP server. Not yet tried by hand against public servers, or on Windows and
Linux beyond CI.

## What it does

`sftp://`, `ftp://` and `ftps://` addresses open in Filex like any folder:
from "Connect to Server…", or typed in the location field. A signed-in
server sits in the sidebar with the network drives until you disconnect it
or quit. Copy, move, rename, new folder, drag and drop, undo, opening files,
thumbnails, Quick Look and the details panel work; so do several servers and
several tabs at once.

What needs a real local file or the index isn't offered: tags, search beyond
the folder on screen, ZIP, Share, Open With, the terminal, dragging out to
other apps, and handing a server's file to another app's Open dialog.

## Decisions

- **Filex speaks the protocols itself**, in the UI process only. macOS mounts
  neither SFTP nor writable FTP; Windows has only Explorer's FTP. The daemon
  never talks to a server (feature `remote`, part of `app`).
- **Synchronous libraries on background threads**: `ssh2` (libssh2, with its
  own OpenSSL so nothing has to be installed) and `suppaftp` on rustls. No
  async runtime. Building OpenSSL needs perl and a C compiler, and about a
  minute, once.
- **Paths, not a second kind of location.** A server folder is a `PathBuf`,
  `::{filex-remote}/<encoded server URL>/srv/data`, so tabs, history,
  selection, drag and drop and the undo journal needed no changes. It is
  relative and starts with a name nothing real has, so code that forgets to
  check gets "not found", never a local file. The screen and the clipboard
  always show the URL.
- **Three connections per server** (browse, transfer, preview), opened on
  demand: a server answers one request at a time per connection, and copying
  a film must not hold up browsing. A server that refuses more shares one.
- **Reads are retried once on a dropped idle connection; changes never are**:
  the first attempt may have worked. They check the connection first.

## Trust and secrets

- SSH host keys are checked against the user's own `~/.ssh/known_hosts`
  (hashed names and `[host]:port` included). An unknown server shows its
  fingerprint and asks; the answer is appended to that file, so `ssh` agrees.
  A **changed host key is refused** with no way round in Filex, as in `ssh`.
- FTPS certificates are accepted when a public authority vouches for them,
  or when the user approved that exact certificate. A changed one asks again
  with a warning, since self-signed certificates do expire.
- Sign-in tries the SSH agent, then the usual key files, then a password.
- Passwords live in memory for the session. They are saved only on request,
  only in the system keychain; one that stops working is removed. A password
  inside a typed URL is dropped, because URLs end up in history.
- Plain FTP says that it is unencrypted before it asks for a password.
- `suppaftp` traces commands, `PASS` included, so its logging is off whatever
  `RUST_LOG` says.
- Names from a server that aren't one plain file name (`../x`, `a/b`) are
  dropped from listings: a hostile server must not steer a download out of
  its folder. Names with line breaks are never sent.
- Telemetry gets the protocol and whether connecting worked, never the
  address.

## File operations (`remote/transfer.rs`)

- Copies run in 256 KiB steps, with progress and cancel. A canceled or failed
  copy removes what it made. Nothing is ever replaced silently.
- A move within a server is a rename. Any other move is a copy, a check of
  every uploaded file's size, then a delete. Between two servers each file
  passes through a temporary file here.
- **Dragging between machines copies**, as between disks in Finder and
  Explorer. Cut and paste moves.
- **Deleting is for good and always asks**: servers have no trash.
- Links: deleting one never touches its target. Copying a folder skips linked
  folders in it, and moving such a folder to another machine is refused
  rather than losing them.
- Undoing "New Folder" removes it only while it is empty.

## Opening and editing

Opening a file downloads it to a folder of its own in Filex's cache and hands
that to the default app, marked as downloaded so the system warns before
running a program. When Filex comes back to the front and the copy has
changed, it offers to save it to the server, and says so if the server's file
changed too. Declining leaves the copy and shows where it is.

Previews download the whole file, up to 24 MB, one at a time and only for
what is on screen. Copies untouched for 30 days are removed at start.

## Known limits

- No live refresh: servers don't announce changes. F5, and Filex's own
  operations, reload.
- No resume of a broken transfer, no permissions editing.
- Saving back writes over the file in place, so a connection lost midway
  leaves the server's file cut short; the local copy survives and is offered
  again.
- An edit still unsaved when Filex quits is not offered next time; the copy
  stays for 30 days.
- FTP times without `MLSD` are the server's local time, to the minute.
- Host certificates (`@cert-authority`) and `~/.ssh/config` aren't read.

## Tests

`remote/suite.rs` is the contract every `RemoteFs` passes: the in-memory fake,
a real `sshd` started by the test, and an FTP server with both listing styles
and TLS. `workspace/flow_tests.rs` drives the workspace on the fake. No test
reads the user's `~/.ssh`, agent or keychain.
