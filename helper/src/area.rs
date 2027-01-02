//! The box a person draws round a part of the screen (`area` in `PROTOCOL.md`). It is drawn in a
//! process of its own, this program started with [`FLAG`]: the helper goes on answering meanwhile,
//! and what lies over the screen is gone for certain once that process is. It prints the box and
//! quits, or quits without a word when there is none.

use objc2::rc::Retained;
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2::{define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDidFinishLaunchingNotification,
    NSBackingStoreType, NSColor, NSCursor, NSEvent, NSFrameRect, NSPanel, NSRectFill, NSScreen,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
    NSWorkspace, NSWorkspaceScreensDidSleepNotification,
    NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationCenter,
    NSNotificationSuspensionBehavior, NSObject, NSPoint, NSRect, NSSize, NSString,
};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Starts this program to draw the box.
pub const FLAG: &str = "--choose-area";
/// A box nobody draws goes away by itself: before the service stops waiting for it.
const MOST_TIME: Duration = Duration::from_secs(9 * 60);
/// A box smaller than this either way is a click.
const LEAST: f64 = 4.0;
/// `NSScreenSaverWindowLevel`: over every window, the menu bar and the Dock.
const LEVEL: isize = 1000;
/// How dark what is not in the box is.
const DIM: f64 = 0.3;
const ESCAPE: u16 = 53;

/// A rectangle in points. On the screen: from the top left corner of the main display, as windows
/// are listed and pictures are taken. A display left of it or above it has negative places.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    pub fn overlaps(&self, other: &Area) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }

    fn parse(printed: &str) -> Option<Area> {
        let mut numbers = printed.split_whitespace().map(|n| n.parse::<f64>().ok());
        let mut next = || numbers.next()?.filter(|n| n.is_finite());
        let area = Area {
            x: next()?,
            y: next()?,
            width: next()?,
            height: next()?,
        };
        (area.width >= 1.0 && area.height >= 1.0).then_some(area)
    }
}

/// The box between two points of a display of this size, in whole points and within the display:
/// the pointer may leave it. None for a click.
fn between(from: (f64, f64), to: (f64, f64), size: (f64, f64)) -> Option<Area> {
    let span = |a: f64, b: f64, most: f64| {
        let start = a.min(b).clamp(0.0, most).floor();
        let end = a.max(b).clamp(0.0, most).ceil();
        (start, end - start)
    };
    let (x, width) = span(from.0, to.0, size.0);
    let (y, height) = span(from.1, to.1, size.1);
    (width >= LEAST && height >= LEAST).then_some(Area {
        x,
        y,
        width,
        height,
    })
}

/// Where `drawn`, measured from the bottom left corner of `display`, is on the screen. AppKit has
/// the place of `display` from the bottom left corner of the main display, which is `main` high.
fn on_screen(drawn: Area, display: Area, main: f64) -> Area {
    Area {
        x: display.x + drawn.x,
        y: main - (display.y + drawn.y + drawn.height),
        ..drawn
    }
}

/// The process the box is drawn in.
pub type Drawing = Arc<Mutex<Child>>;

/// Asks the person for a box: it comes from [`drawn`].
pub fn ask() -> Result<(Drawing, ChildStdout), String> {
    let failed = |e: io::Error| format!("Could not ask for a part of the screen: {e}");
    let mut child = Command::new(std::env::current_exe().map_err(failed)?)
        .arg(FLAG)
        // It ends when this one does: nothing is ever written to it.
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    let printed = child.stdout.take().expect("it was piped");
    Ok((Arc::new(Mutex::new(child)), printed))
}

/// Waits for the box, none when the person drew none or was stopped.
pub fn drawn(drawing: &Drawing, mut printed: ChildStdout) -> Option<Area> {
    let mut line = String::new();
    let read = (&mut printed).take(200).read_to_string(&mut line);
    let mut child = drawing.lock().unwrap_or_else(|e| e.into_inner());
    // It has closed what it prints to, so it is ending, or has said too much.
    let _ = child.kill();
    let _ = child.wait();
    read.ok().and_then(|_| Area::parse(&line))
}

/// Takes the box away: [`drawn`] gives none.
pub fn stop(drawing: &Drawing) {
    let _ = drawing.lock().unwrap_or_else(|e| e.into_inner()).kill();
}

// ---- The process that draws it ----

/// Says what was drawn, and ends the process and what it has on the screen.
fn leave(area: Option<Area>) -> ! {
    if let Some(a) = area {
        let mut out = io::stdout();
        let _ = writeln!(out, "{} {} {} {}", a.x, a.y, a.width, a.height);
        let _ = out.flush();
    }
    // Called from AppKit's handlers, which have no way to end `run` with a result.
    #[allow(clippy::disallowed_methods)]
    std::process::exit(0)
}

