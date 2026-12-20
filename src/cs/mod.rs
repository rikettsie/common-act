//! The conseil syndical's composition. The app never elects anyone: CS
//! members record what each general assembly designated (law of 1965,
//! art. 25 c), and departures during the year.

use axum::Router;
use axum::routing::{get, post};

use crate::app::AppState;

pub(crate) mod assembly;
pub(crate) mod page;

/// The CS routes.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/cs", get(page::cs_page))
        .route("/cs/assembly", post(assembly::record_assembly))
}
