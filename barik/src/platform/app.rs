//! App lifecycle: config, widget instances, per-screen panels, the popup,
//! the configurator window and system notifications.

use super::canvas::{AppKitMeasure, CanvasView, Kind};
use crate::bar::{self, msg, Banner};
use crate::config::{self, Config, MonitorMode, Position, ThemeMode, WidgetItem};
use crate::poll::{self, Poller};
use crate::theme::{Color, Theme};
use crate::ui::*;
use crate::widgets::{self, Ctx, Shared, Widget};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSApplicationActivationPolicy,
    NSApplicationDidChangeScreenParametersNotification, NSBackingStoreType, NSColor, NSImage, NSPanel, NSScreen,
    NSView, NSWindow, NSWindowCollectionBehavior, NSWindowDidResignKeyNotification, NSWindowStyleMask, NSWorkspace,
    NSWorkspaceDidWakeNotification, NSWorkspaceScreensDidWakeNotification,
    NSWorkspaceSessionDidBecomeActiveNotification,
};
use objc2_core_graphics::{CGAffineTransformMakeScale, CGImage, CGWindowLevelForKey, CGWindowLevelKey};
use objc2_core_image::{CIContext, CIImage};
use objc2_foundation::{
    NSArray, NSBundle, NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSObjectProtocol,
    NSOperationQueue, NSPoint, NSRect, NSSize, NSString, NSURL,
};
use objc2_quartz_core::kCAGravityResizeAspectFill;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};
use toml::Table;

define_class!(
    // SAFETY: NSPanel has no subclassing requirements; PopupPanel does not implement Drop.
    #[unsafe(super(NSPanel, NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "BarikPopupPanel"]
    struct PopupPanel;

    impl PopupPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }
    }
);

struct Instance {
    item: WidgetItem,
    cfg: Table,
    widget: Option<Box<dyn Widget>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupOwner {
    Widget(usize),
    Settings,
    Changelog,
}

struct Popup {
    owner: PopupOwner,
    /// Tapped area in screen coordinates.
    anchor: Rect,
    scroll: ScrollOffsets,
}

struct ScreenPanels {
    bar: Retained<NSPanel>,
    bar_view: Retained<CanvasView>,
    background: Retained<NSPanel>,
    background_view: Retained<NSView>,
    /// (wallpaper url, blur index, screen size) the background image was rendered for.
    background_key: Option<String>,
}

struct Configurator {
    window: Retained<NSWindow>,
    view: Retained<CanvasView>,
    scroll: ScrollOffsets,
}

struct App {
    mtm: MainThreadMarker,
    config: Config,
    /// Root settings (everything but the widget list) the current instances
    /// were built with; widgets may read them at creation, e.g. tool paths.
    built_with: Option<Config>,
    config_path: PathBuf,
    last_config_error: Option<String>,
    instances: Vec<Instance>,
    screens: Vec<ScreenPanels>,
    popup_panel: Retained<PopupPanel>,
    popup_view: Retained<CanvasView>,
    popup: Option<Popup>,
    configurator: Option<Configurator>,
    /// Read when the settings popup opens and after toggling; asking
    /// SMAppService on every redraw would be an IPC round trip each time.
    launch_at_login: bool,
    banner: Shared<Banner>,
    _pollers: Vec<Poller>,
    _observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

type Deferred = Box<dyn FnOnce(&mut App)>;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static PENDING: RefCell<VecDeque<Deferred>> = const { RefCell::new(VecDeque::new()) };
}

/// A redraw is already queued; later requests coalesce into it.
static REDRAW_QUEUED: AtomicBool = AtomicBool::new(false);

/// Runs `f` with the app state. Work that arrives while the state is in use
/// (re-entrant calls from AppKit callbacks) is queued and run as soon as the
/// current holder finishes, never dropped.
fn with_app(f: impl FnOnce(&mut App) + 'static) {
    PENDING.with(|p| p.borrow_mut().push_back(Box::new(f)));
    APP.with(|a| {
        let Ok(mut guard) = a.try_borrow_mut() else { return };
        let Some(app) = guard.as_mut() else { return };
        while let Some(job) = PENDING.with(|p| p.borrow_mut().pop_front()) {
            job(app);
        }
    });
}

/// Runs a call into widget code, containing a panic to that widget: the
/// callers are AppKit callbacks, where an unwinding panic aborts the app.
fn guarded<R>(what: &str, id: &str, f: impl FnOnce() -> R) -> Option<R> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => Some(r),
        Err(_) => {
            eprintln!("barik: widget `{id}` panicked in {what}");
            None
        }
    }
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let ns_app = NSApplication::sharedApplication(mtm);
    ns_app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    if let Some(bundle_id) = NSBundle::mainBundle().bundleIdentifier() {
        let running = objc2_app_kit::NSRunningApplication::runningApplicationsWithBundleIdentifier(&bundle_id);
        if running.count() > 1 {
            return;
        }
    }

    let loaded = config::find_or_create().and_then(|path| {
        let src = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let cfg = Config::parse(&src).map_err(|e| format!("Error parsing TOML file: {e}"))?;
        Ok((path, cfg))
    });
    let (path, cfg) = match loaded {
        Ok(v) => v,
        Err(e) => return fatal(mtm, &e),
    };
    crate::perf::load();

    super::menu::install_edit_menu(mtm);
    if let Some(menu) = ns_app.mainMenu() {
        config::set_native_menu_bar_height(menu.menuBarHeight());
    }
    let app = App::new(mtm, cfg, path);
    let popup_panel = app.popup_panel.clone();
    APP.with(|a| *a.borrow_mut() = Some(app));
    with_app(|app| {
        app.sync_instances();
        app.setup_screens();
        app.redraw();
    });
    let observers = observe_system(&popup_panel);
    with_app(move |app| app._observers = observers);
    ns_app.run();
}

