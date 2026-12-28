//! Win+E for Filex (Windows, opt-in: Settings › Integration).
//!
//! Windows sends Win+E straight to Explorer, past every registry verb, so
//! the only way to take it over is a low-level keyboard hook in a resident
//! process. `filex-hotkey` is that process and nothing else: Windows calls
//! the hook for every key press in the session, so it must not share a
//! thread, or a busy process, with the UI or the indexer. See
//! docs/design-default-explorer.md §1.
//!
//! This file decides; [`windows`] installs the hook and acts.

#[cfg(all(target_os = "windows", feature = "hotkey"))]
pub mod windows;

/// `VK_E`: virtual-key codes for letters are their ASCII capitals.
const KEY_E: u32 = b'E' as u32;

/// One key event, as the hook sees it.
#[derive(Debug, Clone, Copy)]
pub struct Key {
    /// Virtual-key code.
    pub code: u32,
    pub down: bool,
    /// A Windows key is held.
    pub win: bool,
    /// Ctrl, Alt or Shift is held: those are other shortcuts.
    pub others: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Not ours; the system handles it.
    Pass,
    /// Hide the event from everyone else.
    Swallow,
    /// Hide the event and open Filex.
    Open,
}

/// Follows one Win+E press from key-down to key-up, so holding it opens one
/// window and the release never reaches the app underneath.
#[derive(Debug, Default)]
pub struct WinE {
    held: bool,
}

impl WinE {
    pub const fn new() -> Self {
        Self { held: false }
    }

    pub fn on_key(&mut self, key: Key) -> Verdict {
        if key.code != KEY_E {
            return Verdict::Pass;
        }
        if self.held {
            self.held = key.down;
            return Verdict::Swallow;
        }
        if key.down && key.win && !key.others {
            self.held = true;
            return Verdict::Open;
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u8, down: bool, win: bool, others: bool) -> Key {
        Key {
            code: code.into(),
            down,
            win,
            others,
        }
    }

    #[test]
    fn a_held_win_e_opens_once_and_is_never_seen_by_others() {
        let mut state = WinE::new();
        assert_eq!(state.on_key(key(b'E', true, true, false)), Verdict::Open);
        // Auto-repeat, also after Win is let go first.
        assert_eq!(state.on_key(key(b'E', true, true, false)), Verdict::Swallow);
        assert_eq!(
            state.on_key(key(b'E', true, false, false)),
            Verdict::Swallow
        );
        assert_eq!(
            state.on_key(key(b'E', false, false, false)),
            Verdict::Swallow
        );
        // The next press is a new one.
        assert_eq!(state.on_key(key(b'E', true, true, false)), Verdict::Open);
    }

    #[test]
    fn typing_and_other_shortcuts_pass_through() {
        let mut state = WinE::new();
        for event in [
            key(b'E', true, false, false),
            key(b'E', false, false, false),
            key(b'E', true, true, true),
            key(b'R', true, true, false),
            key(b'R', false, true, false),
        ] {
            assert_eq!(state.on_key(event), Verdict::Pass, "{event:?}");
        }
    }
}
