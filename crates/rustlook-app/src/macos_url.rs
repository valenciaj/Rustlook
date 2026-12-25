// SPDX-License-Identifier: GPL-3.0-or-later
//! macOS does not pass links as arguments: it sends the application a "get URL" event, both when
//! it is running and when it has just been started for that.

use objc2::rc::Retained;
use objc2::runtime::{NSObject, Sel};
use objc2::{ClassType, define_class, msg_send, sel};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};
use std::cell::OnceCell;

/// `kInternetEventClass` and `kAEGetURL`, which are the same.
const GET_URL: u32 = u32::from_be_bytes(*b"GURL");
/// `keyDirectObject`.
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "RustlookUrlHandler"]
    struct Handler;

    impl Handler {
        #[unsafe(method(handleEvent:withReply:))]
        fn handle(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            // SAFETY: it takes a four-letter code and returns another descriptor or nil.
            let object: Option<Retained<NSAppleEventDescriptor>> =
                unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT] };
            let link = object.and_then(|d| d.stringValue());
            if let Some(link) = link {
                crate::mailto::receive(link.to_string());
            }
        }
    }
);

thread_local! {
    /// The event manager does not keep its handlers alive.
    static HANDLER: OnceCell<Retained<Handler>> = const { OnceCell::new() };
}

/// Starts listening. Call it on the main thread, once GTK is initialised.
pub fn listen() {
    HANDLER.with(|h| {
        // SAFETY: `new` of NSObject.
        let handler = h.get_or_init(|| unsafe { msg_send![Handler::class(), new] });
        let manager = NSAppleEventManager::sharedAppleEventManager();
        let selector: Sel = sel!(handleEvent:withReply:);
        // SAFETY: the method takes the two descriptors that the manager sends, and the handler
        // lives as long as the main thread.
        let () = unsafe {
            msg_send![
                &manager,
                setEventHandler: &**handler,
                andSelector: selector,
                forEventClass: GET_URL,
                andEventID: GET_URL,
            ]
        };
    });
}