fn fatal(mtm: MainThreadMarker, message: &str) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Configuration Error"));
    alert.setInformativeText(&NSString::from_str(&format!(
        "{message}\n\nPlease double check ~/.barik-config.toml and try again."
    )));
    alert.addButtonWithTitle(&NSString::from_str("Quit"));
    alert.runModal();
}

fn level(key: CGWindowLevelKey) -> isize {
    CGWindowLevelForKey(key) as isize
}

fn make_panel(mtm: MainThreadMarker, frame: NSRect, level: isize) -> Retained<NSPanel> {
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::NonactivatingPanel | NSWindowStyleMask::Borderless,
        NSBackingStoreType::Buffered,
        false,
    );
    configure_overlay(&panel, level);
    panel
}

fn configure_overlay(w: &NSWindow, level: isize) {
    w.setLevel(level);
    w.setOpaque(false);
    w.setBackgroundColor(Some(&NSColor::clearColor()));
    w.setHasShadow(false);
    // Panels default to hiding when the app deactivates; ours must stay up
    // after the configurator, About or a prompt activated the app.
    w.setHidesOnDeactivate(false);
    unsafe { w.setReleasedWhenClosed(false) };
    w.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
}

fn layer_backed_view(mtm: MainThreadMarker, frame: NSRect) -> Retained<NSView> {
    let v = NSView::initWithFrame(NSView::alloc(mtm), frame);
    v.setWantsLayer(true);
    v
}

