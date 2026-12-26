//! The icon of the running program in the Dock.

use objc2::{AnyThread, MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSApplication, NSImage};
use objc2_foundation::{NSBundle, NSData};

/// `logo.svg` with the margins of the macOS icon grid: 824 of 1024 pixels.
const ICON: &[u8] = include_bytes!("../assets/icon.png");

/// `Ferrus.app` brings its icon. The bare program has none until it sets one.
pub fn show() {
    if NSBundle::mainBundle().bundleIdentifier().is_some() {
        return;
    }
    let (Some(main), Some(icon)) = (MainThreadMarker::new(), image()) else {
        return;
    };
    // SAFETY: The method may only refuse a missing image, and this one is there.
    unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(Some(&icon)) };
}

fn image() -> Option<Retained<NSImage>> {
    NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(ICON))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_icon_is_an_image_macos_can_read() {
        assert!(super::image().is_some_and(|icon| icon.isValid()));
    }
}
