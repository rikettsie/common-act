//! Sessions: a random token in the `ca_session` cookie, its hash in
//! `sessions`. A session belongs to one community (its subdomain) and ends
//! after 30 days of inactivity, or 90 days after sign-in.

use axum::extract::{FromRequestParts, OptionalFromRequestParts};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Redirect, Response};
use sqlx::PgConnection;

use crate::app::AppState;
use crate::domain::enums::MembershipRole;
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::error::AppError;
use crate::routing::CurrentCommunity;
use crate::security::token::SecretToken;

/// Name of the session cookie.
pub const SESSION_COOKIE: &str = "ca_session";
/// A session unused for this long has expired (30 days).
pub const INACTIVITY_LIMIT_SECONDS: i64 = 30 * 24 * 3600;
/// A session older than this has expired, however active (90 days).
pub const ABSOLUTE_LIMIT_SECONDS: i64 = 90 * 24 * 3600;
/// `last_seen_at` is refreshed at most this often, to avoid a write per request.
const TOUCH_INTERVAL_SECONDS: i64 = 60;

/// The signed-in member making the request, in the current community.
#[derive(Debug, Clone)]
pub struct CurrentUser {
    /// Their account.
    pub user_id: UserId,
    /// Their membership in the current community.
    pub membership_id: MembershipId,
    /// Their role in it.
    pub role: MembershipRole,
    /// Their first name, to greet them.
    pub first_name: String,
}

/// Opens a session for `user` in `community` and returns its token, to put
/// in the cookie.
///
/// # Errors
///
/// Returns the database error, or an error if no random token can be drawn.
pub(crate) async fn open_session(
    conn: &mut PgConnection,
    user: UserId,
    community: CommunityId,
) -> Result<SecretToken, AppError> {
    let token = SecretToken::generate().map_err(AppError::internal)?;
    let hash = token.hash();
    sqlx::query!(
        "insert into sessions (id_hash, user_id, community_id) values ($1, $2, $3)",
        hash.as_bytes(),
        user as UserId,
        community as CommunityId
    )
    .execute(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(token)
}

/// The `Set-Cookie` value carrying a new session. No `Domain` attribute: the
/// cookie is bound to the exact subdomain that set it.
pub(crate) fn session_cookie(token: &SecretToken) -> HeaderValue {
    let value = format!(
        "{SESSION_COOKIE}={}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age={ABSOLUTE_LIMIT_SECONDS}",
        token.expose()
    );
    HeaderValue::try_from(value).unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// The `Set-Cookie` value that removes the session cookie.
pub(crate) fn cleared_session_cookie() -> HeaderValue {
    HeaderValue::from_static("ca_session=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0")
}

/// Adds `cookie` to a response.
pub(crate) fn with_cookie(mut response: Response, cookie: HeaderValue) -> Response {
    response.headers_mut().append(SET_COOKIE, cookie);
    response
}

/// The session token sent by the browser, if well formed.
pub(crate) fn session_token(headers: &HeaderMap) -> Option<SecretToken> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == SESSION_COOKIE)
        .and_then(|(_, value)| SecretToken::parse(value))
}