impl App {
    fn new(mtm: MainThreadMarker, config: Config, config_path: PathBuf) -> App {
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(10.0, 10.0));
        let popup_panel: Retained<PopupPanel> = unsafe {
            msg_send![
                super(PopupPanel::alloc(mtm).set_ivars(())),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::NonactivatingPanel | NSWindowStyleMask::Borderless,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        configure_overlay(&popup_panel, level(CGWindowLevelKey::FloatingWindowLevelKey));
        popup_panel.setHasShadow(true);
        let popup_view = CanvasView::new(mtm, Kind::Popup, frame);
        popup_view.setWantsLayer(true);
        if let Some(layer) = popup_view.layer() {
            layer.setCornerRadius(40.0);
            layer.setMasksToBounds(true);
            layer.setBackgroundColor(Some(&NSColor::blackColor().CGColor()));
        }
        popup_panel.setContentView(Some(&popup_view));

        let banner = Shared::new(Banner { whats_new: take_whats_new(), update: None });
        let watch = watch_config(config_path.clone());
        let updates = check_updates(banner.clone());

        App {
            mtm,
            config,
            built_with: None,
            config_path,
            last_config_error: None,
            instances: Vec::new(),
            screens: Vec::new(),
            popup_panel,
            popup_view,
            popup: None,
            configurator: None,
            launch_at_login: false,
            banner,
            _pollers: vec![watch, updates],
            _observers: Vec::new(),
        }
    }

    fn theme(&self) -> Theme {
        let dark = match self.config.theme {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => {
                let names = NSArray::from_slice(unsafe { &[NSAppearanceNameAqua, NSAppearanceNameDarkAqua] });
                NSApplication::sharedApplication(self.mtm)
                    .effectiveAppearance()
                    .bestMatchFromAppearancesWithNames(&names)
                    .is_some_and(|n| &*n == unsafe { NSAppearanceNameDarkAqua })
            }
        };
        Theme::new(dark)
    }

    /// Rebuilds widget instances to match `widgets.displayed`, keeping any
    /// instance whose id, position and resolved config are unchanged. An open
    /// widget popup stays open when its entry survives, even if the widget was
    /// recreated (saving a setting from inside a popup reloads the config).
    fn sync_instances(&mut self) {
        let popup_entry = match self.popup.as_ref().map(|p| p.owner) {
            Some(PopupOwner::Widget(idx)) => self.instances.get(idx).map(|i| i.item.instance_id.clone()),
            _ => None,
        };
        let root = Config { displayed: Vec::new(), widgets: Table::new(), ..self.config.clone() };
        let root_changed = self.built_with.as_ref() != Some(&root);
        self.built_with = Some(root);
        let mut old: Vec<Option<Instance>> =
            if root_changed { Vec::new() } else { std::mem::take(&mut self.instances).into_iter().map(Some).collect() };
        self.instances.clear();
        let mut recreated = Vec::new();
        for item in self.config.displayed.clone() {
            let cfg = self.config.widget_config(&item);
            let reused = old.iter_mut().find(|o| o.as_ref().is_some_and(|o| o.item == item)).and_then(|slot| {
                let mut inst = slot.take()?;
                let applied = inst.cfg == cfg
                    || inst
                        .widget
                        .as_mut()
                        .is_some_and(|w| guarded("reconfigure", &item.id, || w.reconfigure(&cfg)).unwrap_or(false));
                if applied {
                    inst.cfg = cfg.clone();
                    Some(inst)
                } else {
                    *slot = Some(inst);
                    None
                }
            });
            let inst = reused.unwrap_or_else(|| {
                recreated.push(self.instances.len());
                let widget = guarded("create", &item.id, || widgets::create(&item.id, &cfg, &self.config)).flatten();
                Instance { widget, item, cfg }
            });
            self.instances.push(inst);
        }
        // Dropping the unused instances here stops their pollers.
        drop(old);
        let Some(entry) = popup_entry else { return };
        match self.instances.iter().position(|i| i.item.instance_id == entry) {
            Some(idx) => {
                if let Some(p) = self.popup.as_mut() {
                    p.owner = PopupOwner::Widget(idx);
                }
                if recreated.contains(&idx) {
                    let inst = &mut self.instances[idx];
                    if let Some(w) = inst.widget.as_mut() {
                        guarded("popup_visibility", &inst.item.id, || w.popup_visibility(true));
                    }
                }
            }
            None => {
                // The owner is gone, so there is no widget to notify.
                self.popup = None;
                self.popup_panel.orderOut(None);
            }
        }
    }

    fn target_screens(&self) -> Vec<Retained<NSScreen>> {
        match self.config.monitors {
            // `mainScreen` is the screen with the key window; the bar belongs on
            // the primary display, which is always first.
            MonitorMode::Main => NSScreen::screens(self.mtm).to_vec().into_iter().take(1).collect(),
            MonitorMode::All => NSScreen::screens(self.mtm).to_vec(),
        }
    }

    fn bar_frame(&self, screen: NSRect) -> NSRect {
        let h = self.config.foreground.resolved_height().max(1.0);
        let y = match self.config.position {
            Position::Top => screen.origin.y + screen.size.height - h,
            Position::Bottom => screen.origin.y,
        };
        NSRect::new(NSPoint::new(screen.origin.x, y), NSSize::new(screen.size.width, h))
    }

    fn setup_screens(&mut self) {
        let screens = self.target_screens();
        while self.screens.len() > screens.len() {
            let s = self.screens.pop().expect("len checked");
            s.bar.close();
            s.background.close();
        }
        for (i, screen) in screens.iter().enumerate() {
            let frame = screen.frame();
            let bar_frame = self.bar_frame(frame);
            if i == self.screens.len() {
                let bar = make_panel(self.mtm, bar_frame, level(CGWindowLevelKey::BackstopMenuLevelKey));
                // Explicit `false` makes the whole window take clicks, including
                // the empty, fully transparent parts of the bar.
                bar.setIgnoresMouseEvents(false);
                let bar_view =
                    CanvasView::new(self.mtm, Kind::Bar(i), NSRect::new(NSPoint::new(0.0, 0.0), bar_frame.size));
                bar.setContentView(Some(&bar_view));
                let background = make_panel(self.mtm, frame, level(CGWindowLevelKey::DesktopWindowLevelKey));
                background.setIgnoresMouseEvents(true);
                let background_view = layer_backed_view(self.mtm, NSRect::new(NSPoint::new(0.0, 0.0), frame.size));
                background.setContentView(Some(&background_view));
                self.screens.push(ScreenPanels { bar, bar_view, background, background_view, background_key: None });
            }
            let config = self.config.clone();
            let s = &mut self.screens[i];
            // Re-apply frame and level every time: sleep/wake and crashes of
            // other apps can leave panels in a corrupted state.
            s.bar.setFrame_display(bar_frame, true);
            s.bar.setLevel(level(CGWindowLevelKey::BackstopMenuLevelKey));
            s.bar_view.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), bar_frame.size));
            s.bar.orderFront(None);
            s.background.setFrame_display(frame, true);
            s.background.setLevel(level(CGWindowLevelKey::DesktopWindowLevelKey));
            update_background(&config, screen, s);
        }
    }

    fn redraw(&mut self) {
        let theme = self.theme();
        let cx = Ctx { theme: &theme, config: &self.config };
        let views: Vec<(usize, &WidgetItem, Node)> = self
            .instances
            .iter()
            .enumerate()
            .map(|(i, inst)| {
                let view = inst.widget.as_ref().and_then(|w| guarded("view", &inst.item.id, || w.view(&cx)));
                (i, &inst.item, view.unwrap_or(Node::Empty))
            })
            .collect();
        let banner = self.banner.lock().clone();
        let narrowest = NSScreen::screens(self.mtm).iter().map(|s| s.frame().size.width).fold(f64::INFINITY, f64::min);
        let reservation = self.config.trailing_reservation(narrowest);
        let node = bar::compose(&self.config, &views, &banner, &theme, reservation);
        for s in &self.screens {
            let size = s.bar_view.frame().size;
            let scene = render(
                &node,
                &AppKitMeasure,
                Size::new(size.width, size.height),
                &ScrollOffsets::new(),
                theme.foreground_outside,
            );
            s.bar_view.set_scene(scene);
        }
        drop(views);
        self.redraw_overlays(&theme);
    }

    /// Popup and configurator only: scrolling them must not re-lay out every bar.
    fn redraw_overlays(&mut self, theme: &Theme) {
        self.redraw_popup(theme);
        if let Some(c) = self.configurator.as_ref().filter(|c| c.window.isVisible()) {
            let node = bar::configurator(&self.config.displayed);
            let size = c.view.frame().size;
            c.view.set_scene(render(
                &node,
                &AppKitMeasure,
                Size::new(size.width, size.height),
                &c.scroll,
                Color::WHITE,
            ));
        }
    }

    fn popup_content(&self, owner: PopupOwner, theme: &Theme) -> Option<Node> {
        match owner {
            PopupOwner::Widget(idx) => {
                let cx = Ctx { theme, config: &self.config };
                let inst = self.instances.get(idx)?;
                let w = inst.widget.as_ref()?;
                guarded("popup", &inst.item.id, || w.popup(&cx)).flatten().map(|n| n.scope(idx))
            }
            PopupOwner::Settings => Some(bar::settings_popup(self.config.background.displayed, self.launch_at_login)),
            PopupOwner::Changelog => Some(bar::changelog_popup()),
        }
    }

    fn redraw_popup(&mut self, theme: &Theme) {
        let Some(p) = &self.popup else { return };
        let Some(node) = self.popup_content(p.owner, theme) else {
            return self.close_popup();
        };
        let screen = self.popup_screen(p.anchor);
        let max =
            Size::new(screen.size.width - 40.0, screen.size.height - self.config.foreground.resolved_height() - 40.0);
        let mut scene = render(&node, &AppKitMeasure, Size::new(INF, INF), &p.scroll, Color::WHITE);
        if scene.size.w > max.w || scene.size.h > max.h {
            // Re-lay out within the screen so scroll areas and wrapping text
            // adapt instead of being cut off.
            let fit = Size::new(scene.size.w.min(max.w), scene.size.h.min(max.h));
            scene = render(&node, &AppKitMeasure, fit, &p.scroll, Color::WHITE);
        }
        let frame = self.popup_frame(screen, p.anchor, scene.size);
        if self.popup_panel.frame() != frame {
            self.popup_panel.setFrame_display(frame, true);
            self.popup_view.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), frame.size));
        }
        self.popup_view.set_scene(scene);
    }

    /// Screen containing the anchor's centre.
    fn popup_screen(&self, anchor: Rect) -> NSRect {
        NSScreen::screens(self.mtm)
            .iter()
            .map(|s| s.frame())
            .find(|f| {
                let (x, y) = (anchor.mid_x(), anchor.y + anchor.h / 2.0);
                x >= f.origin.x && x <= f.origin.x + f.size.width && y >= f.origin.y && y <= f.origin.y + f.size.height
            })
            .or_else(|| NSScreen::mainScreen(self.mtm).map(|s| s.frame()))
            .unwrap_or(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0)))
    }

    /// Popup frame below (or above, for a bottom bar) the anchor, kept 20pt
    /// inside the screen.
    fn popup_frame(&self, screen: NSRect, anchor: Rect, size: Size) -> NSRect {
        let bar_h = self.config.foreground.resolved_height();
        let max_h = screen.size.height - bar_h - 40.0;
        let (w, h) = (size.w.ceil(), size.h.ceil().min(max_h));
        let min_x = screen.origin.x + 20.0;
        let max_x = screen.origin.x + screen.size.width - 20.0 - w;
        let x = (anchor.mid_x() - w / 2.0).clamp(min_x, max_x.max(min_x));
        let y = match self.config.position {
            Position::Top => screen.origin.y + screen.size.height - bar_h - 5.0 - h,
            Position::Bottom => screen.origin.y + bar_h + 5.0,
        };
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
    }

    fn toggle_popup(&mut self, owner: PopupOwner, anchor: Rect) {
        if self.popup.as_ref().is_some_and(|p| p.owner == owner) {
            return self.close_popup();
        }
        self.close_popup();
        match owner {
            PopupOwner::Widget(idx) => {
                let Some(inst) = self.instances.get_mut(idx) else { return };
                let Some(w) = inst.widget.as_mut() else { return };
                guarded("popup_visibility", &inst.item.id, || w.popup_visibility(true));
            }
            PopupOwner::Settings => self.launch_at_login = launch_at_login_enabled(),
            PopupOwner::Changelog => {}
        }
        self.popup = Some(Popup { owner, anchor, scroll: ScrollOffsets::new() });
        let theme = self.theme();
        self.redraw_popup(&theme);
        if self.popup.is_some() {
            self.popup_panel.makeKeyAndOrderFront(None);
        }
    }

    fn close_popup(&mut self) {
        if let Some(p) = self.popup.take() {
            if let PopupOwner::Widget(idx) = p.owner {
                if let Some(inst) = self.instances.get_mut(idx) {
                    if let Some(w) = inst.widget.as_mut() {
                        guarded("popup_visibility", &inst.item.id, || w.popup_visibility(false));
                    }
                }
            }
            self.popup_panel.orderOut(None);
        }
    }

    /// Installs a blurred wallpaper if the screen still wants that one.
    fn set_background(&mut self, key: &str, image: Option<Retained<CGImage>>) {
        let Some(s) = self.screens.iter().find(|s| s.background_key.as_deref() == Some(key)) else { return };
        let Some(layer) = s.background_view.layer() else { return };
        let ns_image = image.map(|cg| {
            NSImage::initWithCGImage_size(
                NSImage::alloc(),
                &cg,
                NSSize::new(CGImage::width(Some(&cg)) as f64, CGImage::height(Some(&cg)) as f64),
            )
        });
        layer.setBackgroundColor(None);
        unsafe { layer.setContents(ns_image.as_deref().map(|i| i as &AnyObject)) };
        layer.setContentsGravity(unsafe { kCAGravityResizeAspectFill });
        layer.setMasksToBounds(true);
    }

    fn reload(&mut self) {
        let parsed =
            std::fs::read_to_string(&self.config_path).map_err(|e| e.to_string()).and_then(|s| Config::parse(&s));
        match parsed {
            Ok(cfg) => {
                self.last_config_error = None;
                if cfg != self.config {
                    self.config = cfg;
                    self.sync_instances();
                    self.setup_screens();
                }
                self.redraw();
            }
            Err(e) => {
                eprintln!("barik: config error: {e}");
                if self.last_config_error.as_deref() != Some(e.as_str()) {
                    crate::sys::notify("Barik Enhanced: config error", &e);
                    self.last_config_error = Some(e);
                }
            }
        }
    }

    fn open_configurator(&mut self) {
        let ns_app = NSApplication::sharedApplication(self.mtm);
        if let Some(c) = &self.configurator {
            c.window.makeKeyAndOrderFront(None);
            ns_app.activate();
            return;
        }
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(680.0, 560.0));
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(self.mtm),
                frame,
                NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str("Configure Widgets"));
        window.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.11, 0.11, 0.12, 1.0)));
        let view = CanvasView::new(self.mtm, Kind::Configurator, frame);
        window.setContentView(Some(&view));
        window.center();
        window.makeKeyAndOrderFront(None);
        ns_app.activate();
        self.configurator = Some(Configurator { window, view, scroll: ScrollOffsets::new() });
        self.redraw();
    }

    fn host_msg(&mut self, kind: Kind, name: &str, arg: &Arg, anchor: Rect) {
        match name {
            msg::BANNER_CHANGELOG => self.toggle_popup(PopupOwner::Changelog, anchor),
            msg::BANNER_DISMISS => self.banner.update(|b| b.whats_new = false),
            msg::BANNER_UPDATE => {
                crate::sys::open_url("https://github.com/MateoCerquetella/barik-enhanced/releases/latest")
            }
            _ if kind == Kind::Configurator => {
                let mut items: Vec<(String, Table)> =
                    self.config.displayed.iter().map(|d| (d.id.clone(), d.inline.clone())).collect();
                bar::configurator_apply(&mut items, name, arg.num() as usize);
                if let Err(e) = config::write_displayed(&items) {
                    eprintln!("barik: saving widget order failed: {e}");
                }
                self.reload();
            }
            _ => {}
        }
    }

    fn app_action(&mut self, action: AppAction, anchor: Option<Rect>) {
        let ns_app = NSApplication::sharedApplication(self.mtm);
        match action {
            AppAction::ShowSettings => {
                if let Some(a) = anchor {
                    self.toggle_popup(PopupOwner::Settings, a)
                }
            }
            AppAction::Configure => {
                self.close_popup();
                self.open_configurator();
            }
            AppAction::EditConfig => crate::sys::open_path(&self.config_path.to_string_lossy()),
            AppAction::Reload => {
                self.reload();
                poll::poke_all();
            }
            AppAction::Quit => ns_app.terminate(None),
            AppAction::About => {
                self.close_popup();
                ns_app.activate();
                ns_app.orderFrontStandardAboutPanel(None);
            }
            AppAction::ToggleLaunchAtLogin => {
                toggle_launch_at_login();
                self.launch_at_login = launch_at_login_enabled();
            }
            AppAction::ToggleBackgroundBlur => {
                let enable = !self.config.background.displayed;
                let mut edits =
                    vec![("experimental.background.displayed", if enable { "true" } else { "false" }, false)];
                if enable {
                    // 1 is ultra-thin: frosts the wallpaper instead of graying it out.
                    edits.push(("experimental.background.blur", "1", false));
                }
                if let Err(e) = config::edit_values(&edits) {
                    eprintln!("barik: saving background setting failed: {e}");
                }
                self.reload();
            }
        }
    }
}

