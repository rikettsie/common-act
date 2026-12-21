//! Proposing a subject: it starts pending, and the CS is told (email 04).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send_queued_emails, sign_in};
use uuid::Uuid;

struct Building {
    community: support::Community,
    app: Router,
    author: Uuid,
    cs: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let author = support::owner(db, community.id, "author@example.test").await;
    sqlx::query("update users set first_name = 'Alice', last_name = 'Martin' where email = 'author@example.test'")
        .execute(db)
        .await
        .unwrap();
    let cs = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    Building {
        community,
        app: app(db),
        author,
        cs,
    }
}

async fn propose(
    building: &Building,
    db: &PgPool,
    who: Uuid,
    title: &str,
    description: &str,
) -> Reply {
    let cookie = sign_in(db, who).await;
    post_form(
        &building.app,
        "demo",
        "/subjects/new",
        &cookie,
        &[("title", title), ("description", description)],
    )
    .await
}

#[sqlx::test]
async fn a_proposed_subject_is_pending_and_the_cs_is_told(db: PgPool) {
    let building = building(&db).await;
    let reply = propose(
        &building,
        &db,
        building.author,
        "Interphone du hall",
        "Il tombe en panne.",
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let (id, status, author): (Uuid, String, Uuid) =
        sqlx::query_as("select id, status::text, author_membership_id from subjects")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!((status.as_str(), author), ("pending", building.author));
    assert_eq!(reply.location, Some(format!("/subjects/{id}")));
    let created: i64 = sqlx::query_scalar(
        "select count(*) from subject_events where kind = 'created' and actor_membership_id = $1",
    )
    .bind(building.author)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(created, 1);

    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 1);
    assert_eq!(emails[0].to.email.to_string(), "cs@example.test");
    assert_eq!(emails[0].subject, "À valider : « Interphone du hall »");
    assert!(
        emails[0]
            .text
            .contains("Alice Martin a proposé un nouveau sujet")
    );
    assert!(
        emails[0]
            .text
            .contains(&format!("https://demo.localhost/subjects/{id}"))
    );
    assert!(
        !emails[0].text.contains("Il tombe en panne"),
        "never the description"
    );
}

#[sqlx::test]
async fn a_cs_member_proposing_is_not_told_about_their_own_subject(db: PgPool) {
    let building = building(&db).await;
    propose(
        &building,
        &db,
        building.cs,
        "Repeindre l'escalier",
        "Les murs s'écaillent.",
    )
    .await;
    assert!(send_queued_emails(&db).await.is_empty());
}

#[sqlx::test]
async fn invalid_proposal_keeps_the_input_and_says_why(db: PgPool) {
    let building = building(&db).await;
    let reply = propose(&building, &db, building.author, "  ", "Une description").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Donnez un titre au sujet."));
    assert!(reply.body.contains(">Une description</textarea>"));
    let subjects: i64 = sqlx::query_scalar("select count(*) from subjects")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(subjects, 0);
}

#[sqlx::test]
async fn the_syndic_cannot_propose_and_a_visitor_must_sign_in(db: PgPool) {
    let building = building(&db).await;
    let syndic = support::syndic(&db, building.community.id, "syndic@example.test").await;
    let reply = propose(&building, &db, syndic, "Titre", "Texte").await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    let visitor = get(&building.app, "demo", "/subjects/new", None).await;
    assert_eq!(visitor.status, StatusCode::SEE_OTHER);
}

#[sqlx::test]
async fn a_co_member_can_propose(db: PgPool) {
    let building = building(&db).await;
    let partner = support::co_member(
        &db,
        building.community.id,
        building.author,
        "partner@example.test",
    )
    .await;
    let reply = propose(&building, &db, partner, "Vélos", "Un local à vélos ?").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
}

#[sqlx::test]
async fn the_form_says_the_cs_helps_then_validates_and_the_author_can_edit(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.author).await;
    let page = get(&building.app, "demo", "/subjects/new", Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    for words in [
        "pourra en discuter avec vous pour le préciser",
        "le validera pour",
        "vous pouvez le modifier ou le retirer",
    ] {
        assert!(page.body.contains(words), "{words}");
    }
}
