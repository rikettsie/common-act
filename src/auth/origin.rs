//! Protection against cross-site request forgery: a request that changes
//! something must come from a page of the same site. Together with the
//! `SameSite=Lax` session cookie, this is one of the defences OWASP
//! recommends, without hidden tokens in every form.

use axum::extract::Request;
use axum::http::header::{HOST, ORIGIN, REFERER};
use axum::http::{HeaderMap, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::error::AppError;

/// Middleware: refuses state-changing requests that do not come from the
/// same origin as the host they are sent to.
pub(crate) async fn reject_cross_origin(request: Request, next: Next) -> Response {
    let changes_state = !matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    );
    if changes_state && !comes_from_same_origin(request.headers()) {
        tracing::warn!(method = %request.method(), "cross-origin request refused");
        return AppError::Forbidden.into_response();
    }
    next.run(request).await
}

/// `Origin` first; without it, `Referer`; without either,
/// `Sec-Fetch-Site: same-origin`. Anything else is refused.
///
/// `Origin: null` is not an origin: browsers send it for a form when the
/// page's referrer policy hides where requests come from. It then falls
/// through to `Sec-Fetch-Site`, which the browser sets itself and no page
/// can forge.
fn comes_from_same_origin(headers: &HeaderMap) -> bool {
    let Some(host) = header_text(headers, HOST.as_str()) else {
        return false;
    };
    if let Some(origin) = header_text(headers, ORIGIN.as_str()).filter(|origin| *origin != "null") {
        return authority(origin).is_some_and(|authority| authority.eq_ignore_ascii_case(host));
    }
    if let Some(referer) = header_text(headers, REFERER.as_str()) {
        return authority(referer).is_some_and(|authority| authority.eq_ignore_ascii_case(host));
    }
    header_text(headers, "sec-fetch-site") == Some("same-origin")
}

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// The `host[:port]` part of an absolute URL such as `https://x.fr:8443/a`.
fn authority(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some(&rest[..end]).filter(|authority| !authority.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, value.parse().unwrap());
        }
        map
    }

    const HOST_VALUE: &str = "demo.commonact.fr";

    #[test]
    fn matching_origin_is_accepted() {
        assert!(comes_from_same_origin(&headers(&[
            ("host", HOST_VALUE),
            ("origin", "https://demo.commonact.fr")
        ])));
    }

    #[test]
    fn origin_with_port_must_match_the_port_too() {
        assert!(comes_from_same_origin(&headers(&[
            ("host", "demo.localhost:8443"),
            ("origin", "https://demo.localhost:8443")
        ])));
        assert!(!comes_from_same_origin(&headers(&[
            ("host", "demo.localhost:8443"),
            ("origin", "https://demo.localhost")
        ])));
    }

    #[test]
    fn foreign_or_null_origin_is_refused() {
        for origin in ["https://evil.example", "https://autre.commonact.fr", "null"] {
            assert!(
                !comes_from_same_origin(&headers(&[("host", HOST_VALUE), ("origin", origin)])),
                "{origin}"
            );
        }
    }

    #[test]
    fn origin_takes_precedence_over_a_matching_referer() {
        assert!(!comes_from_same_origin(&headers(&[
            ("host", HOST_VALUE),
            ("origin", "https://evil.example"),
            ("referer", "https://demo.commonact.fr/login")
        ])));
    }

    #[test]
    fn matching_referer_is_accepted_without_origin() {
        assert!(comes_from_same_origin(&headers(&[
            ("host", HOST_VALUE),
            ("referer", "https://demo.commonact.fr/login?x=1")
        ])));
    }

    #[test]
    fn same_origin_fetch_metadata_is_accepted_as_a_last_resort() {
        assert!(comes_from_same_origin(&headers(&[
            ("host", HOST_VALUE),
            ("sec-fetch-site", "same-origin")
        ])));
    }

    #[test]
    fn request_without_any_signal_is_refused() {
        assert!(!comes_from_same_origin(&headers(&[("host", HOST_VALUE)])));
    }

    #[test]
    fn a_null_origin_from_the_same_site_is_accepted() {
        assert!(comes_from_same_origin(&headers(&[
            ("host", HOST_VALUE),
            ("origin", "null"),
            ("sec-fetch-site", "same-origin")
        ])));
    }

    #[test]
    fn a_null_origin_from_elsewhere_is_refused() {
        assert!(!comes_from_same_origin(&headers(&[
            ("host", HOST_VALUE),
            ("origin", "null"),
            ("sec-fetch-site", "cross-site")
        ])));
        assert!(!comes_from_same_origin(&headers(&[
            ("host", HOST_VALUE),
            ("origin", "null")
        ])));
    }
}
