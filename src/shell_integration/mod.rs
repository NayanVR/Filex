//! Opt-in OS integration: Filex as the default file explorer, in place of
//! the system Open/Save dialogs, and on Win+E. See
//! docs/design-default-explorer.md.
//!
//! This front end only routes to the platform module, so the settings UI
//! and the `--register-*` flags never touch platform code directly.

use anyhow::Result;
use std::path::Path;

#[cfg(any(target_os = "linux", all(test, unix)))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod linux;
#[cfg(all(feature = "app", any(target_os = "linux", all(test, unix))))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod linux_service;
#[cfg(target_os = "windows")]
pub mod windows;

/// What is currently registered for this user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    pub default_explorer: bool,
    pub dialogs: bool,
    pub win_e: bool,
}

/// Whether this platform can do each integration at all (drives what the
/// Settings page offers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Support {
    pub default_explorer: bool,
    pub dialogs: bool,
    pub win_e: bool,
}

/// One thing the user can switch on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Integration {
    /// Folders (and on Windows drives and the File Explorer launcher).
    DefaultExplorer,
    /// Other apps' Open/Save dialogs.
    Dialogs,
    /// The Win+E shortcut.
    WinE,
}

pub fn support() -> Support {
    let either = cfg!(any(target_os = "windows", target_os = "linux"));
    Support {
        default_explorer: either,
        dialogs: either,
        win_e: cfg!(target_os = "windows"),
    }
}

pub fn status() -> Status {
    #[cfg(target_os = "windows")]
    {
        windows::status(&windows::Hive::user_classes())
    }
    #[cfg(target_os = "linux")]
    {
        linux::Dirs::from_env()
            .map(|dirs| linux::status(&dirs))
            .unwrap_or_default()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Status::default()
    }
}

/// Switch `which` on, pointing the OS at `exe` and what ships beside it.
pub fn register(which: Integration, exe: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        let hive = windows::Hive::user_classes();
        match which {
            Integration::DefaultExplorer => {
                windows::register_default(&hive, exe)?;
                windows::notify_associations_changed();
                Ok(())
            }
            Integration::Dialogs => {
                windows::register_dialogs(&hive, &exe.with_file_name("filex_dialog_shim.dll"))
            }
            Integration::WinE => {
                windows::register_win_e(&hive, &exe.with_file_name("filex-hotkey.exe"))?;
                #[cfg(feature = "hotkey")]
                crate::hotkey::windows::start(exe)?;
                Ok(())
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        let dirs = linux::Dirs::from_env()?;
        match which {
            Integration::DefaultExplorer => linux::register_default(&dirs, exe)?,
            Integration::Dialogs => linux::register_dialogs(&dirs, exe)?,
            Integration::WinE => anyhow::bail!("Win+E is a Windows shortcut"),
        }
        linux::reload_session(which == Integration::Dialogs);
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = exe;
        anyhow::bail!("{which:?} is not supported on this platform")
    }
}

/// Switch `which` off and put back what was there. Safe when it is not on.
pub fn unregister(which: Integration) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        let hive = windows::Hive::user_classes();
        match which {
            Integration::DefaultExplorer => {
                windows::unregister_default(&hive)?;
                windows::notify_associations_changed();
                Ok(())
            }
            Integration::Dialogs => windows::unregister_dialogs(&hive),
            Integration::WinE => {
                windows::unregister_win_e(&hive)?;
                #[cfg(feature = "hotkey")]
                crate::hotkey::windows::stop()?;
                Ok(())
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        let dirs = linux::Dirs::from_env()?;
        match which {
            Integration::DefaultExplorer => linux::unregister_default(&dirs)?,
            Integration::Dialogs => linux::unregister_dialogs(&dirs)?,
            Integration::WinE => return Ok(()),
        }
        linux::reload_session(which == Integration::Dialogs);
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = which;
        Ok(())
    }
}

/// Undo everything, even when one part fails: the uninstaller gets one shot.
/// Reports the first failure.
pub fn unregister_all() -> Result<()> {
    [
        Integration::DefaultExplorer,
        Integration::Dialogs,
        Integration::WinE,
    ]
    .map(unregister)
    .into_iter()
    .collect()
}
