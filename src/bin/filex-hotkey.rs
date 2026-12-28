//! filex-hotkey — opens Filex on Win+E while the user has it switched on
//! (Settings › Integration). Windows only; everything is in `filex::hotkey`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
fn main() -> anyhow::Result<()> {
    let _log = filex::diagnostics::logging::init("filex-hotkey");
    filex::hotkey::windows::run().inspect_err(|error| tracing::error!("{error:#}"))
}

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("filex-hotkey is the Windows Win+E helper; it does nothing here.");
    std::process::exit(1);
}
