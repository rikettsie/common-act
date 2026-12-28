//! The building's structure: lots, their general tantièmes and who owns
//! them over time. Managed by the CS.

use axum::Router;
use axum::routing::{get, post};

use crate::app::AppState;

pub(crate) mod csv_file;
pub(crate) mod edit;
pub(crate) mod fields;
pub(crate) mod import;
pub(crate) mod list;
pub mod notify;
pub(crate) mod owner;
pub mod owner_details;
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
        .route("/lots/import/confirm", post(import::confirm))
        .route("/lots/new", get(edit::new_lot_form).post(edit::create_lot))
        .route(
            "/lots/{lot_id}/tantiemes",
            get(edit::tantiemes_form).post(edit::change_tantiemes),
        )
        .route(
            "/lots/{lot_id}/owner",
            get(owner::owner_form).post(owner::change_owner),
        )
        .route(
            "/owners/{membership_id}/edit",
            get(owner_details::edit_form).post(owner_details::save),
        )
}
