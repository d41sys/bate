//! A page a bot made, seen in a window of its own, and an SVG drawn as a picture (ADR 0003). The
//! system's web view does both, and is loaded and started only when one is asked for.
//!
//! What a bot wrote runs in there, so it is closed in, each way more than once where there is one:
//! - It gets no address on a network: WebKit is told that no host may be reached, the page's own
//!   policy (`POLICY`) and the rules (`RULES`) allow none, no name is looked up, and calls between browsers, the microphone, the camera and
//!   speech are off. WebKit has no public setting for the
//!   first and the last; on a macOS without one of them no web
//!   view is made, and the window says so, with the source still a press away.
//! - It is given to the web view as bytes, under an address nothing else answers, with an origin
//!   of its own: it reads no file, and no cookies or storage of another page. Nothing it keeps
//!   outlasts its window.
//! - It goes nowhere: every address it asks for but its own is refused. What WebKit does for the
//!   person without asking is off too: the preview of a link pressed hard, and all of the menu of
//!   a right click but Copy (it saves what a link leads to).
//! - It works in a process of its own. One that never stops is ended with its window.

use crate::pane::{Drawn, Seen, Viewer};
use block2::{DynBlock, RcBlock};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{
    AnyClass, AnyObject, Bool, ClassBuilder, NSObjectProtocol, ProtocolObject, Sel,
};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSBackingStoreType, NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSMenu, NSToolbar,
    NSToolbarDelegate, NSToolbarDisplayMode, NSToolbarItem, NSUserInterfaceItemIdentification,
    NSView, NSWindow, NSWindowDelegate, NSWindowStyleMask, NSWindowToolbarStyle,
};
use objc2_foundation::{
    NSArray, NSBundle, NSData, NSDictionary, NSError, NSNotification, NSObject, NSPoint, NSRect,
    NSSet, NSSize, NSString, NSURL, NSURLRequest,
};
use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_int;
use std::rc::Rc;

/// What a page may use: what is written in it, and nothing else.
const POLICY: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob:; \
    style-src 'unsafe-inline'; img-src data: blob:; media-src data: blob:; font-src data:; \
    worker-src blob:; form-action 'none'; base-uri 'none'; sandbox allow-scripts";
/// The same once more as rules for WebKit, which it also asks before it looks up a name: a page
/// could send words out as the name of a host.
const RULES: &str = r#"[
    {"trigger": {"url-filter": ".*"}, "action": {"type": "block"}},
    {"trigger": {"url-filter": "^bate-page:"}, "action": {"type": "ignore-previous-rules"}},
    {"trigger": {"url-filter": "^data:"}, "action": {"type": "ignore-previous-rules"}},
    {"trigger": {"url-filter": "^blob:"}, "action": {"type": "ignore-previous-rules"}},
    {"trigger": {"url-filter": "^about:"}, "action": {"type": "ignore-previous-rules"}}
]"#;
/// Where a page is, for itself.
const ADDRESS: &str = "bate-page://page/";
/// The window's size when it opens.
const SIZE: NSSize = NSSize::new(760.0, 620.0);
/// The longest side of a drawn SVG, and the size of one that says none.
const DRAWN: f64 = 1200.0;
/// How long an SVG may take to draw.
const DRAWING: f64 = 10.0;

const NO_VIEW: &str = "This Mac has no web view.";
const OPEN_MAC: &str = "This macOS cannot keep a page off the network.";

type Done = Box<dyn FnOnce(Drawn)>;

/// The system's web view.
pub struct System;

impl Viewer for System {
    fn show(&self, page: Seen) {
        show(page);
    }

    fn draw(&self, svg: Vec<u8>, done: Done) {
        draw_svg(&svg, done);
    }
}

thread_local! {
    /// `RULES`, once WebKit has read them.
    static READ: OnceCell<Retained<AnyObject>> = const { OnceCell::new() };
    /// The window, while it is open.
    static OPEN: RefCell<Option<Retained<Controller>>> = const { RefCell::new(None) };
    /// The SVGs being drawn, each for the pane that asked.
    static DRAW: RefCell<Vec<Retained<Painter>>> = const { RefCell::new(Vec::new()) };
}

