//! HTTP routes.

use askama::Template;
use axum::Extension;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware::{from_fn, from_fn_with_state};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use sqlx::PgPool;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::auth::login::{LOGIN_WINDOW, MAX_REQUESTS_PER_IP};
use crate::auth::origin::reject_cross_origin;
use crate::auth::rate_limit::IpRateLimiter;
use crate::auth::session::CurrentUser;
use crate::config::BaseDomain;
use crate::domain::ids::CommunityId;
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::links::Links;
use crate::routing::{CurrentCommunity, HostTarget, refuse_changes_when_paused, route_by_host};
use crate::security::headers::security_headers;
use crate::settings::identity::paragraphs;
use crate::storage::DiskStorage;
use crate::telemetry::request_trace_layer;

/// Version of the running application, as shown by `/health` and in page footers.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Shared state available to every request handler.
#[derive(Clone)]
pub struct AppState {
    /// Database connection pool.
    pub db: PgPool,
    /// Domain under which communities are served.
    pub base_domain: BaseDomain,
    /// Guards the login form against automated abuse.
    pub login_limiter: Arc<IpRateLimiter>,
    /// Where attachment files are kept.
    pub storage: Arc<DiskStorage>,
    /// Absolute links to community pages, as shown to copy.
    pub links: Links,
}

impl AppState {
    /// The state of a running application.
    pub fn new(db: PgPool, base_domain: BaseDomain) -> Self {
        Self {
            db,
            login_limiter: Arc::new(IpRateLimiter::new(MAX_REQUESTS_PER_IP, LOGIN_WINDOW)),
            storage: Arc::new(DiskStorage::new(
                std::env::temp_dir().join("common-act-attachments"),
            )),
            links: Links::https(base_domain.clone()),
            base_domain,
        }
    }

    /// The same state, keeping attachments in `storage`; without it they
    /// go to a temporary directory, as tests need.
    pub fn with_storage(mut self, storage: DiskStorage) -> Self {
        self.storage = Arc::new(storage);
        self
    }

    /// The same state, building absolute links with `links`; without it
    /// they are production's (HTTPS, no port).
    pub fn with_links(mut self, links: Links) -> Self {
        self.links = links;
        self
    }
}

/// Sets where this instance's source code is published, shown at the bottom
/// of every page; without it, nothing is shown. Only the first call counts.
pub fn set_source_code_url(url: Option<String>) {
    if let Some(url) = url {
        crate::layout::set_source_code_url(url);
    }
}

/// Builds the application's router with all routes and middleware.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(home))
        .route("/health", get(health))
        .route("/privacy", get(crate::privacy::privacy_page))
        .route("/legal", get(crate::platform::legal_page))
        .route("/static/{version}/{*path}", get(crate::assets::static_file))
        .merge(crate::auth::login::routes())
        .merge(crate::lots::routes())
        .merge(crate::invitations::routes())
        .merge(crate::household::routes())
        .merge(crate::cs::routes())
        .merge(crate::contacts::routes())
        .merge(crate::settings::routes())
        .merge(crate::history::routes())
        .merge(crate::subjects::routes())
        .merge(crate::decisions::routes())
        .merge(crate::gdpr::routes())
        .merge(crate::feedback::routes())
        .merge(crate::polls::routes())
        .fallback(not_found)
        .layer(from_fn_with_state(
            state.clone(),
            refuse_changes_when_paused,
        ))
        .layer(from_fn_with_state(state.clone(), route_by_host))
        .layer(from_fn(reject_cross_origin))
        .layer(from_fn(security_headers))
        .layer(request_trace_layer())
        .with_state(state)
}

async fn not_found() -> AppError {
    AppError::NotFound
}

#[derive(Template)]
#[template(path = "community_home.html")]
struct CommunityHomePage {
    layout: Layout,
    name: String,
    /// The welcome text set by the CS, as paragraphs.
    welcome: Vec<String>,
}

/// `/`: the platform's page on the bare domain, a community's home page on
/// its subdomain.
async fn home(
    State(state): State<AppState>,
    Extension(target): Extension<HostTarget>,
    user: Option<CurrentUser>,
) -> Result<Response, AppError> {
    let page = match target {
        HostTarget::BareDomain => return crate::platform::home_page(&state).await,
        HostTarget::Community(subdomain) => {
            let community = CurrentCommunity::resolve(&state, &subdomain).await?;
            let welcome = sqlx::query_scalar!(
                "select welcome_text from communities where id = $1",
                community.id as CommunityId
            )
            .fetch_one(&state.db)
            .await
            .map_err(AppError::internal)?;
            let layout =
                Layout::for_viewer(&state, &community, user.as_ref(), Section::Home).await?;
            CommunityHomePage {
                layout,
                name: community.name,
                welcome: welcome.as_deref().map(paragraphs).unwrap_or_default(),
            }
            .render()
        }
        HostTarget::Www | HostTarget::Unknown => return Err(AppError::NotFound),
    };
    Ok(Html(page.map_err(AppError::internal)?).into_response())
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
