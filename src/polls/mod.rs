//! Polls (`decisions.md`, « Polls »): a yes / no / abstain vote on a
//! proposal, weighted by general tantièmes. This module opens and
//! configures a poll (0025); voting, closing and certifying come later.

use axum::Router;
use axum::routing::{get, post};

use crate::app::AppState;

pub(crate) mod certify;
pub(crate) mod close;
pub(crate) mod config;
pub(crate) mod email_vote;
pub(crate) mod notify;
pub(crate) mod results;
pub(crate) mod view;
pub(crate) mod vote;

/// The poll routes.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/subjects/{subject_id}/poll/new",
            get(config::new_poll_form),
        )
        .route("/subjects/{subject_id}/poll", post(config::open_poll))
        .route("/subjects/{subject_id}/poll/vote", post(vote::cast_vote))
        .route(
            "/subjects/{subject_id}/poll/certification",
            post(certify::decide_certification),
        )
        .route(
            "/vote/{token}",
            get(email_vote::vote_link_page).post(email_vote::vote_from_link),
        )
        .route(
            "/subjects/{subject_id}/poll/edit",
            get(config::edit_poll_form).post(config::edit_poll),
        )
}
