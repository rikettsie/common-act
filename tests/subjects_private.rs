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

async fn propose(building: &Building, db: &PgPool, form: &[(&str, &str)]) -> Reply {
    post_form(
        &building.app,
        "demo",
        "/subjects/new",
        &sign_in(db, building.alice).await,
        form,
    )
    .await
}

#[sqlx::test]
async fn proposing_a_private_subject_records_its_participants_and_hides_its_title(db: PgPool) {
    let building = building(&db).await;
    let bob = building.bob.to_string();
    let reply = propose(
        &building,
        &db,
        &[
            ("title", "Titre confidentiel"),
            ("description", "Entre nous."),
            ("visibility", "private"),
            ("participant", &bob),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let (visibility, participants): (String, i64) = sqlx::query_as(
        "select s.visibility::text,
                (select count(*) from subject_participants p where p.subject_id = s.id)
         from subjects s",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((visibility.as_str(), participants), ("private", 1));
    let added: i64 =
        sqlx::query_scalar("select count(*) from subject_events where kind = 'participant_added'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(added, 1);

    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 1, "the CS is told");
    assert_eq!(emails[0].subject, "À valider : un nouveau sujet privé");
    assert!(!emails[0].text.contains("Titre confidentiel"));
}

#[sqlx::test]
async fn participants_are_refused_on_a_public_subject(db: PgPool) {
    let building = building(&db).await;
    let bob = building.bob.to_string();
    let reply = propose(
        &building,
        &db,
        &[
            ("title", "Titre"),
            ("description", "Texte"),
            ("visibility", "public"),
            ("participant", &bob),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("concernent qu"), "{}", reply.body);
}

async fn add(building: &Building, db: &PgPool, who: Uuid, subject: Uuid, person: Uuid) -> Reply {
    post_form(
        &building.app,
        "demo",
        &format!("/subjects/{subject}/participants"),
        &sign_in(db, who).await,
        &[("participant", &person.to_string())],
    )
    .await
}

#[sqlx::test]
async fn someone_added_to_an_open_private_subject_sees_it_and_is_told(db: PgPool) {
    let building = building(&db).await;
    let subject = support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Titre confidentiel",
        &[building.bob],
        true,
    )
    .await;
    let reply = add(&building, &db, building.alice, subject, building.carla).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let page = building
        .page(&db, building.carla, &format!("/subjects/{subject}"))
        .await;
    assert_eq!(page.status, StatusCode::OK);
    let emails = send_queued_emails(&db).await;
    let to: Vec<String> = emails
        .iter()
        .map(|email| email.to.email.to_string())
        .collect();
    assert_eq!(to, ["carla@example.test"]);
    assert_eq!(emails[0].subject, "Un sujet privé vous est ouvert");
}

#[sqlx::test]
async fn the_cs_may_add_participants_but_a_participant_may_not(db: PgPool) {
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
    let by_participant = add(&building, &db, building.bob, subject, building.carla).await;
    assert_eq!(by_participant.status, StatusCode::FORBIDDEN);
    let by_cs = add(&building, &db, building.paul, subject, building.carla).await;
    assert_eq!(by_cs.status, StatusCode::SEE_OTHER);
}

#[sqlx::test]
async fn the_syndic_cannot_be_added_nor_a_stranger_to_the_subject(db: PgPool) {
    let building = building(&db).await;
    let subject = support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Sujet",
        &[],
        true,
    )
    .await;
    let reply = add(&building, &db, building.alice, subject, building.syndic).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    let outsider = add(&building, &db, building.carla, subject, building.bob).await;
    assert_eq!(outsider.status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn no_syndic_response_is_recorded_on_a_private_subject(db: PgPool) {
    let building = building(&db).await;
    let subject = support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Sujet",
        &[],
        true,
    )
    .await;
    let reply = post_form(
        &building.app,
        "demo",
        &format!("/subjects/{subject}/syndic-response"),
        &sign_in(&db, building.paul).await,
        &[("body", "Réponse."), ("received_on", "2026-12-01")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}