/// Ends a page with what it still does, one that never stops too.
fn end(view: &AnyObject) {
    // SAFETY: `view` is a `WKWebView` (only `closed_view` makes what comes here); both messages
    // take no argument and give nothing, and the private one is sent only where it exists.
    unsafe {
        let _: () = msg_send![view, setNavigationDelegate: None::<&AnyObject>];
        let kill = sel!(_killWebContentProcessAndResetState);
        let knows: Bool = msg_send![view, respondsToSelector: kill];
        if knows.as_bool() {
            let _: () = msg_send![view, _killWebContentProcessAndResetState];
        }
    }
}

fn class(name: &std::ffi::CStr) -> Result<&'static AnyClass, String> {
    AnyClass::get(name).ok_or_else(|| NO_VIEW.to_owned())
}

fn webkit() -> Result<(), String> {
    let framework = NSString::from_str("/System/Library/Frameworks/WebKit.framework");
    // SAFETY: one of the system's own frameworks: its code may run in this program.
    let there = NSBundle::bundleWithPath(&framework).is_some_and(|b| unsafe { b.load() });
    there.then_some(()).ok_or_else(|| NO_VIEW.to_owned())
}

/// Starts WebKit and gives `then` the rules every view has: at once, but for the first time.
fn with_rules(_main: MainThreadMarker, then: impl FnOnce(Result<&AnyObject, String>) + 'static) {
    if let Some(rules) = READ.with(|r| r.get().cloned()) {
        return then(Ok(&rules));
    }
    let class = match webkit().and_then(|()| class(c"WKContentRuleListStore")) {
        Ok(class) => class,
        Err(why) => return then(Err(why)),
    };
    let then = Cell::new(Some(then));
    let read = RcBlock::new(move |rules: *mut AnyObject, _: *mut NSError| {
        // SAFETY: none, or the rules, which WebKit keeps during the call.
        let rules = unsafe { Retained::retain(rules) };
        if let Some(rules) = &rules {
            READ.with(|r| r.set(rules.clone()).ok());
        }
        if let Some(then) = then.take() {
            then(rules.as_deref().ok_or_else(|| OPEN_MAC.to_owned()));
        }
    });
    // WebKit keeps what it made of the rules in a file, which is made anew each time.
    let place = std::env::temp_dir().join("bate-page-rules");
    let place = NSURL::fileURLWithPath(&NSString::from_str(&place.to_string_lossy()));
    // SAFETY: on the main thread (`_main`), where the answer comes too; the messages are the
    // store's own and take an address, two strings, and a block of the rules and an error.
    unsafe {
        let store: Retained<AnyObject> = msg_send![class, storeWithURL: &*place];
        let _: () = msg_send![&store,
            compileContentRuleListForIdentifier: &*NSString::from_str("page"),
            encodedContentRuleList: &*NSString::from_str(RULES), completionHandler: &*read];
    }
}

/// `WKWebView` with a menu that only copies. Made when WebKit is there.
fn view_class() -> Result<&'static AnyClass, String> {
    const NAME: &std::ffi::CStr = c"BatePageView";
    extern "C-unwind" fn will_open(_: &NSView, _: Sel, menu: &NSMenu, _: &AnyObject) {
        for item in menu.itemArray() {
            let name = item.identifier().map(|name| name.to_string());
            if name.as_deref() != Some("WKMenuItemIdentifierCopy") {
                menu.removeItem(&item);
            }
        }
    }
    if let Some(made) = AnyClass::get(NAME) {
        return Ok(made);
    }
    let mut made =
        ClassBuilder::new(NAME, class(c"WKWebView")?).ok_or_else(|| NO_VIEW.to_owned())?;
    // SAFETY: `NSView`'s own method, with its types: it takes a menu and an event, gives nothing.
    unsafe {
        made.add_method(
            sel!(willOpenMenu:withEvent:),
            will_open as extern "C-unwind" fn(_, _, _, _),
        );
    }
    Ok(made.register())
}

