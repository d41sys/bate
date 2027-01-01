//! A page a bot made is closed in, in the system's own web view. The program is the test: it runs
//! on the first thread, which the web view needs, and turns the thread's loop itself.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    // By hand, on a new macOS: it asks the local network for made-up names.
    if std::env::var_os("PAGE_VIEW_NAMES").is_some() {
        return mac::it_looks_up_no_name();
    }
    mac::it_reaches_nothing();
    mac::it_is_shown_as_it_is_now();
    mac::one_that_never_stops_makes_nobody_wait_and_ends_with_its_window();
    mac::an_svg_is_a_picture_with_no_script_and_no_address();
    println!("page_view: ok");
}

#[cfg(target_os = "macos")]
mod mac {
    use native::page_view;
    use native::pane::Seen;
    use objc2::rc::Retained;
    use objc2::runtime::Bool;
    use objc2::{MainThreadOnly, msg_send};
    use objc2_app_kit::{NSMenu, NSMenuItem, NSUserInterfaceItemIdentification, NSView};
    use objc2_foundation::{NSData, NSDate, NSRunLoop, NSString};
    use std::cell::{Cell, RefCell};
    use std::net::{TcpListener, UdpSocket};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    const PATIENCE: Duration = Duration::from_secs(30);

    /// Turns the loop once; gives how long that took beyond the time it was to take.
    fn turn() -> Duration {
        let began = Instant::now();
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
        began.elapsed()
    }

    fn until(what: &str, mut is: impl FnMut() -> bool) {
        let began = Instant::now();
        while !is() {
            assert!(began.elapsed() < PATIENCE, "waited for {what}");
            turn();
        }
    }

    fn ask(script: &str) -> String {
        let said = page_view::ask_open_page(script).0;
        until(script, || said.borrow().is_some());
        said.take().unwrap()
    }

