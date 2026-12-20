//! The building's structure: lots, their general tantièmes and who owns
//! them over time. Managed by the CS.

use axum::Router;
use axum::routing::get;

use crate::app::AppState;

pub(crate) mod csv_file;
pub(crate) mod import;
pub(crate) mod list;
pub mod weight;

/// The CS's lot management pages.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/lots", get(list::lots_page))
        .route(
            "/lots/import",
            get(import::import_form).post(import::preview),
        )
        .route("/lots/import/template.csv", get(import::template_file))
        .route("/lots/import/confirm", axum::routing::post(import::confirm))
}