/// A web view that is closed in, or why there is none. `scripts`: what is in the page may run.
fn closed_view(
    _main: MainThreadMarker,
    rules: &AnyObject,
    size: NSSize,
    scripts: bool,
    delegate: &AnyObject,
) -> Result<Retained<NSView>, String> {
    // SAFETY: on the main thread, as WebKit asks (`_main`). Each message is one of the class it is
    // sent to, with the types of WebKit's headers; those WebKit does not publish are sent only
    // after the object said it knows them, and take a set of strings or one `BOOL`. WebKit keeps
    // no strong hold of the delegate, which its owner keeps as long as the view.
    unsafe {
        let config: Retained<AnyObject> = msg_send![class(c"WKWebViewConfiguration")?, new];
        let store: Retained<AnyObject> =
            msg_send![class(c"WKWebsiteDataStore")?, nonPersistentDataStore];
        let _: () = msg_send![&config, setWebsiteDataStore: &*store];
        let prefs: Retained<AnyObject> = msg_send![&config, preferences];
        let knows: Bool = msg_send![&config, respondsToSelector: sel!(_setAllowedNetworkHosts:)];
        let mut closed = knows.as_bool();
        for setter in [
            sel!(_setPeerConnectionEnabled:),
            sel!(_setMediaDevicesEnabled:),
            sel!(_setSpeechRecognitionEnabled:),
        ] {
            let knows: Bool = msg_send![&prefs, respondsToSelector: setter];
            closed &= knows.as_bool();
        }
        if !closed {
            return Err(OPEN_MAC.to_owned());
        }
        let none = NSSet::<NSString>::new();
        let _: () = msg_send![&config, _setAllowedNetworkHosts: &*none];
        let _: () = msg_send![&prefs, _setPeerConnectionEnabled: Bool::NO];
        let _: () = msg_send![&prefs, _setMediaDevicesEnabled: Bool::NO];
        // Older ones look up a name for more than the rules see; a later one may have no such word.
        let knows: Bool = msg_send![&prefs, respondsToSelector: sel!(_setDNSPrefetchingEnabled:)];
        if knows.as_bool() {
            let _: () = msg_send![&prefs, _setDNSPrefetchingEnabled: Bool::NO];
        }
        let content: Retained<AnyObject> = msg_send![&config, userContentController];
        let _: () = msg_send![&content, addContentRuleList: rules];
        let _: () = msg_send![&prefs, _setSpeechRecognitionEnabled: Bool::NO];
        let _: () = msg_send![&prefs, setJavaScriptCanOpenWindowsAutomatically: Bool::NO];
        let page: Retained<AnyObject> = msg_send![&config, defaultWebpagePreferences];
        let _: () = msg_send![&page, setAllowsContentJavaScript: Bool::new(scripts)];
        let view: Allocated<NSView> = msg_send![view_class()?, alloc];
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), size);
        let view: Retained<NSView> = msg_send![view, initWithFrame: frame, configuration: &*config];
        let _: () = msg_send![&view, setNavigationDelegate: delegate];
        let _: () = msg_send![&view, setAllowsLinkPreview: Bool::NO];
        Ok(view)
    }
}

/// Gives the view `html` to show.
fn load(view: &NSView, html: &[u8]) {
    let Some(url) = NSURL::URLWithString(&NSString::from_str(ADDRESS)) else {
        return;
    };
    let request = NSURLRequest::requestWithURL(&url);
    let (names, values): (Vec<_>, Vec<_>) = [
        ("Content-Type", "text/html; charset=utf-8"),
        ("Content-Security-Policy", POLICY),
        ("X-DNS-Prefetch-Control", "off"),
        ("Referrer-Policy", "no-referrer"),
    ]
    .into_iter()
    .map(|(name, value)| (NSString::from_str(name), NSString::from_str(value)))
    .unzip();
    let names: Vec<&NSString> = names.iter().map(|n| &**n).collect();
    let headers = NSDictionary::from_retained_objects(&names, &values);
    let data = NSData::with_bytes(html);
    // SAFETY: `initWithURL:statusCode:HTTPVersion:headerFields:` is `NSHTTPURLResponse`'s own and
    // gives nothing only for an address it cannot use, which the `Option` holds; `view` is a
    // `WKWebView` (only `closed_view` makes what comes here), which takes the three objects.
    unsafe {
        let Some(class) = AnyClass::get(c"NSHTTPURLResponse") else {
            return;
        };
        let response: Allocated<NSObject> = msg_send![class, alloc];
        let response: Option<Retained<NSObject>> = msg_send![response, initWithURL: &*url,
            statusCode: 200isize, HTTPVersion: None::<&NSString>, headerFields: &*headers];
        let Some(response) = response else { return };
        let _: Option<Retained<AnyObject>> = msg_send![view, loadSimulatedRequest: &*request,
            response: &*response, responseData: &*data];
    }
}

