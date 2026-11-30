//! Bate's native window: the connection to the service, the state a window shows, what a
//! conversation's transcript shows, how times are said and how conversations are listed, and,
//! with the `gui` feature, the drawing of all of it on weft.

pub mod attach;
pub mod attention;
pub mod bridge;
pub mod chat;
pub mod conversations;
pub mod models;
pub mod nav;
pub mod reveal;
pub mod state;
pub mod system;
pub mod times;
pub mod zone;

#[cfg(feature = "gui")]
pub mod activity;
#[cfg(feature = "gui")]
pub mod app;
#[cfg(feature = "gui")]
pub mod ask;
#[cfg(feature = "gui")]
pub mod controls;
#[cfg(feature = "gui")]
pub mod fixture;
#[cfg(feature = "gui")]
pub mod icons;
#[cfg(feature = "gui")]
pub mod lists;
#[cfg(feature = "gui")]
pub mod tokens;
#[cfg(feature = "gui")]
pub mod view;
#[cfg(feature = "gui")]
pub mod window;
