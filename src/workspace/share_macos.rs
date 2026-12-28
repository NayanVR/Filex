//! The macOS share menu (`NSSharingServicePicker`: AirDrop, Mail,
//! Messages…) and the system's File Sharing settings.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel,
};
use objc2_app_kit::{NSSharingServicePicker, NSView};
use objc2_foundation::{
    NSArray, NSObject, NSObjectNSDelayedPerforming, NSPoint, NSRect, NSRectEdge, NSSize, NSString,
    NSURL,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

struct Request {
    picker: Retained<NSSharingServicePicker>,
    view: Retained<NSView>,
    at: NSRect,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "FilexSharePresenter"]
    #[ivars = Request]
    struct Presenter;

    impl Presenter {
        #[unsafe(method(filexPresent))]
        fn present(&self) {
            let Request { picker, view, at } = self.ivars();
            picker.showRelativeToRect_ofView_preferredEdge(*at, view, NSRectEdge::MinY);
        }
    }
);

thread_local! {
    /// The last picker shown. AppKit doesn't retain it, and the service the
    /// user picks may still be working after the menu closes.
    static SHOWN: RefCell<Option<Retained<Presenter>>> = const { RefCell::new(None) };
}

/// Show the share menu for `paths` at the pointer.
///
/// Presented from the next run-loop turn: the menu tracks events in a nested
/// loop, and GPUI's app state is borrowed while its event handler runs.
pub(super) fn share(window: &gpui::Window, paths: &[PathBuf]) -> Result<()> {
    let mtm = MainThreadMarker::new().context("sharing requires the main thread")?;
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|err| anyhow::anyhow!("no native window handle: {err}"))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        anyhow::bail!("sharing requires an AppKit window");
    };
    // SAFETY: GPUI's borrowed AppKit handle contains a live NSView, used
    // on the main thread and retained below.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let urls: Vec<Retained<AnyObject>> = paths
        .iter()
        .map(|path| Retained::into_super(Retained::into_super(file_url(path))))
        .collect();
    // SAFETY: NSURL conforms to NSPasteboardWriting, as the picker requires.
    let picker = unsafe {
        NSSharingServicePicker::initWithItems(
            NSSharingServicePicker::alloc(),
            &NSArray::from_retained_slice(&urls),
        )
    };
    let size = view.bounds().size;
    let pointer = window.mouse_position();
    let (x, y) = anchor(
        (f32::from(pointer.x).into(), f32::from(pointer.y).into()),
        (size.width, size.height),
        view.isFlipped(),
    );
    let request = Request {
        picker,
        view: view.retain(),
        at: NSRect::new(NSPoint::new(x, y), NSSize::new(1.0, 1.0)),
    };
    let presenter = Presenter::alloc(mtm).set_ivars(request);
    // SAFETY: NSObject's designated initializer, with initialized ivars.
    let presenter: Retained<Presenter> = unsafe { msg_send![super(presenter), init] };
    // SAFETY: `filexPresent` takes no argument; the run loop retains the
    // receiver until it has run.
    unsafe {
        presenter.performSelector_withObject_afterDelay(sel!(filexPresent), None, 0.0);
    }
    SHOWN.set(Some(presenter));
    Ok(())
}

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// The pointer (from the top left) in the view's own coordinates, kept
/// inside it: a menu opened by keyboard can leave the pointer anywhere.
fn anchor((x, y): (f64, f64), (w, h): (f64, f64), flipped: bool) -> (f64, f64) {
    let (x, y) = (x.clamp(0.0, w.max(0.0)), y.clamp(0.0, h.max(0.0)));
    (x, if flipped { y } else { h - y })
}

/// Open System Settings at Sharing, where a folder is added to File Sharing.
/// macOS has no per-folder API that works without an administrator.
pub(super) fn open_network_sharing() -> std::io::Result<()> {
    std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.Sharing-Settings.extension")
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::anchor;

    #[test]
    fn the_share_menu_opens_at_the_pointer_inside_the_window() {
        assert_eq!(anchor((10.0, 20.0), (100.0, 80.0), false), (10.0, 60.0));
        assert_eq!(anchor((10.0, 20.0), (100.0, 80.0), true), (10.0, 20.0));
        assert_eq!(anchor((-5.0, 500.0), (100.0, 80.0), false), (0.0, 0.0));
    }
}