// MARK: entry points from views and sys

pub fn redraw() {
    if !REDRAW_QUEUED.swap(true, Ordering::AcqRel) {
        with_app(|app| {
            REDRAW_QUEUED.store(false, Ordering::Release);
            app.redraw();
        });
    }
}

pub fn app_action(action: AppAction, anchor: Option<Rect>) {
    with_app(move |app| app.app_action(action, anchor));
}

pub fn dispatch(kind: Kind, scope: Option<usize>, action: Action, anchor: Rect) {
    if let (Action::Msg(name, arg), Some(idx)) = (&action, scope) {
        // Widget actions run with the widget taken out and the app state
        // released: an action may run a modal prompt, which spins the run loop
        // and must not block reloads, wake handling or popup closing meanwhile.
        let taken = APP.with(|a| {
            let mut guard = a.try_borrow_mut().ok()?;
            let inst = guard.as_mut()?.instances.get_mut(idx)?;
            Some((inst.item.instance_id.clone(), inst.widget.take()?))
        });
        if let Some((entry, mut widget)) = taken {
            guarded("on_action", &entry, || widget.on_action(name, arg));
            with_app(move |app| {
                // The entry may have been rebuilt or removed while the action ran.
                if let Some(inst) = app.instances.iter_mut().find(|i| i.item.instance_id == entry && i.widget.is_none())
                {
                    inst.widget = Some(widget);
                }
                app.redraw();
            });
        }
        return;
    }
    with_app(move |app| {
        match action {
            Action::TogglePopup => {
                if let Some(idx) = scope {
                    app.toggle_popup(PopupOwner::Widget(idx), anchor);
                }
            }
            Action::Msg(name, arg) => app.host_msg(kind, name, &arg, anchor),
            Action::Slide(_) => {}
            Action::OpenUrl(url) => {
                crate::sys::open_url(&url);
                app.close_popup();
            }
            Action::App(a) => app.app_action(a, Some(anchor)),
        }
        app.redraw();
    });
}

