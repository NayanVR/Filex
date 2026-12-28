//! The resident Win+E hook, and starting and stopping it.
//!
//! Assumes the documented `WH_KEYBOARD_LL` contract: Windows calls the hook
//! on the thread that installed it, through that thread's message loop, and
//! delays the key until it returns (dropping the hook if it is too slow).
//! So the callback only updates a flag and posts a message; starting Filex
//! happens in the loop. Keys pressed while an elevated window is in front
//! never reach an unelevated hook: Win+E opens Explorer there.

use std::cell::RefCell;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetCurrentThread, GetCurrentThreadId, INFINITE, OpenEventW,
    SetEvent, SetThreadPriority, THREAD_PRIORITY_HIGHEST, WaitForSingleObject,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CallNextHookEx, DispatchMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG,
    MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_SYSKEYDOWN,
};
use windows::core::{PCWSTR, w};

use super::{Key, Verdict, WinE};
use crate::shell_integration::windows::{Hive, win_e_enabled};

/// The helper's file name, next to `filex.exe`.
pub const BINARY: &str = "filex-hotkey.exe";
/// Signalled to end the running helper. Its existence is also how a second
/// helper sees it isn't needed. `Local\` keeps it inside the user's session.
const STOP_EVENT: PCWSTR = w!(r"Local\filex-hotkey-stop");
/// Posted by the hook to its own thread: open Filex.
const OPEN_FILEX: u32 = WM_APP + 1;
/// A key code no keyboard has and no app acts on.
const UNASSIGNED_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

thread_local! {
    /// The hook runs on the thread that installed it, so this needs no lock.
    static STATE: RefCell<WinE> = const { RefCell::new(WinE::new()) };
}

/// Start the helper beside `exe` if the user turned Win+E on. Cheap to call
/// at any time: a second helper exits at once.
pub fn ensure_running(exe: &Path) -> Result<()> {
    if win_e_enabled(&Hive::user_classes()) {
        start(exe)?;
    }
    Ok(())
}

pub fn start(exe: &Path) -> Result<()> {
    let helper = exe.with_file_name(BINARY);
    Command::new(&helper)
        .spawn()
        .with_context(|| format!("starting {}", helper.display()))?;
    Ok(())
}

/// End the running helper, if any.
pub fn stop() -> Result<()> {
    // SAFETY: a static name; the handle is closed below.
    let Ok(event) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, STOP_EVENT) }) else {
        return Ok(());
    };
    // SAFETY: the handle just opened.
    let signalled = unsafe { SetEvent(event) };
    // SAFETY: as above.
    unsafe {
        let _ = CloseHandle(event);
    }
    signalled.context("stopping the Win+E helper")
}

/// Closes the event on every way out, which is what lets the next helper run.
struct StopEvent(HANDLE);

impl Drop for StopEvent {
    fn drop(&mut self) {
        // SAFETY: closing the handle we created.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Become the session's helper, or `None` if another one is staying.
fn claim() -> Result<Option<StopEvent>> {
    // A helper that was just told to stop needs a moment to be gone: turning
    // the switch off and on again must not leave none running.
    for _ in 0..30 {
        // SAFETY: a static name; the handle is owned by `StopEvent`.
        let handle = unsafe { CreateEventW(None, true, false, STOP_EVENT) }?;
        // SAFETY: reads the status CreateEventW just set.
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let event = StopEvent(handle);
        if !existed {
            return Ok(Some(event));
        }
        // SAFETY: a valid event handle.
        if unsafe { WaitForSingleObject(event.0, 0) } != WAIT_OBJECT_0 {
            return Ok(None);
        }
        drop(event);
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(None)
}

/// The helper's whole life: hook the keyboard, open Filex on Win+E, leave
/// when told to. Returns at once if the user has Win+E off (the updater
/// starts it without asking) or a helper is already running.
pub fn run() -> Result<()> {
    if !win_e_enabled(&Hive::user_classes()) {
        return Ok(());
    }
    let Some(stop) = claim()? else {
        return Ok(());
    };
    let filex = std::env::current_exe()?.with_file_name("filex.exe");
    // SAFETY: this module's handle, valid for the process; the hook is
    // removed below on the thread that set it.
    let hook = unsafe {
        // Every key press in the session waits for this thread.
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(on_key),
            Some(GetModuleHandleW(None)?.into()),
            0,
        )
    }
    .context("installing the keyboard hook")?;
    tracing::info!("Win+E opens Filex");
    pump(&stop, &filex);
    // SAFETY: the hook installed above.
    unsafe { UnhookWindowsHookEx(hook) }.context("removing the keyboard hook")
}

/// Run the message loop the hook is called through until `stop` is set.
fn pump(stop: &StopEvent, filex: &Path) {
    loop {
        // SAFETY: a valid handle, for the whole wait.
        let woke =
            unsafe { MsgWaitForMultipleObjects(Some(&[stop.0]), false, INFINITE, QS_ALLINPUT) };
        if woke.0 != WAIT_OBJECT_0.0 + 1 {
            return;
        }
        let mut message = MSG::default();
        // SAFETY: the standard loop over this thread's own queue.
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            if message.message == OPEN_FILEX {
                open(filex);
            } else {
                // SAFETY: the message just read.
                unsafe { DispatchMessageW(&message) };
            }
        }
    }
}

/// Bring Filex up, or to the front if it is already running.
fn open(filex: &Path) {
    match Command::new(filex).spawn() {
        // SAFETY: plain call; failing only costs the window its focus.
        Ok(child) => unsafe {
            let _ = AllowSetForegroundWindow(child.id());
        },
        Err(error) => tracing::warn!("could not start {}: {error}", filex.display()),
    }
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: plain query. The sign bit is "down now".
    unsafe { GetAsyncKeyState(key.0.into()) < 0 }
}

/// Windows opens Start when a Windows key is released with no other key in
/// between, and it never sees the E we hide. Give it a key that does nothing.
fn keep_start_closed() {
    let press = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: UNASSIGNED_KEY,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let inputs = [press(KEYBD_EVENT_FLAGS(0)), press(KEYEVENTF_KEYUP)];
    // SAFETY: two fully initialised keyboard inputs.
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
}

unsafe extern "system" fn on_key(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, Windows passes a KBDLLHOOKSTRUCT.
        let event = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
        let verdict = STATE.with_borrow_mut(|state| {
            state.on_key(Key {
                code: event.vkCode,
                down: matches!(message.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN),
                win: is_down(VK_LWIN) || is_down(VK_RWIN),
                others: is_down(VK_CONTROL) || is_down(VK_MENU) || is_down(VK_SHIFT),
            })
        });
        match verdict {
            Verdict::Pass => {}
            Verdict::Swallow => return LRESULT(1),
            Verdict::Open => {
                keep_start_closed();
                // SAFETY: posts to this thread's own queue.
                unsafe {
                    let _ =
                        PostThreadMessageW(GetCurrentThreadId(), OPEN_FILEX, WPARAM(0), LPARAM(0));
                }
                return LRESULT(1);
            }
        }
    }
    // SAFETY: passing the event on unchanged, as every hook must.
    unsafe { CallNextHookEx(None, code, message, data) }
}
