//! "Ask Bate" in the Services menu of every app: the selected text, or the files chosen in Finder,
//! are handed to Quick Ask ([`quick_ask::handed`]). The menu item is declared in
//! `window/bundle/Info.plist` (`NSServices`); its `NSMessage` is the method [`Provider`] answers.
//! macOS starts Bate for a call when it is not open. No permission is asked for: the system hands
//! over what the person chose.

use crate::app::App;
use crate::quick_ask::{self, Handed};
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{AllocAnyThread, ClassType, DefinedClass, MainThreadMarker, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::{NSArray, NSObject, NSString, NSURL};

type Take = Box<dyn Fn(Handed)>;

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = Take]
    #[name = "BateServicesProvider"]
    pub struct Provider;

    impl Provider {
        #[unsafe(method(askBate:userData:error:))]
        fn ask_bate(
            &self,
            board: &NSPasteboard,
            _user_data: Option<&NSString>,
            _error: *mut *mut NSString,
        ) {
            let what = read(board);
            if what != Handed::default() {
                (self.ivars())(what);
            }
        }
    }
);

impl Provider {
    /// Gives `take` what each call brings.
    pub fn new(take: impl Fn(Handed) + 'static) -> Retained<Provider> {
        let this = Provider::alloc().set_ivars(Box::new(take));
        // SAFETY: the plain `init` of `NSObject`, the superclass.
        unsafe { msg_send![super(this), init] }
    }

    /// Whether the class has the method for the service whose `NSMessage` is `message`.
    pub fn answers(message: &str) -> bool {
        let Ok(name) = std::ffi::CString::new(format!("{message}:userData:error:")) else {
            return false;
        };
        Provider::class()
            .instance_method(Sel::register(&name))
            .is_some()
    }
}

/// The files on the pasteboard, else its text with one kind of line break.
fn read(board: &NSPasteboard) -> Handed {
    // SAFETY: `NSURL` can be read from a pasteboard, and no options are given.
    let found = unsafe {
        board.readObjectsForClasses_options(&NSArray::from_slice(&[NSURL::class()]), None)
    };
    let files: Vec<_> = (found.iter().flat_map(|urls| urls.iter()))
        .filter_map(|url| url.downcast::<NSURL>().ok())
        .filter(|url| url.isFileURL())
        // Finder may name a file by its number.
        .filter_map(|url| url.filePathURL()?.path())
        .map(|path| path.to_string().into())
        .collect();
    let text = if files.is_empty() {
        // SAFETY: a constant of AppKit.
        board.stringForType(unsafe { NSPasteboardTypeString })
    } else {
        None
    };
    let text = text.map_or_else(String::new, |text| {
        let text = text.to_string().replace("\r\n", "\n").replace('\r', "\n");
        if text.trim().is_empty() {
            return String::new();
        }
        text.trim_matches('\n').to_owned()
    });
    Handed {
        text,
        files,
        ..Handed::default()
    }
}

/// The application answers the service from now on, and the window's loop is given what comes.
pub fn install(app: &App) {
    let (Some(main), Some(proxy)) = (MainThreadMarker::new(), app.proxy().cloned()) else {
        return;
    };
    let provider = Provider::new(move |what| {
        proxy.send(move |app: &mut App, act| quick_ask::handed(app, act, what));
    });
    // SAFETY: the provider has the method that `NSServices` names, with the arguments AppKit calls
    // it with; the application keeps it.
    unsafe { NSApplication::sharedApplication(main).setServicesProvider(Some(&provider)) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::runtime::ProtocolObject;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// What the provider hands on when the system calls it with `board`, which is then let go.
    fn called(board: &NSPasteboard) -> Vec<Handed> {
        let got = Rc::new(RefCell::new(Vec::new()));
        let into = Rc::clone(&got);
        let provider = Provider::new(move |what| into.borrow_mut().push(what));
        let none: *mut *mut NSString = std::ptr::null_mut();
        // SAFETY: the method takes these arguments and gives nothing.
        unsafe {
            let _: () =
                msg_send![&*provider, askBate: board, userData: None::<&NSString>, error: none];
        }
        // SAFETY: the board is of this test alone, and is not read again.
        unsafe {
            let _: () = msg_send![board, releaseGlobally];
        }
        got.take()
    }

    #[test]
    fn text_comes_whole_and_files_come_as_paths() {
        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        let text = "\r\n    Late plums 🫐👩\u{200D}🌾\r\n  keep their shape.\rThey are firm.\n\nĐúng vậy. \n";
        // SAFETY: a constant of AppKit.
        let kind = unsafe { NSPasteboardTypeString };
        assert!(board.setString_forType(&NSString::from_str(text), kind));
        assert_eq!(
            called(&board),
            [Handed {
                text: "    Late plums 🫐👩\u{200D}🌾\n  keep their shape.\nThey are firm.\n\nĐúng vậy. "
                    .into(),
                ..Handed::default()
            }]
        );

        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        let paths = [
            "/tmp/bate made up/jam 🫐.txt",
            "/tmp/bate made up/plums.pdf",
        ];
        let urls: Vec<_> = paths
            .iter()
            .map(|path| {
                ProtocolObject::from_retained(NSURL::fileURLWithPath(&NSString::from_str(path)))
            })
            .collect();
        assert!(board.writeObjects(&NSArray::from_retained_slice(&urls)));
        assert_eq!(
            called(&board),
            [Handed {
                files: paths.iter().map(Into::into).collect(),
                ..Handed::default()
            }]
        );

        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        assert!(board.setString_forType(&NSString::from_str(" \n "), kind));
        assert_eq!(called(&board), []);

        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        assert_eq!(called(&board), []);
    }
}
