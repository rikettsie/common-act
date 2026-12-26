//! The privacy notice is public and names the data controller.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{app, get};

#[sqlx::test]
async fn notice_is_readable_without_signing_in_and_names_the_controller(db: PgPool) {
    let community = support::community(&db, "demo").await;
    sqlx::query(
        "update communities set data_controller_name = 'Paul Président',
             data_controller_email = 'president@example.test' where id = $1",
    )
    .bind(community.id)
    .execute(&db)
    .await
    .unwrap();
    let reply = get(&app(&db), "demo", "/privacy", None).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.contains("Paul Président"));
    assert!(reply.body.contains("mailto:president@example.test"));
    assert!(reply.body.contains("intérêt légitime"));
    assert!(reply.body.contains("CNIL"));
}

#[sqlx::test]
async fn notice_names_the_processors_and_how_long_backups_keep_data(db: PgPool) {
    support::community(&db, "demo").await;
    let without = get(&app(&db), "demo", "/privacy", None).await.body;
    assert!(
        without.contains("l&#39;hébergeur de l&#39;application")
            || without.contains("l'hébergeur de l'application"),
        "the roles, without names, until providers are set: {without}"
    );
    assert!(!without.contains("Infomaniak"));
    sqlx::query(
        "insert into platform_publisher (name, director, contact_email, host, processors, updated_by)
         select 'Association Exemple', 'Ada Lovelace', 'contact@example.org', 'Hébergeur Exemple SA',
                array['Infomaniak, en Suisse : l''hébergement', 'Scaleway, en France : l''envoi des e-mails'],
                id
         from users limit 1",
    )
    .execute(&db)
    .await
    .unwrap();
    assert!(
        !without.contains("auvegardes"),
        "no backup mentioned while none runs"
    );
    sqlx::query("insert into ops_heartbeats (name, beat_at) values ('backup', now())")
        .execute(&db)
        .await
        .unwrap();
    let body = get(&app(&db), "demo", "/privacy", None).await.body;
    for expected in [
        "Infomaniak",
        "Scaleway",
        "auvegardes sont chiffrées",
        "Sauvegardes chiffrées",
        "30 jours",
        "un an",
    ] {
        assert!(body.contains(expected), "missing « {expected} »");
    }
    assert!(
        !body.contains("90 jours"),
        "invitations expire after 14 days now"
    );
}

#[sqlx::test]
async fn notice_says_when_no_controller_is_named_yet(db: PgPool) {
    support::community(&db, "demo").await;
    let reply = get(&app(&db), "demo", "/privacy", None).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.contains("n'a pas encore été désigné"));
}

#[sqlx::test]
async fn unknown_community_has_no_notice(db: PgPool) {
    let reply = get(&app(&db), "nowhere", "/privacy", None).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}
