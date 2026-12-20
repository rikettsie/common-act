//! HTTP routes.

use axum::Router;
use axum::routing::get;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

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

/// Serves `router` on `listener` until `shutdown` is cancelled, then lets
/// in-flight requests finish before returning.
///
/// # Errors
///
/// Returns an error if the server fails while accepting connections.
pub async fn serve(
    listener: TcpListener,
    router: Router,
    shutdown: CancellationToken,
) -> std::io::Result<()> {
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown.cancelled_owned())
        .await
}