/// What lies over one display.
struct Display {
    place: Area,
    /// How high the main display is.
    main: f64,
    /// Where the button went down, and where the pointer is.
    drag: Cell<Option<(NSPoint, NSPoint)>>,
}

impl Display {
    fn drawn(&self) -> Option<Area> {
        let (from, to) = self.drag.get()?;
        let size = (self.place.width, self.place.height);
        between((from.x, from.y), (to.x, to.y), size)
    }
}

define_class!(
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "BateAreaPanel"]
    struct Panel;

    impl Panel {
        // One with no frame does not take the keys otherwise.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }
    }
);

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Display]
    #[name = "BateAreaView"]
    struct Cover;

    impl Cover {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::crosshairCursor());
        }

        // Cursor rectangles are for the window with the keys: on the other displays the pointer is
        // followed by a tracking area.
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            NSCursor::crosshairCursor().set();
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, _event: &NSEvent) {
            NSCursor::crosshairCursor().set();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let at = event.locationInWindow();
            self.ivars().drag.set(Some((at, at)));
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if let Some((from, _)) = self.ivars().drag.get() {
                self.ivars().drag.set(Some((from, event.locationInWindow())));
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            let display = self.ivars();
            if let Some(drawn) = display.drawn() {
                leave(Some(on_screen(drawn, display.place, display.main)));
            }
            display.drag.set(None);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, _event: &NSEvent) {
            leave(None);
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if event.keyCode() == ESCAPE {
                leave(None);
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, DIM).set();
            NSRectFill(self.bounds());
            if let Some(drawn) = self.ivars().drawn() {
                let drawn = rect(drawn);
                NSColor::clearColor().set();
                NSRectFill(drawn);
                NSColor::whiteColor().set();
                NSFrameRect(drawn);
            }
        }
    }
);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Vec<Retained<Panel>>>]
    #[name = "BateAreaWatch"]
    struct Watch;

    impl Watch {
        // A window takes the keys only once the program has finished its start.
        #[unsafe(method(started:))]
        fn started(&self, _note: &NSNotification) {
            let panels = cover_all(self.mtm());
            if panels.is_empty() {
                leave(None);
            }
            self.ivars().replace(panels);
        }

        #[unsafe(method(away:))]
        fn away(&self, _note: &NSNotification) {
            leave(None);
        }
    }
);

/// Covers the displays once the program has started, and ends it when the person leaves the Mac:
/// it sleeps, it is locked, or another person's session is in front.
fn watch(main: MainThreadMarker) -> Retained<Watch> {
    let this = Watch::alloc(main).set_ivars(RefCell::default());
    // SAFETY: the designated initializer of `NSObject`, the superclass.
    let watch: Retained<Watch> = unsafe { msg_send![super(this), init] };
    // SAFETY: the names are constants of AppKit, and both methods take the notification.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            &watch,
            sel!(started:),
            Some(NSApplicationDidFinishLaunchingNotification),
            None,
        );
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        for name in [
            NSWorkspaceWillSleepNotification,
            NSWorkspaceScreensDidSleepNotification,
            NSWorkspaceSessionDidResignActiveNotification,
        ] {
            workspace.addObserver_selector_name_object(&watch, sel!(away:), Some(name), None);
        }
        // AppKit holds these back from a program that is not in front, unless asked not to.
        NSDistributedNotificationCenter::defaultCenter()
            .addObserver_selector_name_object_suspensionBehavior(
                &watch,
                sel!(away:),
                Some(&NSString::from_str("com.apple.screenIsLocked")),
                None,
                NSNotificationSuspensionBehavior::DeliverImmediately,
            );
    }
    watch
}

fn rect(area: Area) -> NSRect {
    NSRect::new(
        NSPoint::new(area.x, area.y),
        NSSize::new(area.width, area.height),
    )
}

