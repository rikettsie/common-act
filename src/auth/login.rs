//! The login pages: asking for a link.

use std::time::Duration;

use askama::Template;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{Html, IntoResponse, Response};
use axum::{Form, Router, routing::get};
use serde::Deserialize;

use crate::app::AppState;
use crate::auth::rate_limit::client_ip;
use crate::domain::ids::UserId;
use crate::error::AppError;
use crate::jobs::job::{Job, LoginLinkEmail, enqueue_job};
use crate::routing::CurrentCommunity;

/// Login emails allowed per address, per community and per [`LOGIN_WINDOW`].
pub const MAX_LINKS_PER_ADDRESS: i64 = 5;
/// Login form submissions allowed per IP address and per [`LOGIN_WINDOW`].
pub const MAX_REQUESTS_PER_IP: u32 = 100;
/// The window both limits are counted over.
pub const LOGIN_WINDOW: Duration = Duration::from_secs(15 * 60);

/// Routes of the login pages.
pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/login", get(login_form).post(request_link))
}

#[derive(Template)]
#[template(path = "login/request.html")]
struct RequestPage<'a> {
    community_name: &'a str,
    email: &'a str,
    error: Option<&'a str>,
}

#[derive(Template)]
#[template(path = "login/sent.html")]
struct SentPage<'a> {
    community_name: &'a str,
}

fn page(template: &impl Template) -> Result<Response, AppError> {
    Ok(Html(template.render().map_err(AppError::internal)?).into_response())
}

async fn login_form(community: CurrentCommunity) -> Result<Response, AppError> {
    page(&RequestPage {
        community_name: &community.name,
        email: "",
        error: None,
    })
}

#[derive(Debug, Deserialize)]
struct LoginRequest {
    email: String,
}

/// Always answers the same page whether the address is known or not; the
/// link is only queued for an active member, within the limits.
async fn request_link(
    State(state): State<AppState>,
    community: CurrentCommunity,
    headers: HeaderMap,
    Form(form): Form<LoginRequest>,
) -> Result<Response, AppError> {
    let email = form.email.trim();
    if email.parse::<lettre::Address>().is_err() {
        return page(&RequestPage {
            community_name: &community.name,
            email,
            error: Some("Cette adresse e-mail n'est pas valide."),
        });
    }
    if state.login_limiter.allow(client_ip(&headers)) {
        queue_link_if_member(&state, &community, email).await?;
    } else {
        tracing::warn!("login form: per-IP limit reached");
    }
    page(&SentPage {
        community_name: &community.name,
    })
}

async fn queue_link_if_member(
    state: &AppState,
    community: &CurrentCommunity,
    email: &str,
) -> Result<(), AppError> {
    let member = sqlx::query_scalar!(
        r#"select u.id as "id: UserId" from users u
           join memberships m on m.user_id = u.id
           where u.email = $1::text::citext and m.community_id = $2 and m.status = 'active'"#,
        email,
        community.id as _
    )
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::internal)?;
    let Some(user_id) = member else {
        return Ok(());
    };

    let recent_links = sqlx::query_scalar!(
        r#"select count(*) as "count!" from jobs
           where kind = 'email.login_link'
             and payload->>'user_id' = $1 and payload->>'community_id' = $2
             and created_at > now() - make_interval(secs => $3)"#,
        user_id.to_string(),
        community.id.to_string(),
        LOGIN_WINDOW.as_secs_f64()
    )
    .fetch_one(&state.db)
    .await
    .map_err(AppError::internal)?;
    if recent_links >= MAX_LINKS_PER_ADDRESS {
        tracing::warn!("login form: per-address limit reached");
        return Ok(());
    }

    let job = Job::LoginLinkEmail(LoginLinkEmail {
        user_id,
        community_id: community.id,
    });
    enqueue_job(&state.db, &job, None)
        .await
        .map_err(AppError::internal)?;
    Ok(())
}
