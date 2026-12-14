//! HTTP routes.

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use sqlx::PgPool;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::telemetry::request_trace_layer;

/// Version of the running application, as shown by `/health` and in page footers.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Shared state available to every request handler.
#[derive(Clone)]
pub struct AppState {
    /// Database connection pool.
    pub db: PgPool,
}

/// Builds the application's router with all routes and middleware.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .layer(request_trace_layer())
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> (StatusCode, String) {
    match crate::database::ping(&state.db).await {
        Ok(()) => (StatusCode::OK, format!("ok {APP_VERSION}")),
        Err(error) => {
            tracing::error!(%error, "health check: database unreachable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "database unavailable".to_owned(),
            )
        }
    }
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
