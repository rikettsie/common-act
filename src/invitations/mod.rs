//! Inviting owners: the CS sends invitations (email 01), owners accept or
//! decline from the emailed link, one reminder at most (`gdpr.md`).

use axum::Router;
use axum::routing::{get, post};

use crate::app::AppState;

pub(crate) mod answer;
pub mod email;
pub(crate) mod rejoin;
pub(crate) mod removal;
pub(crate) mod send;

/// The invitation routes.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/owners/invite", post(send::invite_all))
        .route(
            "/rejoin",
            get(rejoin::rejoin_form).post(rejoin::ask_to_rejoin),
        )
        .route("/owners/{membership_id}/invite", post(send::invite_owner))
        .route(
            "/owners/{membership_id}/phones",
            get(crate::household::phones::owner_phones_form)
                .post(crate::household::phones::save_owner_numbers),
        )
        .route(
            "/owners/{membership_id}/remove",
            post(removal::remove_owner),
        )
        .route(
            "/invitation/{token}",
            get(answer::join_page).post(answer::join),
        )
        .route(
            "/invitation/{token}/decline",
            get(answer::decline_page).post(answer::decline),
        )
}
