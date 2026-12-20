//! Inviting owners: the CS sends invitations (email 01), owners accept or
//! decline from the emailed link, one reminder at most (`gdpr.md`).

use axum::Router;
use axum::routing::post;

use crate::app::AppState;

pub mod email;
pub(crate) mod send;

/// The invitation routes.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/owners/invite", post(send::invite_all))
        .route("/owners/{membership_id}/invite", post(send::invite_owner))
}
