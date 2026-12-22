//! « Mon foyer »: a household is an owner and, at most, one co-member who
//! shares their vote. The owner manages the co-member; the co-member only
//! sees the household.

use axum::Router;
use axum::routing::{get, post};

use crate::app::AppState;

pub(crate) mod co_member;
pub mod email;
pub(crate) mod page;
pub(crate) mod phones;

/// The household routes.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/household", get(page::household_page))
        .route("/household/co-member", post(co_member::add_co_member))
        .route(
            "/household/co-member/remove",
            post(co_member::remove_household_co_member),
        )
        .route("/household/phones", post(phones::save_own_numbers))
        .route("/household/digest", post(page::save_digest))
}
