//! The building's structure: lots, their general tantièmes and who owns
//! them over time. Managed by the CS.

use axum::Router;
use axum::routing::get;

use crate::app::AppState;

pub(crate) mod list;
pub mod weight;

/// The CS's lot management pages.
pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/lots", get(list::lots_page))
}
