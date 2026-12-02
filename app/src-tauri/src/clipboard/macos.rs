//! macOS copies, written through AppKit's `NSPasteboard` rather than arboard.
//! arboard's `set` clears the pasteboard with `clearContents`, which would
//! drop the current-host-only option; `prepareForNewContentsWithOptions`
//! clears it and sets the option in one call. objc2-app-kit exposes every
//! call used here as safe, so this module needs no `unsafe`.

use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSPasteboard, NSPasteboardContentsOptions};
use objc2_foundation::{NSString, ns_string};

/// The value of `NSPasteboardTypeString`, which objc2-app-kit only exposes
/// as an extern static, unsafe to read.
const PLAIN_TEXT: &str = "public.utf8-plain-text";

/// The marker nspasteboard.org defines for data that clipboard-history apps
/// should not record. Its presence is the signal; like arboard, the data is
/// an empty string.
const CONCEALED: &str = "org.nspasteboard.ConcealedType";

/// Replaces the general pasteboard's contents with `text`, kept on this Mac
/// (no Universal Clipboard) and marked concealed.
pub(super) fn set_text(text: &str) -> Result<(), String> {
    autoreleasepool(|_| {
        let pasteboard = NSPasteboard::generalPasteboard();
        // First, before any type is written: it clears the pasteboard, and
        // the option holds only for what is written after it.
        pasteboard.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
        if !pasteboard.setString_forType(&NSString::from_str(text), ns_string!(PLAIN_TEXT)) {
            return Err("NSPasteboard did not take the text".to_owned());
        }
        if !pasteboard.setString_forType(ns_string!(""), ns_string!(CONCEALED)) {
            // Never leave the text there without its marker.
            pasteboard.clearContents();
            return Err("NSPasteboard did not take the concealed marker".to_owned());
        }
        Ok(())
    })
}