fn area_of(rect: NSRect) -> Area {
    Area {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGDisplayRegisterReconfigurationCallback(
        callback: extern "C" fn(u32, u32, *mut c_void),
        user: *mut c_void,
    ) -> i32;
}

/// A display came, went or changed: what lies over them no longer fits.
extern "C" fn displays_changed(_display: u32, _flags: u32, _user: *mut c_void) {
    leave(None);
}

/// Covers every display until a box is drawn on one of them, or the person goes back: Esc or the
/// other mouse button. Also gone when the Mac sleeps or is locked.
pub fn run() -> ! {
    let Some(main) = MainThreadMarker::new() else {
        leave(None);
    };
    thread::spawn(|| {
        // The helper is gone.
        let _ = io::stdin().read(&mut [0]);
        leave(None);
    });
    thread::spawn(|| {
        thread::sleep(MOST_TIME);
        leave(None);
    });
    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    // The centres do not keep it.
    let _watch = watch(main);
    // SAFETY: the callback is a function of this program and takes no user data.
    unsafe { CGDisplayRegisterReconfigurationCallback(displays_changed, std::ptr::null_mut()) };
    app.run();
    leave(None)
}

/// Every display with its [`cover`]; the one the pointer is on has the keys.
fn cover_all(main: MainThreadMarker) -> Vec<Retained<Panel>> {
    let screens = NSScreen::screens(main);
    let high = screens.firstObject().map_or(0.0, |s| s.frame().size.height);
    let pointer = NSEvent::mouseLocation();
    let pointer = Area {
        x: pointer.x,
        y: pointer.y,
        width: 1.0,
        height: 1.0,
    };
    let panels = (screens.iter())
        .map(|screen| {
            let place = area_of(screen.frame());
            let panel = cover(main, place, high);
            if place.overlaps(&pointer) {
                panel.makeKeyAndOrderFront(None);
            } else {
                panel.orderFrontRegardless();
            }
            panel
        })
        .collect();
    NSCursor::crosshairCursor().set();
    panels
}

/// A panel over the display at `place`, which shows all of it, darker.
fn cover(main: MainThreadMarker, place: Area, high: f64) -> Retained<Panel> {
    let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    // SAFETY: the designated initializer of `NSPanel`, the superclass, with its own arguments.
    let panel: Retained<Panel> = unsafe {
        msg_send![
            Panel::alloc(main),
            initWithContentRect: rect(place),
            styleMask: style,
            backing: NSBackingStoreType::Buffered,
            defer: false,
        ]
    };
    // A panel goes away with its program unless told to stay, and this one is never in front.
    panel.setHidesOnDeactivate(false);
    panel.setBecomesKeyOnlyIfNeeded(false);
    panel.setLevel(LEVEL);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
    panel.setOpaque(false);
    panel.setHasShadow(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    // Where nothing is drawn a click would go through to the app below.
    panel.setIgnoresMouseEvents(false);
    let view = Cover::alloc(main).set_ivars(Display {
        place,
        main: high,
        drag: Cell::new(None),
    });
    let frame = rect(Area {
        x: 0.0,
        y: 0.0,
        ..place
    });
    // SAFETY: the designated initializer of `NSView`, the superclass.
    let view: Retained<Cover> = unsafe { msg_send![super(view), initWithFrame: frame] };
    let options = NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::MouseMoved
        | NSTrackingAreaOptions::ActiveAlways
        | NSTrackingAreaOptions::InVisibleRect;
    // SAFETY: the owner is the view, which answers both events, and outlives its own area.
    let pointer = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            frame,
            options,
            Some(&view),
            None,
        )
    };
    view.addTrackingArea(&pointer);
    panel.setContentView(Some(&view));
    panel.makeFirstResponder(Some(&view));
    panel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: f64, y: f64, width: f64, height: f64) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_box_is_where_it_was_drawn_on_every_display() {
        // Twice as sharp, and the one beside it is not: both are measured in points.
        let main = area(0.0, 0.0, 1512.0, 982.0);
        let right = area(1512.0, -98.0, 1920.0, 1080.0);
        let above_left = area(-1080.0, 982.0, 1080.0, 1920.0);
        let box_at = |display: Area, from, to| {
            let drawn = between(from, to, (display.width, display.height)).unwrap();
            on_screen(drawn, display, main.height)
        };
        // From the top left corner down, in each.
        let down = |d: Area| box_at(d, (10.0, d.height - 20.0), (110.0, d.height - 70.0));
        assert_eq!(down(main), area(10.0, 20.0, 100.0, 50.0));
        assert_eq!(down(right), area(1522.0, 20.0, 100.0, 50.0));
        assert_eq!(down(above_left), area(-1070.0, -1900.0, 100.0, 50.0));
        // Drawn from any corner, and past the edge, it is the same one and stays on the display.
        assert_eq!(
            box_at(right, (1900.0, 30.5), (2500.0, -40.0)),
            area(1512.0 + 1900.0, 982.0 + 98.0 - 31.0, 20.0, 31.0)
        );
        assert_eq!(
            box_at(main, (110.0, 912.0), (10.0, 962.0)),
            down(main),
            "from the other corner"
        );
        // A click is no box.
        assert_eq!(between((5.0, 5.0), (7.0, 300.0), (100.0, 400.0)), None);
    }

    #[test]
    fn what_was_printed_is_the_box_and_anything_else_is_none() {
        assert_eq!(
            Area::parse("-1070 -1900 100 50\n"),
            Some(area(-1070.0, -1900.0, 100.0, 50.0))
        );
        for bad in ["", "1 2 3", "1 2 0 5", "1 2 inf 5", "a b c d"] {
            assert_eq!(Area::parse(bad), None, "{bad}");
        }
    }
}