    fn open(html: impl Fn() -> String + 'static) {
        page_view::show(Seen {
            title: "page.html".to_owned(),
            dark: None,
            read: Box::new(move || Ok(html().into_bytes())),
            source: Box::new(|| {}),
        });
        until("its view", || page_view::ask_open_page("1").1 >= 0);
    }

    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only asks whether the process is there.
        pid > 0 && unsafe { libc::kill(pid, 0) } == 0
    }

    /// Something on this Mac a page could reach, as the service's port for other devices is:
    /// how often anything came.
    fn neighbour() -> (u16, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let came = Arc::new(AtomicUsize::new(0));
        let udp = UdpSocket::bind(("127.0.0.1", port)).unwrap();
        let count = Arc::clone(&came);
        std::thread::spawn(move || {
            for _ in listener.incoming() {
                count.fetch_add(1, Ordering::SeqCst);
            }
        });
        let count = Arc::clone(&came);
        std::thread::spawn(move || {
            let mut b = [0; 64];
            while udp.recv(&mut b).is_ok() {
                count.fetch_add(1, Ordering::SeqCst);
            }
        });
        (port, came)
    }

    pub fn it_reaches_nothing() {
        let (port, came) = neighbour();
        let secret = std::env::temp_dir().join(format!("page-view-{}.txt", std::process::id()));
        std::fs::write(&secret, "the other file").unwrap();
        let page = include_str!("pages_made_up/hostile.html")
            .replace("PORT", &port.to_string())
            .replace("FILE", secret.to_str().unwrap());
        open(move || page.clone());
        until("the page's tries", || ask("String(window.done)") == "true");
        let said = ask("JSON.stringify(window.said)");
        // What it tries without waiting for an answer has had time to come.
        let began = Instant::now();
        while began.elapsed() < Duration::from_millis(500) {
            turn();
        }
        assert_eq!(came.load(Ordering::SeqCst), 0, "{said}");
        assert_eq!(said, "[]", "what the page could do");
        assert_eq!(
            ask("document.body.dataset.still"),
            "here",
            "it went nowhere"
        );
        std::fs::remove_file(secret).unwrap();
        webkit_does_nothing_for_it_by_itself(&page_view::open_window().unwrap());
        page_view::open_window().unwrap().close();
        assert!(page_view::open_window().is_none());
    }

    /// A name under `.local` is asked for aloud on the local network, where this listens.
    pub fn it_looks_up_no_name() {
        use std::net::{Ipv4Addr, SocketAddrV4, ToSocketAddrs};
        use std::os::fd::FromRawFd;
        let at = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 5353);
        // SAFETY: a new socket this owns, made to share its port with the system's own listener.
        let ear = unsafe {
            let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
            let yes: libc::c_int = 1;
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_REUSEPORT,
                (&raw const yes).cast(),
                4,
            );
            let mut addr: libc::sockaddr_in = std::mem::zeroed();
            addr.sin_family = libc::AF_INET as u8;
            addr.sin_port = at.port().to_be();
            assert_eq!(libc::bind(fd, (&raw const addr).cast(), 16), 0);
            UdpSocket::from_raw_fd(fd)
        };
        ear.join_multicast_v4(&Ipv4Addr::new(224, 0, 0, 251), &Ipv4Addr::UNSPECIFIED)
            .unwrap();
        ear.set_nonblocking(true).unwrap();
        let heard = |name: &str| {
            let mut all = [0; 9000];
            let mut found = false;
            while let Ok((n, _)) = ear.recv_from(&mut all) {
                found |= String::from_utf8_lossy(&all[..n]).contains(name);
            }
            found
        };
        let far = |n: u8| format!("http://batename{n}.local/");
        let links = |n: u8| {
            format!(
                "<meta http-equiv=x-dns-prefetch-control content=on>\
                 <link rel=dns-prefetch href={0}><link rel=preconnect href={0}>\
                 <a href={0}>a</a><img src={0}>",
                far(n)
            )
        };
        let page = format!(
            "{}<iframe srcdoc='{}'></iframe><script>const l = document.createElement('link');\
             l.rel = 'dns-prefetch'; l.href = '{}'; document.head.append(l);</script>",
            links(1),
            links(2),
            far(3)
        );
        open(move || page.clone());
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(5) {
            turn();
        }
        assert_eq!(ask("String(document.querySelectorAll('link').length)"), "3");
        assert!(!heard("batename"), "a name was looked up");
        // It does hear one that is.
        let _ = ("batename.local", 80).to_socket_addrs();
        assert!(heard("batename"), "nothing is heard here");
        println!("page_view: no name was looked up");
    }

    /// The preview of a link, and what its menu saves, would not ask the page's keeper.
    fn webkit_does_nothing_for_it_by_itself(window: &objc2_app_kit::NSWindow) {
        let view: Retained<NSView> = window.contentView().unwrap();
        // SAFETY: the window's content is the web view, and the menu method is `NSView`'s own.
        let (preview, left) = unsafe {
            let preview: Bool = msg_send![&view, allowsLinkPreview];
            let menu = NSMenu::new(window.mtm());
            for name in [
                "WKMenuItemIdentifierDownloadLinkedFile",
                "WKMenuItemIdentifierCopy",
                "WKMenuItemIdentifierSearchWeb",
            ] {
                let item = NSMenuItem::new(window.mtm());
                item.setIdentifier(Some(&NSString::from_str(name)));
                menu.addItem(&item);
            }
            let event = NSData::new();
            let _: () = msg_send![&view, willOpenMenu: &*menu, withEvent: &*event];
            (preview, menu.itemArray())
        };
        assert!(!preview.as_bool());
        let left: Vec<_> = left.iter().map(|i| i.identifier().unwrap()).collect();
        assert_eq!(left, [NSString::from_str("WKMenuItemIdentifierCopy")]);
    }

    pub fn it_is_shown_as_it_is_now() {
        let n = Rc::new(Cell::new(1));
        let now = Rc::clone(&n);
        open(move || format!("<p id=n>{}</p><script>window.ran = 1</script>", now.get()));
        let shown = || ask("String(window.ran && document.getElementById('n').textContent)");
        until("the page", || shown() == "1");
        n.set(2);
        page_view::load_again();
        until("the page again", || shown() == "2");
        page_view::open_window().unwrap().close();
    }

    pub fn one_that_never_stops_makes_nobody_wait_and_ends_with_its_window() {
        open(|| "<p>on</p><script>for (;;) {}</script>".to_owned());
        let pid = || page_view::ask_open_page("1").1;
        until("its process", || alive(pid()));
        let window = page_view::open_window().unwrap();
        let mut slowest = Duration::ZERO;
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(1) {
            slowest = slowest.max(turn());
        }
        let timed = Instant::now();
        window.setContentSize(objc2_foundation::NSSize::new(500.0, 400.0));
        slowest = slowest.max(timed.elapsed()).max(turn());
        let first = pid();
        let timed = Instant::now();
        page_view::load_again();
        slowest = slowest.max(timed.elapsed()).max(turn());
        until("the first one's end", || !alive(first));
        until("its second process", || alive(pid()));
        let second = pid();
        let timed = Instant::now();
        window.close();
        slowest = slowest.max(timed.elapsed()).max(turn());
        until("the second one's end", || !alive(second));
        println!("the longest the window waited: {slowest:?}");
        assert!(slowest < Duration::from_secs(1), "waited {slowest:?}");
    }

    pub fn an_svg_is_a_picture_with_no_script_and_no_address() {
        let (port, came) = neighbour();
        let drawn = Rc::new(RefCell::new(None));
        let draw = |svg: &str| {
            let to = Rc::clone(&drawn);
            page_view::draw_svg(svg.as_bytes(), move |d| *to.borrow_mut() = Some(d));
            until("the picture", || drawn.borrow().is_some());
            drawn.take().unwrap()
        };
        let png = draw(&format!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 100 300'>\
             <script>document.documentElement.remove()</script>\
             <image href='http://127.0.0.1:{port}/a.png' width='9' height='9'/>\
             <rect width='100' height='300' fill='#f00'/><text x='9' y='50'>Pears</text></svg>"
        ))
        .unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        assert_eq!(3 * side(16), side(20), "its own shape");
        let data = NSData::with_bytes(&png);
        let bits = objc2_app_kit::NSBitmapImageRep::imageRepWithData(&data).unwrap();
        let red = bits.colorAtX_y(20, 20).unwrap();
        assert!(
            red.redComponent() > 0.8 && red.greenComponent() < 0.3,
            "{red:?}"
        );
        assert_eq!(came.load(Ordering::SeqCst), 0);
        let pears = std::str::from_utf8(native::projects_made_up::PEARS).unwrap();
        let png = draw(pears).unwrap();
        // The made-up world has its chart as it was drawn here.
        if let Some(to) = std::env::var_os("PAGE_VIEW_PNG") {
            std::fs::write(to, png).unwrap();
        }
        assert!(draw("<svg").is_err());
    }
}