/// Ends the session carried by `headers` in `community`, if any.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn close_session(
    conn: &mut PgConnection,
    headers: &HeaderMap,
    community: CommunityId,
) -> Result<(), AppError> {
    let Some(token) = session_token(headers) else {
        return Ok(());
    };
    let hash = token.hash();
    sqlx::query!(
        "update sessions set revoked_at = now()
         where id_hash = $1 and community_id = $2 and revoked_at is null",
        hash.as_bytes(),
        community as CommunityId
    )
    .execute(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// Ends `user`'s access to `community`: their sessions and unused links
/// are revoked. Used when a member is removed.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn revoke_member_access(
    conn: &mut PgConnection,
    user: UserId,
    community: CommunityId,
) -> Result<(), AppError> {
    sqlx::query!(
        "update sessions set revoked_at = now()
         where user_id = $1 and community_id = $2 and revoked_at is null",
        user as UserId,
        community as CommunityId
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    sqlx::query!(
        "update tokens set revoked_at = now()
         where user_id = $1 and community_id = $2 and used_at is null and revoked_at is null",
        user as UserId,
        community as CommunityId
    )
    .execute(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// The member behind a valid session in `community`, or `None`. A session
/// from another community is ignored, even if its token is valid.
pub(crate) async fn find_user(
    state: &AppState,
    headers: &HeaderMap,
    community: &CurrentCommunity,
) -> Result<Option<CurrentUser>, AppError> {
    let Some(token) = session_token(headers) else {
        return Ok(None);
    };
    let hash = token.hash();
    let row = sqlx::query!(
        r#"select s.user_id as "user_id: UserId", m.id as "membership_id: MembershipId",
                  m.role as "role: MembershipRole", u.first_name as "first_name!",
                  s.last_seen_at < now() - make_interval(secs => $3) as "stale!"
           from sessions s
           join users u on u.id = s.user_id
           join memberships m on m.user_id = s.user_id and m.community_id = s.community_id
           where s.id_hash = $1 and s.community_id = $2 and s.revoked_at is null
             and m.status = 'active' and u.first_name is not null
             and s.last_seen_at > now() - make_interval(secs => $4)
             and s.created_at > now() - make_interval(secs => $5)"#,
        hash.as_bytes(),
        community.id as CommunityId,
        TOUCH_INTERVAL_SECONDS as f64,
        INACTIVITY_LIMIT_SECONDS as f64,
        ABSOLUTE_LIMIT_SECONDS as f64
    )
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::internal)?;
    let Some(row) = row else {
        return Ok(None);
    };
    if row.stale {
        sqlx::query!(
            "update sessions set last_seen_at = now() where id_hash = $1",
            hash.as_bytes()
        )
        .execute(&state.db)
        .await
        .map_err(AppError::internal)?;
    }
    Ok(Some(CurrentUser {
        user_id: row.user_id,
        membership_id: row.membership_id,
        role: row.role,
        first_name: row.first_name,
    }))
}

/// Why a page that needs a signed-in member cannot be shown.
#[derive(Debug)]
pub enum AuthRejection {
    /// Not signed in here: go to the login page.
    LoginRequired,
    /// Any other failure (unknown community, database).
    Error(AppError),
}

impl IntoResponse for AuthRejection {
    fn into_response(self) -> Response {
        match self {
            Self::LoginRequired => Redirect::to("/login").into_response(),
            Self::Error(error) => error.into_response(),
        }
    }
}

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, AuthRejection> {
        let community = CurrentCommunity::from_request_parts(parts, state)
            .await
            .map_err(AuthRejection::Error)?;
        find_user(state, &parts.headers, &community)
            .await
            .map_err(AuthRejection::Error)?
            .ok_or(AuthRejection::LoginRequired)
    }
}

impl OptionalFromRequestParts<AppState> for CurrentUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Option<Self>, AppError> {
        match CurrentCommunity::from_request_parts(parts, state).await {
            Ok(community) => find_user(state, &parts.headers, &community).await,
            // Not on a community's subdomain (e.g. the bare domain): nobody is signed in.
            Err(AppError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers_with_cookie(cookie: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(COOKIE, cookie.parse().unwrap());
        headers
    }

    #[test]
    fn session_token_is_read_among_other_cookies() {
        let token = "a".repeat(64);
        let headers = headers_with_cookie(&format!("theme=dark; ca_session={token}; lang=fr"));
        assert_eq!(session_token(&headers).unwrap().expose(), token);
    }

    #[test]
    fn malformed_session_cookie_is_ignored() {
        assert!(session_token(&headers_with_cookie("ca_session=not-a-token")).is_none());
        assert!(session_token(&HeaderMap::new()).is_none());
    }

    #[test]
    fn session_cookie_is_locked_down() {
        let token = SecretToken::parse(&"b".repeat(64)).unwrap();
        let cookie = session_cookie(&token);
        let cookie = cookie.to_str().unwrap();
        for attribute in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/"] {
            assert!(
                cookie.contains(attribute),
                "{attribute} missing in {cookie}"
            );
        }
        assert!(
            !cookie.contains("Domain"),
            "the cookie must stay on its subdomain"
        );
    }
}
