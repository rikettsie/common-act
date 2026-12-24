//! The login pages: asking for a link.

use std::time::Duration;

use askama::Template;
use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Redirect;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use crate::app::AppState;
use crate::auth::login_link::LOGIN_LINK_PATH;
use crate::auth::rate_limit::client_ip;
use crate::auth::session::{
    cleared_session_cookie, close_session, open_session, session_cookie, with_cookie,
};
use crate::domain::ids::UserId;
use crate::error::AppError;
use crate::jobs::job::{Job, LoginLinkEmail, enqueue_job};
use crate::layout::{Layout, Section};
use crate::routing::CurrentCommunity;
use crate::security::token::SecretToken;
use crate::settings::identity::welcome_paragraphs;

/// Login emails allowed per address, per community and per [`LOGIN_WINDOW`].
pub const MAX_LINKS_PER_ADDRESS: i64 = 5;
/// Login form submissions allowed per IP address and per [`LOGIN_WINDOW`].
pub const MAX_REQUESTS_PER_IP: u32 = 100;
/// The window both limits are counted over.
pub const LOGIN_WINDOW: Duration = Duration::from_secs(15 * 60);

/// Routes of the login pages.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/login", get(login_form).post(request_link))
        .route("/login/link/{token}", get(confirm_page).post(confirm_link))
        .route("/logout", post(logout))
}

#[derive(Template)]
#[template(path = "login/request.html")]
struct RequestPage<'a> {
    layout: Layout,
    community_name: &'a str,
    /// The CS's welcome text, as paragraphs.
    welcome: Vec<String>,
    email: &'a str,
    error: Option<&'a str>,
}

#[derive(Template)]
#[template(path = "login/sent.html")]
struct SentPage<'a> {
    layout: Layout,
    community_name: &'a str,
}

fn page(template: &impl Template) -> Result<Response, AppError> {
    Ok(Html(template.render().map_err(AppError::internal)?).into_response())
}

async fn login_form(
    State(state): State<AppState>,
    community: CurrentCommunity,
) -> Result<Response, AppError> {
    page(&RequestPage {
        community_name: &community.name,
        welcome: welcome_paragraphs(&state.db, community.id)
            .await
            .map_err(AppError::internal)?,

        layout: Layout::visitor(&community, Section::Login),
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
            welcome: welcome_paragraphs(&state.db, community.id)
                .await
                .map_err(AppError::internal)?,

            layout: Layout::visitor(&community, Section::Login),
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

        layout: Layout::visitor(&community, Section::Login),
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

#[derive(Template)]
#[template(path = "login/confirm.html")]
struct ConfirmPage<'a> {
    layout: Layout,
    community_name: &'a str,
    action: &'a str,
}

#[derive(Template)]
#[template(path = "login/invalid.html")]
struct InvalidLinkPage<'a> {
    layout: Layout,
    community_name: &'a str,
}

/// The page an emailed link opens. It does not use the token: mail
/// scanners open links, and must not sign anyone in.
async fn confirm_page(
    community: CurrentCommunity,
    Path(token): Path<String>,
) -> Result<Response, AppError> {
    if SecretToken::parse(&token).is_none() {
        return page(&InvalidLinkPage {
            community_name: &community.name,

            layout: Layout::visitor(&community, Section::Login),
        });
    }
    page(&ConfirmPage {
        community_name: &community.name,

        layout: Layout::visitor(&community, Section::Login),
        action: &format!("{LOGIN_LINK_PATH}{token}"),
    })
}

/// Uses the login token and opens a session. The token row is locked, so
/// two simultaneous clicks cannot both succeed.
async fn confirm_link(
    State(state): State<AppState>,
    community: CurrentCommunity,
    Path(token): Path<String>,
) -> Result<Response, AppError> {
    let invalid = || {
        page(&InvalidLinkPage {
            community_name: &community.name,

            layout: Layout::visitor(&community, Section::Login),
        })
    };
    let Some(token) = SecretToken::parse(&token) else {
        return invalid();
    };
    let hash = token.hash();
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let user = sqlx::query_scalar!(
        r#"select t.user_id as "user_id: UserId" from tokens t
           join memberships m on m.user_id = t.user_id and m.community_id = t.community_id
           where t.token_hash = $1 and t.purpose = 'login' and t.community_id = $2
             and t.used_at is null and t.revoked_at is null and t.expires_at > now()
             and m.status = 'active'
           for update of t"#,
        hash.as_bytes(),
        community.id as _
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let Some(user) = user else {
        return invalid();
    };
    sqlx::query!(
        "update tokens set used_at = now() where token_hash = $1",
        hash.as_bytes()
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let session = open_session(&mut tx, user, community.id).await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("member signed in");
    Ok(with_cookie(
        Redirect::to("/").into_response(),
        session_cookie(&session),
    ))
}

async fn logout(
    State(state): State<AppState>,
    community: CurrentCommunity,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    close_session(&mut conn, &headers, community.id).await?;
    Ok(with_cookie(
        Redirect::to("/").into_response(),
        cleared_session_cookie(),
    ))
}
