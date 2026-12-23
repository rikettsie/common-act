//! Driving the real router in tests, as a signed-in browser would.

use axum::Router;
use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, COOKIE, HOST, LOCATION, ORIGIN, SET_COOKIE};
use axum::http::{HeaderMap, Request, StatusCode};
use common_act::app::{AppState, router};
use common_act::config::BaseDomain;
use common_act::security::token::SecretToken;
use http_body_util::BodyExt;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

/// A response, read in full.
pub struct Reply {
    pub status: StatusCode,
    pub location: Option<String>,
    pub set_cookie: Option<String>,
    pub headers: HeaderMap,
    pub body: String,
}

/// The application served under `localhost`, for `{subdomain}.localhost`.
pub fn app(db: &PgPool) -> Router {
    router(AppState::new(
        db.clone(),
        BaseDomain::parse("localhost").expect("valid base domain"),
    ))
}

/// Opens a session for the person behind `membership` and returns the
/// `Cookie` header value to send.
pub async fn sign_in(db: &PgPool, membership: Uuid) -> String {
    let token = SecretToken::generate().expect("random token");
    sqlx::query(
        "insert into sessions (id_hash, user_id, community_id)
         select $1, user_id, community_id from memberships where id = $2",
    )
    .bind(token.hash().as_bytes())
    .bind(membership)
    .execute(db)
    .await
    .expect("insert session");
    format!("ca_session={}", token.expose())
}

/// A request to `{subdomain}.localhost`. A body is sent with the given
/// content type and the same-site `Origin` a browser adds to a form.
pub async fn send(
    app: &Router,
    method: &str,
    subdomain: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<(&str, Vec<u8>)>,
) -> Reply {
    let host = format!("{subdomain}.localhost");
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(HOST, &host);
    if method != "GET" {
        request = request.header(ORIGIN, format!("https://{host}"));
    }
    if let Some(cookie) = cookie {
        request = request.header(COOKIE, cookie);
    }
    let body = match body {
        Some((content_type, bytes)) => {
            request = request.header(CONTENT_TYPE, content_type);
            Body::from(bytes)
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(request.body(body).expect("valid request"))
        .await
        .expect("infallible router");
    let status = response.status();
    let header = |name| {
        response
            .headers()
            .get(name)
            .map(|value: &axum::http::HeaderValue| value.to_str().expect("ascii header").to_owned())
    };
    let location = header(LOCATION);
    let set_cookie = header(SET_COOKIE);
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("readable body")
        .to_bytes();
    Reply {
        status,
        location,
        set_cookie,
        headers,
        body: String::from_utf8(bytes.to_vec()).expect("utf-8 body"),
    }
}

/// `GET` as the holder of `cookie`.
pub async fn get(app: &Router, subdomain: &str, path: &str, cookie: Option<&str>) -> Reply {
    send(app, "GET", subdomain, path, cookie, None).await
}

/// `POST` of an url-encoded form as the holder of `cookie`.
pub async fn post_form(
    app: &Router,
    subdomain: &str,
    path: &str,
    cookie: &str,
    form: &[(&str, &str)],
) -> Reply {
    let encoded = form
        .iter()
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    send(
        app,
        "POST",
        subdomain,
        path,
        Some(cookie),
        Some(("application/x-www-form-urlencoded", encoded.into_bytes())),
    )
    .await
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            b' ' => "+".to_owned(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// `POST` of a form holding one file field named `file`.
pub async fn post_file(
    app: &Router,
    subdomain: &str,
    path: &str,
    cookie: &str,
    content: &[u8],
) -> Reply {
    let boundary = "test-boundary-7d1f";
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"lots.csv\"\r\n\
         Content-Type: text/csv\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    send(
        app,
        "POST",
        subdomain,
        path,
        Some(cookie),
        Some((&format!("multipart/form-data; boundary={boundary}"), body)),
    )
    .await
}

/// Runs every queued job with a fake mailer and returns the emails sent.
pub async fn send_queued_emails(db: &PgPool) -> Vec<common_act::mail::OutgoingEmail> {
    use common_act::config::Config;
    use common_act::jobs::runner::AppJobRunner;
    use common_act::jobs::worker::{WorkerSettings, process_next};
    use common_act::links::Links;
    use common_act::mail::fake::FakeMailer;
    use std::sync::Arc;

    let config = Config::from_lookup(|name| match name {
        "DATABASE_URL" => Some("postgres://unused/none".to_owned()),
        _ => None,
    })
    .expect("test configuration");
    let mailer = Arc::new(FakeMailer::default());
    let runner = Arc::new(
        AppJobRunner::new(db.clone(), Arc::clone(&mailer), Links::from_config(&config))
            .with_feedback_to(Some("ops@example.test".parse().expect("operator address"))),
    );
    while process_next(db, &runner, "test", &WorkerSettings::default())
        .await
        .expect("job processing")
    {}
    mailer.sent()
}

/// `POST` with an empty form.
pub async fn post_empty(app: &Router, subdomain: &str, path: &str, cookie: &str) -> Reply {
    post_form(app, subdomain, path, cookie, &[]).await
}
