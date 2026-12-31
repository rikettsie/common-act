//! The community's settings, editable by every CS member (shared rights,
//! `decisions.md`): identity, the Syndic's firm and contacts. Every change
//! is recorded in the community's history.

use axum::Router;
use axum::routing::{get, post};

use crate::app::AppState;

pub(crate) mod contact_edit;
pub(crate) mod identity;
pub(crate) mod lots_visibility;
pub(crate) mod syndic;

/// The settings routes.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/settings", get(identity::settings_page))
        .route("/settings/identity", post(identity::save_identity))
        .route(
            "/settings/lots-visibility",
            post(lots_visibility::save_lots_visibility),
        )
        .route("/settings/syndic-contacts", post(syndic::add_contact))
        .route(
            "/settings/syndic-contacts/{membership_id}",
            post(contact_edit::update_contact),
        )
        .route(
            "/settings/syndic-contacts/{membership_id}/edit",
            get(contact_edit::edit_contact_form),
        )
        .route(
            "/settings/syndic-contacts/{membership_id}/remove",
            post(syndic::remove_contact),
        )
}
