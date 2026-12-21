//! Validating (CS) or withdrawing (author) a pending subject.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_empty, send_queued_emails, sign_in};
use uuid::Uuid;

struct Building {
    community: support::Community,
    app: Router,
    author: Uuid,
    neighbour: Uuid,
    cs: Uuid,
    subject: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let author = support::owner(db, community.id, "author@example.test").await;
    let neighbour = support::owner(db, community.id, "neighbour@example.test").await;
    let cs = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    let subject =
        support::public_subject(db, community.id, author, "Interphone du hall", 1, false).await;
    Building {
        community,
        app: app(db),
        author,
        neighbour,
        cs,
        subject,
    }
}

impl Building {
    async fn act(&self, db: &PgPool, who: Uuid, action: &str) -> Reply {
        let cookie = sign_in(db, who).await;
        post_empty(
            &self.app,
            "demo",
            &format!("/subjects/{}/{action}", self.subject),
            &cookie,
        )
        .await
    }

    async fn status(&self, db: &PgPool) -> String {
        sqlx::query_scalar("select status::text from subjects where id = $1")
            .bind(self.subject)
            .fetch_one(db)
            .await
            .unwrap()
    }
}

#[sqlx::test]
async fn a_cs_member_validates_and_every_member_is_told(db: PgPool) {
    let building = building(&db).await;
    let reply = building.act(&db, building.cs, "validate").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(building.status(&db).await, "open");
    let (opened_by, opened): (Uuid, bool) = sqlx::query_as(
        "select opened_by_membership_id, opened_at is not null from subjects where id = $1",
    )
    .bind(building.subject)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((opened_by, opened), (building.cs, true));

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
                "author@example.test".to_owned(),
                "Votre sujet est ouvert : « Interphone du hall »".to_owned()
            ),
            (
                "cs@example.test".to_owned(),
                "Nouveau sujet : « Interphone du hall »".to_owned()
            ),
            (
                "neighbour@example.test".to_owned(),
                "Nouveau sujet : « Interphone du hall »".to_owned()
            ),
        ]
    );

    let neighbour = sign_in(&db, building.neighbour).await;
    let page = get(
        &building.app,
        "demo",
        &format!("/subjects/{}", building.subject),
        Some(&neighbour),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "visible to all once open");
}

#[sqlx::test]
async fn validating_twice_sends_nothing_more(db: PgPool) {
    let building = building(&db).await;
    building.act(&db, building.cs, "validate").await;
    send_queued_emails(&db).await;
    let again = building.act(&db, building.cs, "validate").await;
    assert_eq!(again.status, StatusCode::SEE_OTHER);
    assert!(send_queued_emails(&db).await.is_empty());
    let events: i64 =
        sqlx::query_scalar("select count(*) from subject_events where kind = 'validated'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(events, 1);
}

#[sqlx::test]
async fn a_member_outside_the_cs_cannot_validate(db: PgPool) {
    let building = building(&db).await;
    let reply = building.act(&db, building.author, "validate").await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(building.status(&db).await, "pending");
}

#[sqlx::test]
async fn a_cs_member_does_not_validate_their_own_subject_unless_alone(db: PgPool) {
    let building = building(&db).await;
    let own = support::public_subject(
        &db,
        building.community.id,
        building.cs,
        "Mon sujet",
        1,
        false,
    )
    .await;
    let cookie = sign_in(&db, building.cs).await;
    let page = get(
        &building.app,
        "demo",
        &format!("/subjects/{own}"),
        Some(&cookie),
    )
    .await;
    assert!(
        page.body.contains("/validate"),
        "alone on the CS: may validate"
    );

    let other = support::owner(&db, building.community.id, "other-cs@example.test").await;
    support::cs_mandate(&db, &building.community, other)
        .await
        .unwrap();
    let page = get(
        &building.app,
        "demo",
        &format!("/subjects/{own}"),
        Some(&cookie),
    )
    .await;
    assert!(!page.body.contains("/validate"));
    let reply = post_empty(
        &building.app,
        "demo",
        &format!("/subjects/{own}/validate"),
        &cookie,
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn the_author_withdraws_while_pending_only(db: PgPool) {
    let building = building(&db).await;
    let stranger = building.act(&db, building.neighbour, "withdraw").await;
    assert_eq!(
        stranger.status,
        StatusCode::NOT_FOUND,
        "a hidden subject is not confirmed"
    );
    assert_eq!(
        building.act(&db, building.cs, "withdraw").await.status,
        StatusCode::FORBIDDEN
    );
    let reply = building.act(&db, building.author, "withdraw").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(building.status(&db).await, "withdrawn");
    assert!(send_queued_emails(&db).await.is_empty(), "no email");
    let closed: bool =
        sqlx::query_scalar("select closed_at is not null from subjects where id = $1")
            .bind(building.subject)
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(closed);
}

#[sqlx::test]
async fn an_open_subject_can_no_longer_be_withdrawn(db: PgPool) {
    let building = building(&db).await;
    building.act(&db, building.cs, "validate").await;
    let reply = building.act(&db, building.author, "withdraw").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(building.status(&db).await, "open");
    let cookie = sign_in(&db, building.author).await;
    let page = get(
        &building.app,
        "demo",
        &format!("/subjects/{}", building.subject),
        Some(&cookie),
    )
    .await;
    assert!(!page.body.contains("/withdraw"));
}
