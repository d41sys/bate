//! The logic of Bate's native window that does not depend on the engine: the connection to the
//! service, the state a window shows, what a conversation's transcript shows, how times are said,
//! and how conversations are listed.

pub mod bridge;
pub mod chat;
pub mod conversations;
pub mod state;
pub mod times;
