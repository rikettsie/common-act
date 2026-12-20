//! Subjects: what co-owners propose, discuss and decide (`decisions.md`,
//! « Subjects »). This module covers proposing a subject, seeing it, and
//! the start of its lifecycle: `pending` → `open` by one CS member, or
//! `withdrawn` by its author.

use axum::Router;
use axum::routing::get;

use crate::app::AppState;

pub(crate) mod view;

/// The subject routes.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/subjects", get(view::subject_list))
        .route("/subjects/{subject_id}", get(view::subject_page))
}
