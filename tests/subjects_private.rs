//! Private subjects (0021): seen only by their author, their participants
//! and the CS; never by other members nor the Syndic.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_empty, post_form, send_queued_emails, sign_in};
use uuid::Uuid;

/// Alice (author), Bob (participant), Carla (outsider), Paul (CS), and the
/// Syndic.
struct Building {
    community: support::Community,
    app: Router,
    alice: Uuid,
    bob: Uuid,
    carla: Uuid,
    paul: Uuid,
    syndic: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let carla = support::owner(db, community.id, "carla@example.test").await;
    let paul = support::owner(db, community.id, "paul@example.test").await;
    support::cs_mandate(db, &community, paul).await.unwrap();
    let syndic = support::syndic(db, community.id, "syndic@example.test").await;
    Building {
        app: app(db),
        community,
        alice,
        bob,
        carla,
        paul,
        syndic,
    }
}

impl Building {
    async fn page(&self, db: &PgPool, who: Uuid, path: &str) -> Reply {
        get(&self.app, "demo", path, Some(&sign_in(db, who).await)).await
    }
}

#[sqlx::test]
async fn an_open_private_subject_is_seen_by_its_author_participants_and_the_cs_only(db: PgPool) {
    let building = building(&db).await;
    let subject = support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Fuite chez le voisin du dessus",
        &[building.bob],
        true,
    )
    .await;
    let path = format!("/subjects/{subject}");
    for who in [building.alice, building.bob, building.paul] {
        let page = building.page(&db, who, &path).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(page.body.contains("Sujet privé"), "{}", page.body);
        let list = building.page(&db, who, "/subjects").await;
        assert!(list.body.contains("Fuite chez le voisin du dessus"));
        assert!(list.body.contains(">Privé<"), "{}", list.body);
    }
    for who in [building.carla, building.syndic] {
        assert_eq!(
            building.page(&db, who, &path).await.status,
            StatusCode::NOT_FOUND
        );
    }
    let list = building.page(&db, building.carla, "/subjects").await;
    assert!(!list.body.contains("Fuite chez le voisin du dessus"));
    assert!(!list.body.contains(">Privé<"));
}

#[sqlx::test]
async fn a_pending_private_subject_is_seen_by_its_author_and_the_cs_only(db: PgPool) {
    let building = building(&db).await;
    let subject = support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Sujet en attente",
        &[building.bob],
        false,
    )
    .await;
    let path = format!("/subjects/{subject}");
    for (who, expected) in [
        (building.alice, StatusCode::OK),
        (building.paul, StatusCode::OK),
        (building.bob, StatusCode::NOT_FOUND),
        (building.carla, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(building.page(&db, who, &path).await.status, expected);
    }
}

#[sqlx::test]
async fn an_outsider_cannot_comment_on_a_private_subject(db: PgPool) {
    let building = building(&db).await;
    let subject = support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Sujet",
        &[building.bob],
        true,
    )
    .await;
    let reply = post_form(
        &building.app,
        "demo",
        &format!("/subjects/{subject}/comments"),
        &sign_in(&db, building.carla).await,
        &[("body", "Je m'invite.")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    let participant = post_form(
        &building.app,
        "demo",
        &format!("/subjects/{subject}/comments"),
        &sign_in(&db, building.bob).await,
        &[("body", "Merci de m'avoir ajouté.")],
    )
    .await;
    assert_eq!(participant.status, StatusCode::SEE_OTHER);
}

#[sqlx::test]
async fn validating_a_private_subject_tells_its_people_without_its_title(db: PgPool) {
    let building = building(&db).await;
    let subject = support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Titre confidentiel",
        &[building.bob],
        false,
    )
    .await;
    let reply = post_empty(
        &building.app,
        "demo",
        &format!("/subjects/{subject}/validate"),
        &sign_in(&db, building.paul).await,
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);

    let mut emails = send_queued_emails(&db).await;
    emails.sort_by_key(|email| email.to.email.to_string());
    let summary: Vec<(String, String)> = emails
        .iter()
        .map(|email| (email.to.email.to_string(), email.subject.clone()))
        .collect();
    assert_eq!(
        summary,
        [
            (
                "alice@example.test".to_owned(),
                "Votre sujet privé est ouvert".to_owned()
            ),
            (
                "bob@example.test".to_owned(),
                "Un sujet privé vous est ouvert".to_owned()
            ),
            (
                "paul@example.test".to_owned(),
                "Un sujet privé vous est ouvert".to_owned()
            ),
        ]
    );
    for email in &emails {
        assert!(!email.text.contains("Titre confidentiel"), "{}", email.text);
        assert!(!email.html.contains("Titre confidentiel"));
    }
}
