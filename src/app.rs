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

use crate::auth::cs_member::has_cs_mandate;
use crate::auth::login::{LOGIN_WINDOW, MAX_REQUESTS_PER_IP};
use crate::auth::origin::reject_cross_origin;
use crate::auth::rate_limit::IpRateLimiter;
use crate::auth::session::CurrentUser;
use crate::config::BaseDomain;
use crate::domain::enums::MembershipRole;
use crate::domain::ids::CommunityId;
use crate::error::AppError;
use crate::routing::{CurrentCommunity, HostTarget, route_by_host};
use crate::security::headers::security_headers;
use crate::settings::identity::paragraphs;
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
}

impl AppState {
    /// The state of a running application.
    pub fn new(db: PgPool, base_domain: BaseDomain) -> Self {
        Self {
            db,
            base_domain,
            login_limiter: Arc::new(IpRateLimiter::new(MAX_REQUESTS_PER_IP, LOGIN_WINDOW)),
        }
    }
}

/// Builds the application's router with all routes and middleware.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(home))
        .route("/health", get(health))
        .route("/privacy", get(crate::privacy::privacy_page))
        .route("/static/{version}/{*path}", get(crate::assets::static_file))
        .merge(crate::auth::login::routes())
        .merge(crate::lots::routes())
        .merge(crate::invitations::routes())
        .merge(crate::household::routes())
        .merge(crate::cs::routes())
        .merge(crate::settings::routes())
        .merge(crate::history::routes())
        .fallback(not_found)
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
#[template(path = "landing.html")]
struct LandingPage;

#[derive(Template)]
#[template(path = "community_home.html")]
struct CommunityHomePage {
    name: String,
    signed_in_as: Option<String>,
    /// Owners and co-members have a household page; the Syndic does not.
    has_household: bool,
    /// CS members get links to their pages.
    is_cs: bool,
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
        HostTarget::BareDomain => LandingPage.render(),
        HostTarget::Community(subdomain) => {
            let community = CurrentCommunity::resolve(&state, &subdomain).await?;
            let welcome = sqlx::query_scalar!(
                "select welcome_text from communities where id = $1",
                community.id as CommunityId
            )
            .fetch_one(&state.db)
            .await
            .map_err(AppError::internal)?;
            let is_cs = match &user {
                Some(user) => has_cs_mandate(&state.db, community.id, user.membership_id)
                    .await
                    .map_err(AppError::internal)?,
                None => false,
            };
            CommunityHomePage {
                name: community.name,
                is_cs,
                welcome: welcome.as_deref().map(paragraphs).unwrap_or_default(),
                has_household: user
                    .as_ref()
                    .is_some_and(|user| user.role != MembershipRole::Syndic),
                signed_in_as: user.map(|user| user.first_name),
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