/// Whether the view may go where `action` says: to the page it was given (`first`, once), to a
/// place in it, or to an empty frame.
fn may_go(action: &AnyObject, first: &Cell<bool>) -> bool {
    // SAFETY: WebKit hands its delegate a `WKNavigationAction`, whose request always is one and
    // whose target frame is none for a new window.
    let (request, frame) = unsafe {
        let request: Retained<NSURLRequest> = msg_send![action, request];
        let frame: Option<Retained<AnyObject>> = msg_send![action, targetFrame];
        (request, frame)
    };
    let url = (request.URL().and_then(|u| u.absoluteString())).map(|u| u.to_string());
    let (Some(url), Some(frame)) = (url, frame) else {
        return false;
    };
    // SAFETY: a `WKFrameInfo` says so of every frame.
    let whole: Bool = unsafe { msg_send![&frame, isMainFrame] };
    if !whole.as_bool() {
        return matches!(url.as_str(), "about:blank" | "about:srcdoc");
    }
    (url == ADDRESS && first.replace(false))
        || (url.strip_prefix(ADDRESS)).is_some_and(|rest| rest.starts_with('#'))
}

pub struct Showing {
    page: Seen,
    window: Retained<NSWindow>,
    view: RefCell<Option<Retained<NSView>>>,
    first: Cell<bool>,
    closed: Cell<bool>,
}

define_class!(
    // SAFETY: `NSObject` asks nothing of a subclass, and `Controller` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BatePageController"]
    #[ivars = Showing]
    struct Controller;

    // SAFETY: the protocol asks nothing more.
    unsafe impl NSObjectProtocol for Controller {}

    // SAFETY: the method has the signature of the protocol.
    unsafe impl NSWindowDelegate for Controller {
        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, _: &NSNotification) {
            self.ivars().closed.set(true);
            if let Some(view) = self.ivars().view.take() {
                end(&view);
            }
            // AppKit is still at work on the window, which this holds: let go after it.
            if let Some(open) = OPEN.take() {
                let _ = Retained::autorelease_ptr(open);
            }
        }
    }

    // SAFETY: the methods have the signatures of the protocol.
    unsafe impl NSToolbarDelegate for Controller {
        #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
        fn item(&self, _: &NSToolbar, name: &NSString, _: bool) -> Option<Retained<NSToolbarItem>> {
            self.button(name)
        }

        #[unsafe(method_id(toolbarDefaultItemIdentifiers:))]
        fn there(&self, _: &NSToolbar) -> Retained<NSArray<NSString>> {
            names()
        }

        #[unsafe(method_id(toolbarAllowedItemIdentifiers:))]
        fn allowed(&self, _: &NSToolbar) -> Retained<NSArray<NSString>> {
            names()
        }
    }

    // What the buttons and WebKit's `WKNavigationDelegate` send.
    impl Controller {
        #[unsafe(method(loadAgain:))]
        fn load_again(&self, _: Option<&AnyObject>) {
            self.fill();
        }

        #[unsafe(method(seeSource:))]
        fn see_source(&self, _: Option<&AnyObject>) {
            (self.ivars().page.source)();
        }

        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(&self, _: &AnyObject, action: &AnyObject, decide: &DynBlock<dyn Fn(isize)>) {
            decide.call((isize::from(may_go(action, &self.ivars().first)),));
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn stopped(&self, _: &AnyObject) {
            self.say("The page stopped working.");
        }
    }
);

