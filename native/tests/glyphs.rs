//! The same words are the same pixels, whatever other windows of this process drew before.
//!
//! Every picture drawn with no window goes through one renderer, which keeps drawn glyphs under
//! the number a font system gave their face. Two font systems number the faces in the order each
//! met them, so a second one would be handed the first one's glyphs of another weight.
#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use std::process::Command;

const OUT: &str = "BATE_GLYPHS_ALONE";

/// The picture of the sample conversation in a window of its own, `size` points.
fn chat(size: (f32, f32)) -> Option<Vec<u8>> {
    let service = Fixture::start(Data::sample());
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = runtime(app, size, 1.0, false);
    // The dot of a bot at work changes with the time, and the two pictures are not taken at the
    // same one: here it holds still.
    rt.set_reduced_motion(true);
    settle(&mut rt, |a| a.connected() && !a.state.bots.is_empty());
    rt.finish_rows();
    rt.update(|app, _| app.open("b1"));
    settle(&mut rt, |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b1") && a.state.idle()
    });
    rest(&mut rt);
    if std::env::var_os("WEFT_NO_GPU").is_some() {
        return None;
    }
    Some(rt.snapshot().expect("a picture").data)
}

#[test]
fn a_window_draws_the_same_words_after_another_window_as_alone() {
    let wide = (1280.0, 800.0);
    if let Some(out) = std::env::var_os(OUT) {
        // The second process of this test: nothing was drawn before.
        std::fs::write(out, chat(wide).expect("a picture")).expect("the picture is kept");
        return;
    }
    if std::env::var_os("WEFT_NO_GPU").is_some() {
        return;
    }
    let out = std::env::temp_dir().join(format!("bate-glyphs-{}.rgba", std::process::id()));
    let status = Command::new(std::env::current_exe().expect("this test"))
        .args([
            "--exact",
            "a_window_draws_the_same_words_after_another_window_as_alone",
        ])
        .env(OUT, &out)
        .status()
        .expect("the test runs itself");
    assert!(status.success(), "the picture drawn alone failed");
    let alone = std::fs::read(&out).expect("the picture drawn alone");
    drop(std::fs::remove_file(&out));

    // A narrow window meets the faces in another order: it has no sidebar.
    chat((620.0, 800.0)).expect("a picture");
    let after = chat(wide).expect("a picture");
    let differ = alone
        .chunks_exact(4)
        .zip(after.chunks_exact(4))
        // One step of 255 is the rounding of where a glyph lies in the atlas, not another shape.
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 1))
        .count();
    assert_eq!(differ, 0, "pixels that another window's text changed");
}
