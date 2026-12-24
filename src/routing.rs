//! Resolves which community a request is for, from its host.
//!
//! The host is read once per request by a middleware; handlers then use
//! the [`CurrentCommunity`] extractor and only ever see a [`CommunityId`].

use axum::extract::{FromRequestParts, Request, State};
use axum::http::header::{HOST, LOCATION};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::app::AppState;
use crate::config::BaseDomain;
use crate::domain::ids::CommunityId;
use crate::domain::subdomain::Subdomain;
use crate::error::AppError;

/// Paths answered whatever the host (container and uptime checks).
const HOST_INDEPENDENT_PATHS: [&str; 1] = ["/health"];
/// What the bare domain serves: the platform's home, legal and privacy pages.
const BARE_DOMAIN_PATHS: [&str; 3] = ["/", "/legal", "/privacy"];
/// Paths under this prefix are served whatever the host: stylesheets and
/// fonts are also needed by the error pages of unknown hosts.
const HOST_INDEPENDENT_PREFIX: &str = "/static/";

/// What a request's host points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HostTarget {
    /// The base domain itself, e.g. `commonact.fr`.
    BareDomain,
    /// `www.<base domain>`.
    Www,
    /// A community's subdomain.
    Community(Subdomain),
    /// Anything else: foreign domain, nested labels, malformed host.
    Unknown,
}

/// Classifies `host` (as sent in the `Host` header, port included) against
/// the base domain.
pub(crate) fn classify_host(host: &str, base: &BaseDomain) -> HostTarget {
    if host.starts_with('[') {
        return HostTarget::Unknown; // IP literal
    }
    let without_port = host.split_once(':').map_or(host, |(name, _)| name);
    let name = without_port.to_ascii_lowercase();
    let name = name.strip_suffix('.').unwrap_or(&name);

    if name == base.as_str() {
        return HostTarget::BareDomain;
    }
    let Some(label) = name
        .strip_suffix(base.as_str())
        .and_then(|rest| rest.strip_suffix('.'))
    else {
        return HostTarget::Unknown;
    };
    if label == "www" {
        return HostTarget::Www;
    }
    match Subdomain::from_host_label(label) {
        Ok(subdomain) => HostTarget::Community(subdomain),
        Err(_) => HostTarget::Unknown,
    }
}

fn request_host(request: &Request) -> Option<&str> {
    request
        .headers()
        .get(HOST)
        .and_then(|value| value.to_str().ok())
        .or_else(|| {
            request
                .uri()
                .authority()
                .map(|authority| authority.as_str())
        })
}

/// Middleware: classifies the host once and stores the result for handlers.
/// Unknown hosts get the neutral not-found page.
pub(crate) async fn route_by_host(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    if HOST_INDEPENDENT_PATHS.contains(&path) || path.starts_with(HOST_INDEPENDENT_PREFIX) {
        return next.run(request).await;
    }
    let target = request_host(&request).map_or(HostTarget::Unknown, |host| {
        classify_host(host, &state.base_domain)
    });
    match target {
        HostTarget::Unknown => AppError::NotFound.into_response(),
        HostTarget::Www => redirect_to_bare_domain(&request),
        // The bare domain serves the platform's own pages only (0046).
        HostTarget::BareDomain if !BARE_DOMAIN_PATHS.contains(&request.uri().path()) => {
            AppError::NotFound.into_response()
        }
        HostTarget::BareDomain | HostTarget::Community(_) => {
            request.extensions_mut().insert(target);
            next.run(request).await
        }
    }
}

/// Permanent redirect from `www.<domain>` to the same address on the bare
/// domain, keeping port, path and query. The target is scheme-relative so
/// it stays on HTTPS.
fn redirect_to_bare_domain(request: &Request) -> Response {
    let host = request_host(request).unwrap_or_default();
    let bare_host = host.get(4..).unwrap_or_default(); // drop "www."
    let path_and_query = request
        .uri()
        .path_and_query()
        .map_or("/", |path_and_query| path_and_query.as_str());
    match HeaderValue::try_from(format!("//{bare_host}{path_and_query}")) {
        Ok(location) => (StatusCode::MOVED_PERMANENTLY, [(LOCATION, location)]).into_response(),
        Err(_) => AppError::NotFound.into_response(),
    }
}

/// The community the current request is for.
#[derive(Debug, Clone)]
pub struct CurrentCommunity {
    /// Its identifier: the only way the rest of the code refers to it.
    pub id: CommunityId,
    /// Its subdomain.
    pub subdomain: Subdomain,
    /// Its display name.
    pub name: String,
}

impl FromRequestParts<AppState> for CurrentCommunity {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let Some(HostTarget::Community(subdomain)) = parts.extensions.get::<HostTarget>() else {
            return Err(AppError::NotFound);
        };
        Self::resolve(state, subdomain).await
    }
}

impl CurrentCommunity {
    /// Looks up the community served at `subdomain`.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::NotFound`] if no community has this subdomain.
    pub(crate) async fn resolve(state: &AppState, subdomain: &Subdomain) -> Result<Self, AppError> {
        let row = sqlx::query!(
            r#"select id as "id: CommunityId", name from communities where subdomain = $1"#,
            subdomain.as_str()
        )
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::internal)?
        .ok_or(AppError::NotFound)?;
        Ok(Self {
            id: row.id,
            subdomain: subdomain.clone(),
            name: row.name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify(host: &str) -> HostTarget {
        classify_host(host, &BaseDomain::parse("commonact.fr").unwrap())
    }

    fn community(subdomain: &str) -> HostTarget {
        HostTarget::Community(Subdomain::from_host_label(subdomain).unwrap())
    }

    #[test]
    fn community_subdomain_is_recognised() {
        assert_eq!(classify("tilleuls.commonact.fr"), community("tilleuls"));
    }

    #[test]
    fn port_case_and_trailing_dot_are_ignored() {
        assert_eq!(
            classify("Tilleuls.CommonAct.fr:8443"),
            community("tilleuls")
        );
        assert_eq!(classify("tilleuls.commonact.fr."), community("tilleuls"));
    }

    #[test]
    fn bare_domain_and_www_are_told_apart() {
        assert_eq!(classify("commonact.fr"), HostTarget::BareDomain);
        assert_eq!(classify("www.commonact.fr"), HostTarget::Www);
    }

    #[test]
    fn anything_else_is_unknown() {
        for host in [
            "a.b.commonact.fr",
            "evil.com",
            "tilleuls.commonact.fr.evil.com",
            "xcommonact.fr",
            "ti_lleuls.commonact.fr",
            "admin.commonact.fr",
            "[::1]:8080",
            "",
        ] {
            assert_eq!(classify(host), HostTarget::Unknown, "{host}");
        }
    }

    #[test]
    fn localhost_works_as_a_base_domain() {
        let base = BaseDomain::parse("localhost").unwrap();
        assert_eq!(
            classify_host("demo.localhost:8443", &base),
            community("demo")
        );
    }
}