impl Controller {
    fn button(&self, name: &NSString) -> Option<Retained<NSToolbarItem>> {
        let name_of = name.to_string();
        let (_, sign, says, sends) = buttons().into_iter().find(|b| b.0 == name_of)?;
        let item = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(self.mtm()), name);
        let says = NSString::from_str(says);
        item.setLabel(&says);
        item.setToolTip(Some(&says));
        item.setBordered(true);
        item.setImage(
            NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(sign),
                Some(&says),
            )
            .as_deref(),
        );
        // SAFETY: the target is this object, which has the method, with one object as its
        // argument, and outlives the window the item is in.
        unsafe {
            item.setTarget(Some(self));
            item.setAction(Some(sends));
        }
        Some(item)
    }

    fn say(&self, text: &str) {
        self.ivars().window.setSubtitle(&NSString::from_str(text));
    }

    /// Shows the page as it is now, in a new web view: one that hangs is not waited for.
    fn fill(&self) {
        let this = self.retain();
        with_rules(self.mtm(), move |rules| this.put(rules));
    }

    fn put(&self, rules: Result<&AnyObject, String>) {
        let own = self.ivars();
        if own.closed.get() {
            return;
        }
        if let Some(old) = own.view.take() {
            end(&old);
        }
        let size = own.window.contentLayoutRect().size;
        let view = rules.and_then(|rules| {
            let html = (own.page.read)()?;
            let view = closed_view(self.mtm(), rules, size, true, self)?;
            own.first.set(true);
            load(&view, &html);
            Ok(view)
        });
        match view {
            Ok(view) => {
                self.say("");
                own.window.setContentView(Some(&view));
                own.window.makeFirstResponder(Some(&view));
                own.view.replace(Some(view));
            }
            Err(why) => {
                self.say(&why);
                own.window.setContentView(Some(&NSView::new(self.mtm())));
            }
        }
    }
}

/// The buttons of the window's toolbar: a name, a sign, what it says, and what it sends.
fn buttons() -> [(&'static str, &'static str, &'static str, Sel); 2] {
    let code = "chevron.left.forwardslash.chevron.right";
    [
        ("source", code, "Source", sel!(seeSource:)),
        ("again", "arrow.clockwise", "Load again", sel!(loadAgain:)),
    ]
}

fn names() -> Retained<NSArray<NSString>> {
    NSArray::from_retained_slice(&buttons().map(|(name, ..)| NSString::from_str(name)))
}

/// Opens the window with `page`, in the place of the one that is open.
pub fn show(page: Seen) {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let was = OPEN.take();
    let frame = was.as_ref().map(|c| c.ivars().window.frame());
    if let Some(was) = &was {
        was.ivars().window.close();
    }
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    // SAFETY: a plain window; it is let go by its last holder and not when it is closed (below).
    let window = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(main),
            NSRect::new(NSPoint::new(0.0, 0.0), SIZE),
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    };
    window.setTitle(&NSString::from_str(&page.title));
    if let Some(dark) = page.dark {
        // SAFETY: two names AppKit sets when it is loaded and never changes.
        let name = unsafe {
            match dark {
                true => NSAppearanceNameDarkAqua,
                false => NSAppearanceNameAqua,
            }
        };
        window.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    }
    window.setContentMinSize(NSSize::new(320.0, 240.0));
    match frame {
        Some(frame) => window.setFrame_display(frame, false),
        None => window.center(),
    }
    let this = Controller::alloc(main).set_ivars(Showing {
        page,
        window: window.clone(),
        view: RefCell::new(None),
        first: Cell::new(false),
        closed: Cell::new(false),
    });
    // SAFETY: `this` was allocated just above with its ivars set, and `NSObject`'s `init` takes no
    // argument and returns the object it is sent to.
    let this: Retained<Controller> = unsafe { msg_send![super(this), init] };
    window.setDelegate(Some(ProtocolObject::from_ref(&*this)));
    let bar = NSToolbar::initWithIdentifier(NSToolbar::alloc(main), &NSString::from_str("page"));
    bar.setDelegate(Some(ProtocolObject::from_ref(&*this)));
    bar.setDisplayMode(NSToolbarDisplayMode::IconOnly);
    bar.setAllowsUserCustomization(false);
    window.setToolbar(Some(&bar));
    window.setToolbarStyle(NSWindowToolbarStyle::Unified);
    this.fill();
    OPEN.replace(Some(this));
    window.makeKeyAndOrderFront(None);
}

