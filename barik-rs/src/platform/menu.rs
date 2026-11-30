//! Right-click menu on the bar.

use crate::ui::AppAction;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSEvent, NSMenu, NSMenuItem, NSView};
use objc2_foundation::{NSObject, NSString};
use std::cell::OnceCell;

define_class!(
    // SAFETY: NSObject has no subclassing requirements; MenuTarget does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BarikMenuTarget"]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(configure:))]
        fn configure(&self, _sender: Option<&AnyObject>) {
            super::app::app_action(AppAction::Configure, None);
        }

        #[unsafe(method(editConfig:))]
        fn edit_config(&self, _sender: Option<&AnyObject>) {
            super::app::app_action(AppAction::EditConfig, None);
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            super::app::app_action(AppAction::Quit, None);
        }
    }
);

thread_local! {
    static TARGET: OnceCell<Retained<MenuTarget>> = const { OnceCell::new() };
}

fn target(mtm: MainThreadMarker) -> Retained<MenuTarget> {
    TARGET.with(|t| t.get_or_init(|| unsafe { msg_send![MenuTarget::alloc(mtm), init] }).clone())
}

pub fn show_context_menu(event: &NSEvent, view: &NSView) {
    let mtm = MainThreadMarker::from(view);
    let target = target(mtm);
    let menu = NSMenu::new(mtm);
    let add = |title: &str, action| {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(""),
            )
        };
        unsafe { item.setTarget(Some(&target)) };
        menu.addItem(&item);
    };
    add("Configure Widgets...", sel!(configure:));
    add("Edit Config...", sel!(editConfig:));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add("Quit Barik Enhanced", sel!(quit:));
    NSMenu::popUpContextMenu_withEvent_forView(&menu, event, view);
}

/// Accessory apps show no menu bar, but key equivalents still route through
/// the main menu: without an Edit menu, Cmd-C/V/X/A do nothing in prompts.
pub fn install_edit_menu(mtm: MainThreadMarker) {
    let item = |title: &str, action, key: &str| unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(key),
        )
    };
    let edit = NSMenu::new(mtm);
    edit.addItem(&item("Cut", sel!(cut:), "x"));
    edit.addItem(&item("Copy", sel!(copy:), "c"));
    edit.addItem(&item("Paste", sel!(paste:), "v"));
    edit.addItem(&item("Select All", sel!(selectAll:), "a"));
    let edit_item = NSMenuItem::new(mtm);
    edit_item.setSubmenu(Some(&edit));
    let main = NSMenu::new(mtm);
    main.addItem(&edit_item);
    objc2_app_kit::NSApplication::sharedApplication(mtm).setMainMenu(Some(&main));
}