pub fn scroll(kind: Kind, id: &'static str, delta: f64, max_offset: f64) {
    with_app(move |app| {
        let offsets = match kind {
            Kind::Popup => app.popup.as_mut().map(|p| &mut p.scroll),
            Kind::Configurator => app.configurator.as_mut().map(|c| &mut c.scroll),
            Kind::Bar(_) => None,
        };
        if let Some(o) = offsets {
            let v = o.entry(id).or_insert(0.0);
            *v = (*v + delta).clamp(0.0, max_offset);
            let theme = app.theme();
            app.redraw_overlays(&theme);
        }
    });
}

// MARK: background

fn update_background(config: &Config, screen: &NSScreen, s: &mut ScreenPanels) {
    let bg = &config.background;
    if !bg.displayed {
        s.background.orderOut(None);
        s.background_key = None;
        return;
    }
    let frame = screen.frame();
    let h = bg.resolved_height().unwrap_or(frame.size.height).min(frame.size.height);
    // The view is top-aligned within the full-screen panel.
    s.background_view.setFrame(NSRect::new(NSPoint::new(0.0, frame.size.height - h), NSSize::new(frame.size.width, h)));
    let Some(layer) = s.background_view.layer() else { return };
    let url = NSWorkspace::sharedWorkspace().desktopImageURLForScreen(screen);
    let key = format!(
        "{}|{}|{}x{}|{}",
        url.as_ref().and_then(|u| u.path()).map(|p| p.to_string()).unwrap_or_default(),
        bg.blur,
        frame.size.width,
        h,
        bg.black()
    );
    if s.background_key.as_deref() != Some(key.as_str()) {
        s.background_key = Some(key.clone());
        if bg.black() {
            unsafe { layer.setContents(None) };
            layer.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.6).CGColor()));
        } else if let Some(path) = url.and_then(|u| u.path()).map(|p| p.to_string()) {
            // Decoding and blurring a wallpaper takes long enough to stall the
            // bar, so it runs on its own thread; the old image stays up until
            // the new one is ready.
            let (width, radius) = (frame.size.width, bg.blur_radius());
            std::thread::spawn(move || {
                let image = objc2::rc::autoreleasepool(|_| blurred_wallpaper(&path, width, radius));
                crate::sys::run_on_main(move || with_app(move |app| app.set_background(&key, image)));
            });
        }
    }
    s.background.orderFront(None);
}

