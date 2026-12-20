//! Signing in end to end, through the real router and job queue, reading
//! the link from the email as a person would.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::header::{COOKIE, HOST, LOCATION, ORIGIN, SET_COOKIE};
use axum::http::{Request, StatusCode};
use common_act::app::{AppState, router};
use common_act::config::{BaseDomain, Config};
use common_act::jobs::runner::AppJobRunner;
use common_act::jobs::worker::{WorkerSettings, process_next};
use common_act::links::Links;
use common_act::mail::fake::FakeMailer;
use http_body_util::BodyExt;
use sqlx::PgPool;
use tower::ServiceExt;

struct App {
    router: Router,
    runner: Arc<AppJobRunner<FakeMailer>>,
    mailer: Arc<FakeMailer>,
    db: PgPool,
}

struct Reply {
    status: StatusCode,
    location: Option<String>,
    set_cookie: Option<String>,
    body: String,
}

impl App {
    async fn new(db: &PgPool) -> Self {
        for subdomain in ["demo", "autre"] {
            let community = support::community(db, subdomain).await;
            support::owner(db, community.id, &format!("owner@{subdomain}.test")).await;
        }
        let config = Config::from_lookup(|name| match name {
            "DATABASE_URL" => Some("postgres://unused/none".to_owned()),
            _ => None,
        })
        .unwrap();
        let mailer = Arc::new(FakeMailer::default());
        Self {
            router: router(AppState::new(
                db.clone(),
                BaseDomain::parse("localhost").unwrap(),
            )),
            runner: Arc::new(AppJobRunner::new(
                db.clone(),
                Arc::clone(&mailer),
                Links::from_config(&config),
            )),
            mailer,
            db: db.clone(),
        }
    }

    async fn send(
        &self,
        method: &str,
        host: &str,
        path: &str,
        cookie: Option<&str>,
        form: Option<&str>,
    ) -> Reply {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, host);
        if method != "GET" {
            // As a browser does when submitting a form of the same site.
            request = request.header(ORIGIN, format!("https://{host}"));
        }
        if let Some(cookie) = cookie {
            request = request.header(COOKIE, cookie);
        }
        let body = match form {
            Some(form) => {
                request = request.header("content-type", "application/x-www-form-urlencoded");
                Body::from(form.to_owned())
            }
            None => Body::empty(),
        };
        let response = self
            .router
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let header = |name| {
            response
                .headers()
                .get(name)
                .map(|value: &axum::http::HeaderValue| value.to_str().unwrap().to_owned())
        };
        let (status, location, set_cookie) =
            (response.status(), header(LOCATION), header(SET_COOKIE));
        let body = response.into_body().collect().await.unwrap().to_bytes();
        Reply {
            status,
            location,
            set_cookie,
            body: String::from_utf8(body.to_vec()).unwrap(),
        }
    }

    async fn request_link(&self, host: &str, email: &str) -> Reply {
        self.send(
            "POST",
            host,
            "/login",
            None,
            Some(&format!("email={email}")),
        )
        .await
    }

    /// Runs every queued job and returns the token of the last email sent.
    async fn emailed_token(&self) -> String {
        while process_next(&self.db, &self.runner, "test", &WorkerSettings::default())
            .await
            .unwrap()
        {}
        let email = self.mailer.sent().pop().expect("a login email was sent");
        let marker = "/login/link/";
        let start = email.text.find(marker).unwrap() + marker.len();
        email.text[start..start + 64].to_owned()
    }

    /// Signs in on demo.localhost and returns the session cookie (`name=value`).
    async fn sign_in(&self) -> String {
        self.request_link("demo.localhost", "owner@demo.test").await;
        let token = self.emailed_token().await;
        let reply = self
            .send(
                "POST",
                "demo.localhost",
                &format!("/login/link/{token}"),
                None,
                None,
            )
            .await;
        let set_cookie = reply.set_cookie.expect("a session cookie");
        set_cookie.split(';').next().unwrap().to_owned()
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.db).await.unwrap()
    }
}

const SIGNED_IN: &str = "Connecté avec le compte de Test";
const NEUTRAL_MESSAGE: &str = "Si cette adresse est inscrite";
const INVALID_LINK: &str = "Ce lien ne fonctionne plus";

