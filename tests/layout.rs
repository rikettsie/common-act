//! Every page shares the layout: header with role-based navigation, footer
//! with the version and the privacy notice, the versioned stylesheet.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use common_act::app::APP_VERSION;
use sqlx::PgPool;
use support::web::{app, get, sign_in};

#[sqlx::test]
async fn navigation_follows_the_viewer_s_role(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let owner = support::owner(&db, community.id, "owner@example.test").await;
    let cs = support::owner(&db, community.id, "cs@example.test").await;
    support::cs_mandate(&db, &community, cs).await.unwrap();
    let syndic = support::syndic(&db, community.id, "syndic@example.test").await;
    let app = app(&db);

    let visitor = get(&app, "demo", "/", None).await.body;
    assert!(visitor.contains("href=\"/login\""));
    assert!(!visitor.contains("href=\"/household\""));

    let owner_page = get(&app, "demo", "/cs", Some(&sign_in(&db, owner).await))
        .await
        .body;
    assert!(owner_page.contains("<a href=\"/household\">Mon foyer</a>"));
    assert!(owner_page.contains("<a href=\"/cs\" aria-current=\"page\">Conseil syndical</a>"));
    assert!(!owner_page.contains("href=\"/settings\""));
    assert!(owner_page.contains("Se déconnecter"));

    let cs_page = get(&app, "demo", "/lots", Some(&sign_in(&db, cs).await))
        .await
        .body;
    assert!(cs_page.contains("<a href=\"/lots\" aria-current=\"page\">Lots</a>"));
    assert!(cs_page.contains("href=\"/settings\""));
    assert!(cs_page.contains("href=\"/history\""));

    let syndic_page = get(&app, "demo", "/cs", Some(&sign_in(&db, syndic).await))
        .await
        .body;
    assert!(!syndic_page.contains("href=\"/household\""));
}

#[sqlx::test]
async fn every_page_links_the_stylesheet_and_shows_the_version(db: PgPool) {
    support::community(&db, "demo").await;
    let app = app(&db);
    for (host, path) in [
        ("demo", "/"),
        ("demo", "/login"),
        ("demo", "/privacy"),
        ("demo", "/nothing-here"),
    ] {
        let body = get(&app, host, path, None).await.body;
        assert!(
            body.contains(&format!("href=\"/static/{APP_VERSION}/app.css\"")),
            "{path}"
        );
        assert!(body.contains(&format!("v{APP_VERSION}")), "{path}");
        assert!(body.contains("Aller au contenu"), "{path}");
    }
}

#[sqlx::test]
async fn every_page_has_the_tab_icon_and_the_logo_in_its_footer(db: PgPool) {
    support::community(&db, "demo").await;
    let app = app(&db);
    for path in ["/", "/login", "/privacy", "/nothing-here"] {
        let body = get(&app, "demo", path, None).await.body;
        assert!(
            body.contains(&format!(
                "rel=\"icon\" href=\"/static/{APP_VERSION}/brand/favicon.svg\""
            )),
            "{path}"
        );
        let footer = &body[body.find("<footer").unwrap()..];
        assert!(
            footer.contains(&format!("src=\"/static/{APP_VERSION}/brand/logo.svg\"")),
            "{path}"
        );
        assert!(
            footer.contains(&format!(
                "class=\"logo-print\" hidden src=\"/static/{APP_VERSION}/brand/logo-line.svg\""
            )),
            "{path}: line art for print, hidden on screen even without the stylesheet"
        );
    }
}

#[sqlx::test]
async fn every_page_loads_the_form_helper_script(db: PgPool) {
    support::community(&db, "demo").await;
    let app = app(&db);
    for path in ["/", "/login", "/privacy", "/nothing-here"] {
        let body = get(&app, "demo", path, None).await.body;
        assert!(
            body.contains(&format!(
                "<script src=\"/static/{APP_VERSION}/js/forms.js\" defer></script>"
            )),
            "{path}"
        );
    }
}

#[sqlx::test]
async fn the_login_page_shows_the_logo_above_its_heading(db: PgPool) {
    support::community(&db, "demo").await;
    let body = get(&app(&db), "demo", "/login", None).await.body;
    let main = &body[body.find("<main").unwrap()..body.find("</main>").unwrap()];
    let logo = main
        .find("class=\"logo login-logo\"")
        .expect("logo in the page");
    assert!(logo < main.find("<h1>").unwrap());
}

#[sqlx::test]
async fn community_pages_name_the_community_and_link_the_privacy_notice(db: PgPool) {
    support::community(&db, "demo").await;
    let body = get(&app(&db), "demo", "/login", None).await.body;
    assert!(body.contains("<a class=\"brand\" href=\"/\">demo</a>"));
    assert!(body.contains("href=\"/privacy\""));
    assert!(body.contains("<title>Connexion — demo</title>"), "{body}");
}

#[sqlx::test]
async fn every_page_loads_htmx_without_eval_or_inline_styles(db: PgPool) {
    support::community(&db, "demo").await;
    let body = get(&app(&db), "demo", "/login", None).await.body;
    assert!(body.contains(&format!(
        "<script src=\"/static/{APP_VERSION}/js/htmx.min.js\" defer></script>"
    )));
    assert!(body.contains("\"allowEval\":false"));
    assert!(body.contains("includeIndicatorStyles"));
}
