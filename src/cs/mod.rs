//! The conseil syndical's composition. The app never elects anyone: CS
//! members record what each general assembly designated (law of 1965,
//! art. 25 c), and departures during the year.

use axum::Router;
use axum::routing::get;

use crate::app::AppState;

pub(crate) mod assembly;
pub(crate) mod end;
pub(crate) mod motions;
pub(crate) mod page;

/// The CS routes.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/cs", get(page::cs_page))
        .route(
            "/cs/assembly",
            get(assembly::assembly_page).post(assembly::record_assembly),
        )
        .route(
            "/cs/mandates/{membership_id}/end",
            get(end::end_mandate_page).post(end::end_mandate),
        )
}