/// Gaussian blur of the wallpaper, rendered at half the screen's point width:
/// a blurred image loses nothing at that size and a 5K wallpaper would
/// otherwise cost ~60 MB of memory.
fn blurred_wallpaper(path: &str, screen_w: f64, radius: f64) -> Option<Retained<CGImage>> {
    static CONTEXT: OnceLock<Retained<CIContext>> = OnceLock::new();
    unsafe {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        let image = CIImage::imageWithContentsOfURL(&url)?;
        let extent = image.extent();
        if extent.size.width <= 0.0 {
            return None;
        }
        let scale = (screen_w / 2.0 / extent.size.width).min(1.0);
        let scaled = image.imageByApplyingTransform(CGAffineTransformMakeScale(scale, scale));
        let target = scaled.extent();
        let blurred = scaled
            .imageByClampingToExtent()
            .imageByApplyingGaussianBlurWithSigma(radius * scale * 2.0)
            .imageByCroppingToRect(target);
        CONTEXT.get_or_init(|| CIContext::context()).createCGImage_fromRect(&blurred, target)
    }
}

// MARK: services

fn launch_at_login_enabled() -> bool {
    unsafe {
        objc2_service_management::SMAppService::mainAppService().status()
            == objc2_service_management::SMAppServiceStatus::Enabled
    }
}