#[sqlx::test]
async fn member_signs_in_with_the_emailed_link(db: PgPool) {
    let app = App::new(&db).await;

    let asked = app.request_link("demo.localhost", "owner@demo.test").await;
    assert!(asked.body.contains(NEUTRAL_MESSAGE));
    let token = app.emailed_token().await;

    let confirm = app
        .send(
            "GET",
            "demo.localhost",
            &format!("/login/link/{token}"),
            None,
            None,
        )
        .await;
    assert!(confirm.body.contains("Confirmez pour vous connecter"));
    assert_eq!(
        app.count("select count(*) from tokens where used_at is not null")
            .await,
        0,
        "opening the link must not use it"
    );

    let confirmed = app
        .send(
            "POST",
            "demo.localhost",
            &format!("/login/link/{token}"),
            None,
            None,
        )
        .await;
    assert_eq!(confirmed.status, StatusCode::SEE_OTHER);
    assert_eq!(confirmed.location.as_deref(), Some("/"));
    let cookie = confirmed.set_cookie.unwrap();
    let cookie = cookie.split(';').next().unwrap();

    let home = app
        .send("GET", "demo.localhost", "/", Some(cookie), None)
        .await;
    assert!(home.body.contains(SIGNED_IN));
}

#[sqlx::test]
async fn unknown_address_gets_the_same_answer_and_no_email(db: PgPool) {
    let app = App::new(&db).await;
    let reply = app
        .request_link("demo.localhost", "stranger@example.org")
        .await;
    assert!(reply.body.contains(NEUTRAL_MESSAGE));
    assert_eq!(app.count("select count(*) from jobs").await, 0);
}

#[sqlx::test]
async fn member_of_another_community_gets_no_email_here(db: PgPool) {
    let app = App::new(&db).await;
    app.request_link("demo.localhost", "owner@autre.test").await;
    assert_eq!(app.count("select count(*) from jobs").await, 0);
}

#[sqlx::test]
async fn login_link_works_only_once(db: PgPool) {
    let app = App::new(&db).await;
    app.request_link("demo.localhost", "owner@demo.test").await;
    let token = app.emailed_token().await;
    let path = format!("/login/link/{token}");
    app.send("POST", "demo.localhost", &path, None, None).await;
    let again = app.send("POST", "demo.localhost", &path, None, None).await;
    assert!(again.body.contains(INVALID_LINK));
    assert!(again.set_cookie.is_none());
}

#[sqlx::test]
async fn login_link_does_not_work_on_another_community(db: PgPool) {
    let app = App::new(&db).await;
    app.request_link("demo.localhost", "owner@demo.test").await;
    let token = app.emailed_token().await;
    let reply = app
        .send(
            "POST",
            "autre.localhost",
            &format!("/login/link/{token}"),
            None,
            None,
        )
        .await;
    assert!(reply.body.contains(INVALID_LINK));
}

#[sqlx::test]
async fn expired_login_link_is_refused(db: PgPool) {
    let app = App::new(&db).await;
    app.request_link("demo.localhost", "owner@demo.test").await;
    let token = app.emailed_token().await;
    sqlx::query("update tokens set created_at = now() - interval '20 minutes', expires_at = now() - interval '5 minutes'")
        .execute(&db)
        .await
        .unwrap();
    let reply = app
        .send(
            "POST",
            "demo.localhost",
            &format!("/login/link/{token}"),
            None,
            None,
        )
        .await;
    assert!(reply.body.contains(INVALID_LINK));
}

#[sqlx::test]
async fn session_from_one_community_is_ignored_on_another(db: PgPool) {
    let app = App::new(&db).await;
    let cookie = app.sign_in().await;
    let elsewhere = app
        .send("GET", "autre.localhost", "/", Some(&cookie), None)
        .await;
    assert!(!elsewhere.body.contains("Connecté"));
    assert!(elsewhere.body.contains("Se connecter"));
}

#[sqlx::test]
async fn session_expires_after_30_days_of_inactivity(db: PgPool) {
    let app = App::new(&db).await;
    let cookie = app.sign_in().await;
    sqlx::query("update sessions set created_at = now() - interval '31 days', last_seen_at = now() - interval '31 days'")
        .execute(&db)
        .await
        .unwrap();
    let home = app
        .send("GET", "demo.localhost", "/", Some(&cookie), None)
        .await;
    assert!(!home.body.contains(SIGNED_IN));
}

