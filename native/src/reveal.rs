//! Text that gets a person's yes, with every character they cannot see put in plain view.
//! Shared implementation lives in `proto::reveal`; the page's rule is `window/ui/src/reveal.ts`.

pub use proto::reveal::{Piece, has_hidden, mark_plain, mark_unseen, reveal};