fn toggle_launch_at_login() {
    let service = unsafe { objc2_service_management::SMAppService::mainAppService() };
    let result = unsafe {
        if launch_at_login_enabled() {
            service.unregisterAndReturnError()
        } else {
            service.registerAndReturnError()
        }
    };
    if let Err(e) = result {
        eprintln!("barik: launch at login: {}", e.localizedDescription());
    }
}

/// Shows "What's new" once per installed version (Swift `VersionChecker`),
/// and only when the changelog has an entry for it.
fn take_whats_new() -> bool {
    let dir = config::home().join("Library/Application Support/barik");
    let file = dir.join("current_barik_version");
    if std::fs::read_to_string(&file).is_ok_and(|v| v == bar::VERSION) {
        return false;
    }
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&file, bar::VERSION);
    bar::has_changelog_entry()
}

/// Checks GitHub for a newer release every 4 hours.
fn check_updates(banner: Shared<Banner>) -> Poller {
    Poller::spawn(
        "updates",
        || Duration::from_secs(4 * 3600),
        move || {
            let resp = crate::http::agent()
                .get("https://api.github.com/repos/MateoCerquetella/barik-enhanced/releases/latest")
                .call();
            let tag = resp
                .ok()
                .and_then(|r| r.into_json::<serde_json::Value>().ok())
                .and_then(|j| j["tag_name"].as_str().map(str::to_owned));
            if let Some(tag) = tag {
                let newer = bar::compare_versions(&tag, bar::VERSION) > 0;
                banner.update(|b| b.update = newer.then_some(tag));
            }
        },
    )
}

