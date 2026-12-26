//! The platform's own pages, on the bare domain (0046): the home page that
//! says what Common Act is for, the legal notice and the platform privacy
//! notice. The publisher is set in production by `admin set-publisher`,
//! never written in the repository.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::body::Body;
use axum::http::header::HOST;
use axum::http::{Request, StatusCode};
use common_act::admin::AdminError;
use common_act::admin::publisher::{Publisher, current_publisher, set_publisher};
use http_body_util::BodyExt;
use sqlx::PgPool;
use support::web::{app, get};
use tower::ServiceExt;

/// `GET path` on the bare domain `localhost`.
async fn bare(db: &PgPool, path: &str) -> (StatusCode, String) {
    let response = app(db)
        .oneshot(
            Request::builder()
                .uri(path)
                .header(HOST, "localhost")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

/// A platform administrator, as `admin@<subdomain>.test` of a community.
async fn admin(db: &PgPool) -> lettre::Address {
    support::community(db, "demo").await;
    sqlx::query(
        "insert into platform_admins (user_id)
         select id from users where email = 'admin@demo.test'",
    )
    .execute(db)
    .await
    .unwrap();
    "admin@demo.test".parse().unwrap()
}

fn publisher() -> Publisher {
    Publisher {
        name: "Association Exemple".to_owned(),
        address: Some("1 rue de l'Exemple, 75000 Paris".to_owned()),
        rna: Some("W751234567".to_owned()),
        director: "Ada Lovelace".to_owned(),
        email: "contact@example.org".parse().unwrap(),
        host: "Hébergeur Exemple SA, 1 route de l'Exemple, 1200 Genève, Suisse, +41 00 000 00 00"
            .to_owned(),
        processors: vec![
            "Hébergeur Exemple, en Suisse : l'hébergement".to_owned(),
            "Envoi Exemple, en France : l'envoi des e-mails".to_owned(),
        ],
    }
}

#[sqlx::test]
async fn the_home_page_says_what_common_act_is_for(db: PgPool) {
    let (status, body) = bare(&db, "/").await;
    assert_eq!(status, StatusCode::OK);
    for expected in [
        "Décider ensemble, agir en commun",
        "Comment ça marche",
        "tantièmes",
        "Nos principes",
        "L'outil des copropriétaires",
        "puis en suivre la réalisation",
        "Qui porte Common Act",
        "collectif",
        "Vous êtes copropriétaire",
        "Vous êtes au conseil syndical",
        r#"<meta name="description""#,
        r#"href="/legal""#,
        r#"href="/privacy""#,
    ] {
        assert!(body.contains(expected), "missing « {expected} »");
    }
    assert!(
        !body.contains("mailto:"),
        "no contact before a publisher is set"
    );
    assert!(!body.contains("noindex"), "the home page may be indexed");
    assert!(
        !body.contains("Code source sur GitHub"),
        "no source band until SOURCE_CODE_URL is set"
    );
}

#[sqlx::test]
async fn the_home_page_offers_the_publishers_contact_once_set(db: PgPool) {
    let admin = admin(&db).await;
    set_publisher(&db, &publisher(), &admin).await.unwrap();
    let (_, body) = bare(&db, "/").await;
    assert!(body.contains("mailto:contact@example.org"), "{body}");
    assert!(
        body.contains("porté par une association loi 1901"),
        "an RNA number names the association"
    );

    let no_rna = Publisher {
        rna: None,
        ..publisher()
    };
    set_publisher(&db, &no_rna, &admin).await.unwrap();
    let (_, body) = bare(&db, "/").await;
    assert!(body.contains("en cours de création"), "{body}");
}

#[sqlx::test]
async fn the_legal_notice_shows_the_publisher_and_the_host(db: PgPool) {
    let (status, empty) = bare(&db, "/legal").await;
    assert_eq!(status, StatusCode::OK);
    assert!(empty.contains("pas encore été renseignées"), "{empty}");

    let admin = admin(&db).await;
    set_publisher(&db, &publisher(), &admin).await.unwrap();
    let (_, body) = bare(&db, "/legal").await;
    for expected in [
        "Association Exemple",
        "1 rue de l&#39;Exemple, 75000 Paris",
        "W751234567",
        "Ada Lovelace",
        "contact@example.org",
        "Hébergeur Exemple SA",
    ] {
        assert!(body.contains(expected), "missing « {expected} »: {body}");
    }

    let on_a_community = get(&app(&db), "demo", "/legal", None).await;
    assert_eq!(on_a_community.status, StatusCode::OK);
    assert!(on_a_community.body.contains("Association Exemple"));
}

#[sqlx::test]
async fn community_pages_link_to_the_legal_notice(db: PgPool) {
    support::community(&db, "demo").await;
    let page = get(&app(&db), "demo", "/privacy", None).await;
    assert!(page.body.contains(r#"href="/legal""#));
}

#[sqlx::test]
async fn the_bare_domain_has_a_platform_privacy_notice(db: PgPool) {
    let (status, body) = bare(&db, "/privacy").await;
    assert_eq!(status, StatusCode::OK);
    for expected in [
        "chaque copropriété",
        "L&#39;hébergeur de l&#39;application",
        "aucun cookie",
    ] {
        assert!(
            body.contains(expected) || body.contains(&expected.replace("&#39;", "'")),
            "missing « {expected} »: {body}"
        );
    }
    assert!(!body.contains("Infomaniak"), "no provider named until set");
    let admin = admin(&db).await;
    set_publisher(&db, &publisher(), &admin).await.unwrap();
    let (_, named) = bare(&db, "/privacy").await;
    assert!(named.contains("Hébergeur Exemple, en Suisse"), "{named}");
    assert!(named.contains("Envoi Exemple, en France"), "{named}");
    let (other, _) = bare(&db, "/subjects").await;
    assert_eq!(
        other,
        StatusCode::NOT_FOUND,
        "the bare domain serves nothing else"
    );
}

#[sqlx::test]
async fn only_a_platform_admin_sets_valid_publisher_details(db: PgPool) {
    let admin = admin(&db).await;
    let stranger: lettre::Address = "nobody@example.org".parse().unwrap();
    assert!(matches!(
        set_publisher(&db, &publisher(), &stranger).await,
        Err(AdminError::NotPlatformAdmin(_))
    ));
    let bad_rna = Publisher {
        rna: Some("12345".to_owned()),
        ..publisher()
    };
    assert!(matches!(
        set_publisher(&db, &bad_rna, &admin).await,
        Err(AdminError::InvalidInput(_))
    ));
    let no_name = Publisher {
        name: "  ".to_owned(),
        ..publisher()
    };
    assert!(matches!(
        set_publisher(&db, &no_name, &admin).await,
        Err(AdminError::InvalidInput(_))
    ));
    assert_eq!(current_publisher(&db).await.unwrap(), None);

    set_publisher(&db, &publisher(), &admin).await.unwrap();
    assert_eq!(current_publisher(&db).await.unwrap(), Some(publisher()));
    let changed = Publisher {
        director: "Grace Hopper".to_owned(),
        ..publisher()
    };
    set_publisher(&db, &changed, &admin).await.unwrap();
    assert_eq!(current_publisher(&db).await.unwrap(), Some(changed));
    let events: Vec<serde_json::Value> = sqlx::query_scalar(
        "select data from platform_events where kind = 'publisher_changed' order by id",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1]["fields"], serde_json::json!(["director"]));
}