#[sqlx::test]
async fn session_expires_90_days_after_sign_in_even_if_active(db: PgPool) {
    let app = App::new(&db).await;
    let cookie = app.sign_in().await;
    sqlx::query(
        "update sessions set created_at = now() - interval '91 days', last_seen_at = now()",
    )
    .execute(&db)
    .await
    .unwrap();
    let home = app
        .send("GET", "demo.localhost", "/", Some(&cookie), None)
        .await;
    assert!(!home.body.contains(SIGNED_IN));
}

#[sqlx::test]
async fn activity_refreshes_last_seen(db: PgPool) {
    let app = App::new(&db).await;
    let cookie = app.sign_in().await;
    sqlx::query("update sessions set created_at = now() - interval '10 days', last_seen_at = now() - interval '10 days'")
        .execute(&db)
        .await
        .unwrap();
    app.send("GET", "demo.localhost", "/", Some(&cookie), None)
        .await;
    let fresh = app
        .count("select count(*) from sessions where last_seen_at > now() - interval '1 minute'")
        .await;
    assert_eq!(fresh, 1);
}

#[sqlx::test]
async fn logout_ends_the_session(db: PgPool) {
    let app = App::new(&db).await;
    let cookie = app.sign_in().await;
    let reply = app
        .send("POST", "demo.localhost", "/logout", Some(&cookie), None)
        .await;
    assert!(reply.set_cookie.unwrap().contains("Max-Age=0"));
    let home = app
        .send("GET", "demo.localhost", "/", Some(&cookie), None)
        .await;
    assert!(
        !home.body.contains(SIGNED_IN),
        "the old cookie no longer works"
    );
}

#[sqlx::test]
async fn at_most_five_login_emails_per_address_per_window(db: PgPool) {
    let app = App::new(&db).await;
    for _ in 0..7 {
        let reply = app.request_link("demo.localhost", "owner@demo.test").await;
        assert!(
            reply.body.contains(NEUTRAL_MESSAGE),
            "the answer never changes"
        );
    }
    assert_eq!(app.count("select count(*) from jobs").await, 5);
}

#[sqlx::test]
async fn requests_over_the_ip_limit_queue_nothing(db: PgPool) {
    let app = App::new(&db).await;
    for _ in 0..100 {
        app.request_link("demo.localhost", "stranger@example.org")
            .await;
    }
    let reply = app.request_link("demo.localhost", "owner@demo.test").await;
    assert!(reply.body.contains(NEUTRAL_MESSAGE));
    assert_eq!(app.count("select count(*) from jobs").await, 0);
}

/// Sends a login form with exactly the given extra headers (no automatic Origin).
async fn raw_login_post(app: &App, extra: &[(&str, &str)]) -> StatusCode {
    let mut request = Request::builder()
        .method("POST")
        .uri("/login")
        .header(HOST, "demo.localhost")
        .header("content-type", "application/x-www-form-urlencoded");
    for (name, value) in extra {
        request = request.header(*name, *value);
    }
    app.router
        .clone()
        .oneshot(request.body(Body::from("email=owner@demo.test")).unwrap())
        .await
        .unwrap()
        .status()
}

#[sqlx::test]
async fn form_sent_from_another_site_is_refused(db: PgPool) {
    let app = App::new(&db).await;
    assert_eq!(
        raw_login_post(&app, &[("origin", "https://evil.example")]).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        raw_login_post(&app, &[]).await,
        StatusCode::FORBIDDEN,
        "no origin signal at all"
    );
    assert_eq!(app.count("select count(*) from jobs").await, 0);
}

#[sqlx::test]
async fn form_sent_from_the_same_site_is_accepted(db: PgPool) {
    let app = App::new(&db).await;
    assert_eq!(
        raw_login_post(&app, &[("referer", "https://demo.localhost/login")]).await,
        StatusCode::OK
    );
    assert_eq!(
        raw_login_post(&app, &[("sec-fetch-site", "same-origin")]).await,
        StatusCode::OK
    );
}