pub struct Painting {
    view: RefCell<Option<Retained<NSView>>>,
    done: RefCell<Option<Done>>,
    first: Cell<bool>,
}

define_class!(
    // SAFETY: `NSObject` asks nothing of a subclass, and `Painter` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BatePagePainter"]
    #[ivars = Painting]
    struct Painter;

    // SAFETY: the protocol asks nothing more.
    unsafe impl NSObjectProtocol for Painter {}

    // What WebKit's `WKNavigationDelegate` and the clock send.
    impl Painter {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(&self, _: &AnyObject, action: &AnyObject, decide: &DynBlock<dyn Fn(isize)>) {
            decide.call((isize::from(may_go(action, &self.ivars().first)),));
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn loaded(&self, view: &NSView, _: Option<&AnyObject>) {
            self.measure(view);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn stopped(&self, _: &AnyObject) {
            self.finish(Err("It could not be drawn.".to_owned()));
        }

        #[unsafe(method(tooLong))]
        fn too_long(&self) {
            self.finish(Err("It took too long to draw.".to_owned()));
        }
    }
);

impl Painter {
    fn finish(&self, drawn: Drawn) {
        // SAFETY: takes back the message `draw_svg` left with the clock, which would else hold
        // this object until then.
        unsafe {
            let class = NSObject::class();
            let _: () = msg_send![class, cancelPreviousPerformRequestsWithTarget: self];
        }
        // First: what ends with the view may answer too, and only the first answer counts.
        let done = self.ivars().done.take();
        if let Some(view) = self.ivars().view.take() {
            end(&view);
        }
        DRAW.with_borrow_mut(|d| d.retain(|p| !std::ptr::eq(&**p, self)));
        if let Some(done) = done {
            done(drawn);
        }
    }

    /// The view takes the picture's own shape, and is then drawn.
    fn measure(&self, view: &NSView) {
        let this = self.retain();
        let sized = RcBlock::new(move |said: *mut AnyObject, _: *mut NSError| {
            // SAFETY: what a script gives is none or an object WebKit keeps during the call.
            let said = unsafe { said.as_ref() };
            let said = said.and_then(|s| s.downcast_ref::<NSString>());
            let said = said.map(ToString::to_string).unwrap_or_default();
            let sides: Vec<f64> = said.split('x').filter_map(|n| n.parse().ok()).collect();
            match sides[..] {
                [w, h] if w >= 1.0 && h >= 1.0 => this.draw(w, h),
                _ => this.finish(Err("It is not a picture that can be drawn.".to_owned())),
            }
        });
        // As it is laid out: an older WebKit gives one without a size of its own that of the page.
        let ask = NSString::from_str(
            "(i => { const r = i.getBoundingClientRect(); \
             return i.naturalWidth ? r.width + 'x' + r.height : ''; })(document.images[0])",
        );
        // SAFETY: `view` is the `WKWebView` that called its delegate; the block takes what the
        // method's handler is given, an object and an error, either of which may be none.
        unsafe {
            let _: () = msg_send![view, evaluateJavaScript: &*ask, completionHandler: &*sized];
        }
    }

    fn draw(&self, w: f64, h: f64) {
        let by = DRAWN / w.max(h);
        let size = NSSize::new((w * by).max(1.0).round(), (h * by).max(1.0).round());
        let Some(view) = self.ivars().view.borrow().clone() else {
            return;
        };
        view.setFrameSize(size);
        let this = self.retain();
        let taken = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
            // SAFETY: none, or an image WebKit keeps during the call.
            let png = unsafe { image.as_ref() }.and_then(png);
            this.finish(png.ok_or_else(|| "It could not be drawn.".to_owned()));
        });
        // SAFETY: `view` is the `WKWebView` made for this; no configuration is a whole picture of
        // what is in view, and the block takes what the handler is given, either may be none.
        unsafe {
            let _: () = msg_send![&view, takeSnapshotWithConfiguration: None::<&AnyObject>,
                completionHandler: &*taken];
        }
    }
}

