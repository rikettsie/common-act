//! Requests reach the community of their host, and only that community.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::body::Body;
use axum::http::header::{HOST, LOCATION};
use axum::http::{Request, StatusCode};
use common_act::app::{AppState, router};
use common_act::config::BaseDomain;
use http_body_util::BodyExt;
use sqlx::PgPool;
use tower::ServiceExt;

struct Page {
    status: StatusCode,
    location: Option<String>,
    body: String,
}

async fn get(db: &PgPool, host: Option<&str>, path: &str) -> Page {
    let mut request = Request::get(path);
    if let Some(host) = host {
        request = request.header(HOST, host);
    }
    let response = router(AppState::new(
        db.clone(),
        BaseDomain::parse("localhost").unwrap(),
    ))
    .oneshot(request.body(Body::empty()).unwrap())
    .await
    .unwrap();
    let status = response.status();
    let location = response
        .headers()
        .get(LOCATION)
        .map(|value| value.to_str().unwrap().to_owned());
    let body = response.into_body().collect().await.unwrap().to_bytes();
    Page {
        status,
        location,
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

/// Two communities: « Résidence Les Tilleuls » (tilleuls) and « Le Clos Fleuri » (clos-fleuri).
async fn two_communities(db: &PgPool) {
    for (subdomain, name) in [
        ("tilleuls", "Résidence Les Tilleuls"),
        ("clos-fleuri", "Le Clos Fleuri"),
    ] {
        let community = support::community(db, subdomain).await;
        sqlx::query("update communities set name = $1 where id = $2")
            .bind(name)
            .bind(community.id)
            .execute(db)
            .await
            .unwrap();
    }
}

#[sqlx::test]
async fn each_subdomain_shows_its_own_community(db: PgPool) {
    two_communities(&db).await;

    let tilleuls = get(&db, Some("tilleuls.localhost"), "/").await;
    let clos = get(&db, Some("clos-fleuri.localhost"), "/").await;

    assert_eq!(tilleuls.status, StatusCode::OK);
    assert!(tilleuls.body.contains("Résidence Les Tilleuls"));
    assert!(!tilleuls.body.contains("Le Clos Fleuri"));
    assert_eq!(clos.status, StatusCode::OK);
    assert!(clos.body.contains("Le Clos Fleuri"));
    assert!(!clos.body.contains("Résidence Les Tilleuls"));
}

#[sqlx::test]
async fn port_and_uppercase_in_the_host_are_handled(db: PgPool) {
    two_communities(&db).await;
    let page = get(&db, Some("TILLEULS.Localhost:8443"), "/").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Résidence Les Tilleuls"));
}

#[sqlx::test]
async fn every_unknown_host_gets_the_same_not_found_page(db: PgPool) {
    two_communities(&db).await;
    let reference = get(&db, Some("inconnue.localhost"), "/").await;
    assert_eq!(reference.status, StatusCode::NOT_FOUND);
    assert!(
        reference
            .body
            .contains("Cette adresse ne correspond à aucun espace.")
    );

    for host in [
        Some("a.tilleuls.localhost"),
        Some("evil.com"),
        Some("ti_lleuls.localhost"),
        Some("admin.localhost"),
        None,
    ] {
        let page = get(&db, host, "/").await;
        assert_eq!(page.status, reference.status, "{host:?}");
        assert_eq!(page.body, reference.body, "{host:?}");
    }
}

#[sqlx::test]
async fn unknown_path_on_a_community_gets_the_not_found_page(db: PgPool) {
    two_communities(&db).await;
    let page = get(&db, Some("tilleuls.localhost"), "/nulle-part").await;
    assert_eq!(page.status, StatusCode::NOT_FOUND);
    assert!(page.body.contains("Page introuvable"));
}

#[sqlx::test]
async fn health_answers_whatever_the_host(db: PgPool) {
    for host in [Some("evil.com"), Some("tilleuls.localhost"), None] {
        assert_eq!(
            get(&db, host, "/health").await.status,
            StatusCode::OK,
            "{host:?}"
        );
    }
}

#[sqlx::test]
async fn bare_domain_serves_the_platform_page_only(db: PgPool) {
    let home = get(&db, Some("localhost"), "/").await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.body.contains("Décider ensemble, agir en commun"));

    let elsewhere = get(&db, Some("localhost"), "/autre").await;
    assert_eq!(elsewhere.status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn bare_domain_home_shows_the_logo_above_the_name(db: PgPool) {
    let home = get(&db, Some("localhost"), "/").await.body;
    let main = &home[home.find("<main").unwrap()..home.find("</main>").unwrap()];
    let logo = main
        .find("class=\"logo landing-logo\"")
        .expect("logo in the page");
    assert!(logo < main.find("<h1>").unwrap(), "{main}");
}

#[sqlx::test]
async fn www_redirects_permanently_to_the_bare_domain(db: PgPool) {
    let page = get(&db, Some("www.localhost:8443"), "/sujets?statut=ouvert").await;
    assert_eq!(page.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(
        page.location.as_deref(),
        Some("//localhost:8443/sujets?statut=ouvert")
    );
}

#[sqlx::test]
async fn community_name_is_escaped_in_pages(db: PgPool) {
    let community = support::community(&db, "piege").await;
    sqlx::query("update communities set name = '<script>alert(1)</script>' where id = $1")
        .bind(community.id)
        .execute(&db)
        .await
        .unwrap();
    let page = get(&db, Some("piege.localhost"), "/").await;
    assert!(!page.body.contains("<script>alert(1)</script>"));
    assert!(page.body.contains("&#60;script&#62;") || page.body.contains("&lt;script&gt;"));
}