/// Reloads the config when the file changes. Polls mtime and size once a
/// second, which also survives editors that save by atomic rename.
fn watch_config(path: PathBuf) -> Poller {
    let stamp =
        |p: &PathBuf| std::fs::metadata(p).ok().map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
    let mut last = stamp(&path);
    Poller::spawn(
        "config-watch",
        || Duration::from_secs(1),
        move || {
            let now = stamp(&path);
            if now.is_some() && now != last {
                last = now;
                crate::sys::run_on_main(|| {
                    with_app(App::reload);
                });
            }
        },
    )
}

// MARK: system notifications

fn observe_system(popup_panel: &PopupPanel) -> Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>> {
    let main_queue = NSOperationQueue::mainQueue();
    let mut tokens = Vec::new();
    let mut observe = |center: &NSNotificationCenter, name: &NSString, object: Option<&AnyObject>, f: fn()| {
        let block = RcBlock::new(move |_: NonNull<NSNotification>| f());
        tokens.push(unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(name), object, Some(&main_queue), &block)
        });
    };
    let default = NSNotificationCenter::defaultCenter();
    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    unsafe {
        observe(&default, NSApplicationDidChangeScreenParametersNotification, None, || {
            with_app(|app| {
                app.close_popup();
                app.setup_screens();
                app.redraw();
            });
        });
        observe(&workspace, NSWorkspaceDidWakeNotification, None, || after_wake(1.0));
        observe(&workspace, NSWorkspaceSessionDidBecomeActiveNotification, None, || after_wake(0.5));
        observe(&workspace, NSWorkspaceScreensDidWakeNotification, None, || after_wake(0.5));
    }
    let panel: &AnyObject = popup_panel;
    observe(&default, unsafe { NSWindowDidResignKeyNotification }, Some(panel), || {
        // Deferred and re-checked: switching popups orders the panel out and
        // straight back in, and that new popup must survive this notification.
        DispatchQueue::main().exec_async(|| {
            with_app(|app| {
                if !app.popup_panel.isKeyWindow() {
                    app.close_popup();
                }
            });
        });
    });
    let distributed = NSDistributedNotificationCenter::defaultCenter();
    observe(&distributed, &NSString::from_str("AppleInterfaceThemeChangedNotification"), None, crate::sys::invalidate);
    tokens
}

static WAKE_GENERATION: AtomicU64 = AtomicU64::new(0);

/// One wake fires several notifications; only the last one schedules work.
fn after_wake(delay_secs: f64) {
    let generation = WAKE_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs_f64(delay_secs));
        if WAKE_GENERATION.load(Ordering::Acquire) != generation {
            return;
        }
        crate::sys::run_on_main(|| {
            with_app(|app| {
                app.setup_screens();
                app.redraw();
            });
            poll::poke_all();
        });
    });
}
