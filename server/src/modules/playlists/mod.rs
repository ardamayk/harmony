//! Playlists.

mod handlers;
mod repository;
mod service;

pub use handlers::routes;
pub use repository::{PlaylistReference, playlists_with_track, remove_track_from_playlists};
