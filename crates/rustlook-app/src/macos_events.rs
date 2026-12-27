// SPDX-License-Identifier: GPL-3.0-or-later
//! Events that macOS sends to the application:
//!
//! - "get URL", with a link, both when it is running and when it has just been started for that:
//!   links do not come as arguments;
//! - "reopen", when its icon in the Dock is clicked, or it is opened again.

use gtk::prelude::*;
use gtk::{gio, glib};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, Sel};
use objc2::{ClassType, define_class, msg_send, sel};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};
use std::cell::OnceCell;

/// `kInternetEventClass` and `kAEGetURL`, which are the same.
const GET_URL: u32 = u32::from_be_bytes(*b"GURL");
/// `kCoreEventClass` and `kAEReopenApplication`.
const CORE: u32 = u32::from_be_bytes(*b"aevt");
const REOPEN: u32 = u32::from_be_bytes(*b"rapp");
/// `keyDirectObject`.
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "RustlookEventHandler"]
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

        #[unsafe(method(handleReopen:withReply:))]
        fn reopen(&self, _event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            tracing::info!("opened again");
            // Later: this runs inside the system's own events.
            glib::idle_add_local_once(|| {
                if let Some(app) = gio::Application::default() {
                    app.activate();
                }
            });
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
        let events: [(Sel, u32, u32); 2] = [
            (sel!(handleEvent:withReply:), GET_URL, GET_URL),
            (sel!(handleReopen:withReply:), CORE, REOPEN),
        ];
        for (selector, class, id) in events {
            // SAFETY: the methods take the two descriptors that the manager sends, and the
            // handler lives as long as the main thread.
            let () = unsafe {
                msg_send![
                    &manager,
                    setEventHandler: &**handler,
                    andSelector: selector,
                    forEventClass: class,
                    andEventID: id,
                ]
            };
        }
    });
}