fn png(image: &NSImage) -> Option<Vec<u8>> {
    let tiff = image.TIFFRepresentation()?;
    let bits = NSBitmapImageRep::imageRepWithData(&tiff)?;
    // SAFETY: a PNG has no property it needs.
    let png = unsafe {
        bits.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    };
    png.map(|data| data.to_vec())
}

/// Draws `svg` as a picture, in which no script runs, and gives it to `done` on this thread.
pub fn draw_svg(svg: &[u8], done: impl FnOnce(Drawn) + 'static) {
    let Some(main) = MainThreadMarker::new() else {
        return done(Err("It could not be drawn.".to_owned()));
    };
    let this = Painter::alloc(main).set_ivars(Painting {
        view: RefCell::new(None),
        done: RefCell::new(Some(Box::new(done))),
        first: Cell::new(true),
    });
    // SAFETY: as for the controller: allocated with its ivars set, and `init` takes nothing.
    let this: Retained<Painter> = unsafe { msg_send![super(this), init] };
    // SAFETY: `tooLong` is a method of this class without an argument; the clock holds the object
    // until it was sent or `finish` took it back.
    unsafe {
        let _: () = msg_send![&this, performSelector: sel!(tooLong),
            withObject: None::<&AnyObject>, afterDelay: DRAWING];
    }
    DRAW.with_borrow_mut(|d| d.push(this.clone()));
    let page = format!(
        "<!doctype html><style>*{{margin:0;overflow:hidden}}img{{display:block;width:100vw}}\
         </style><img src=\"data:image/svg+xml;base64,{}\">",
        base64(svg)
    );
    with_rules(main, move |rules| {
        // It was given up meanwhile.
        if this.ivars().done.borrow().is_none() {
            return;
        }
        let size = NSSize::new(DRAWN, DRAWN);
        match rules.and_then(|rules| closed_view(main, rules, size, false, &this)) {
            Ok(view) => {
                load(&view, page.as_bytes());
                this.ivars().view.replace(Some(view));
            }
            Err(why) => this.finish(Err(why)),
        }
    });
}

fn base64(bytes: &[u8]) -> String {
    use objc2_foundation::NSDataBase64EncodingOptions;
    NSData::with_bytes(bytes)
        .base64EncodedStringWithOptions(NSDataBase64EncodingOptions::empty())
        .to_string()
}

/// For a test: what `script` gives in the page that is open, and the process the page works in:
/// -1 while there is no view.
#[doc(hidden)]
pub fn ask_open_page(script: &str) -> (Rc<RefCell<Option<String>>>, c_int) {
    let said = Rc::new(RefCell::new(None));
    let view = OPEN.with_borrow(|o| o.as_ref().and_then(|c| c.ivars().view.borrow().clone()));
    let Some(view) = view else {
        return (said, -1);
    };
    let to = Rc::clone(&said);
    let told = RcBlock::new(move |answer: *mut AnyObject, _: *mut NSError| {
        // SAFETY: none, or an object WebKit keeps during the call.
        let answer = unsafe { answer.as_ref() }.and_then(|s| s.downcast_ref::<NSString>());
        *to.borrow_mut() = answer.map(ToString::to_string);
    });
    // SAFETY: `view` is a `WKWebView`; the private one gives a `pid_t` and is there wherever
    // `closed_view` made a view.
    unsafe {
        let _: () = msg_send![&view, evaluateJavaScript: &*NSString::from_str(script),
            completionHandler: &*told];
        (said, msg_send![&view, _webProcessIdentifier])
    }
}

/// For a test: the open window is pressed or closed.
#[doc(hidden)]
pub fn open_window() -> Option<Retained<NSWindow>> {
    OPEN.with_borrow(|o| o.as_ref().map(|c| c.ivars().window.clone()))
}

/// For a test: the page is loaded again, as its button does.
#[doc(hidden)]
pub fn load_again() {
    let open = OPEN.with_borrow(|o| o.clone());
    if let Some(open) = open {
        open.fill();
    }
}
