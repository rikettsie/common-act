//! HTTP routes.

use axum::Router;
use axum::routing::get;

use crate::telemetry::request_trace_layer;

/// Version of the running application, as shown by `/health` and in page footers.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Builds the application's router with all routes and middleware.
pub fn router() -> Router {
    Router::new()
        .route("/health", get(health))
        .layer(request_trace_layer())
}

async fn health() -> String {
    format!("ok {APP_VERSION}")
}
