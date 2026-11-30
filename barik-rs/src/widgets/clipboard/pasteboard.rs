//! The general pasteboard. Only called on the main thread, like the Swift
//! app's main-run-loop timer.

use super::manager::Pasteboard;

pub struct SystemPasteboard;

#[cfg(target_os = "macos")]
impl Pasteboard for SystemPasteboard {
    fn change_count(&self) -> i64 {
        objc2_app_kit::NSPasteboard::generalPasteboard().changeCount() as i64
    }

    fn plain_text(&self) -> Option<String> {
        objc2::rc::autoreleasepool(|_| {
            let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
            unsafe { pb.stringForType(objc2_app_kit::NSPasteboardTypeString) }.map(|s| s.to_string())
        })
    }

    fn write(&mut self, text: &str) {
        let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
        pb.clearContents();
        unsafe {
            pb.setString_forType(&objc2_foundation::NSString::from_str(text), objc2_app_kit::NSPasteboardTypeString)
        };
    }
}

#[cfg(not(target_os = "macos"))]
impl Pasteboard for SystemPasteboard {
    fn change_count(&self) -> i64 {
        0
    }

    fn plain_text(&self) -> Option<String> {
        None
    }

    fn write(&mut self, _text: &str) {}
}
