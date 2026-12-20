//! Who sees which subject: the list and a subject's page.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{app, get, sign_in};
use uuid::Uuid;

struct Building {
    community: support::Community,
    app: Router,
    author: Uuid,
    neighbour: Uuid,
    cs: Uuid,
    open: Uuid,
    pending: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let author = support::owner(db, community.id, "author@example.test").await;
    let neighbour = support::owner(db, community.id, "neighbour@example.test").await;
    let cs = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    let open =
        support::public_subject(db, community.id, author, "Interphone du hall", 3, true).await;
    let pending =
        support::public_subject(db, community.id, author, "Vélos dans la cour", 1, false).await;
    Building {
        community,
        app: app(db),
        author,
        neighbour,
        cs,
        open,
        pending,
    }
}

impl Building {
    async fn page(&self, db: &PgPool, viewer: Uuid, subject: Uuid) -> StatusCode {
        let cookie = sign_in(db, viewer).await;
        get(
            &self.app,
            "demo",
            &format!("/subjects/{subject}"),
            Some(&cookie),
        )
        .await
        .status
    }
}

#[sqlx::test]
async fn members_see_open_subjects_but_not_others_pending_ones(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.neighbour).await;
    let list = get(&building.app, "demo", "/subjects", Some(&cookie)).await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(list.body.contains("Interphone du hall"));
    assert!(!list.body.contains("Vélos dans la cour"));
    assert_eq!(
        building.page(&db, building.neighbour, building.open).await,
        StatusCode::OK
    );
    assert_eq!(
        building
            .page(&db, building.neighbour, building.pending)
            .await,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test]
async fn the_author_and_the_cs_see_a_pending_subject(db: PgPool) {
    let building = building(&db).await;
    assert_eq!(
        building.page(&db, building.author, building.pending).await,
        StatusCode::OK
    );
    assert_eq!(
        building.page(&db, building.cs, building.pending).await,
        StatusCode::OK
    );
    let cookie = sign_in(&db, building.cs).await;
    let list = get(&building.app, "demo", "/subjects", Some(&cookie))
        .await
        .body;
    let pending_at = list.find("Vélos dans la cour").unwrap();
    let open_at = list.find("Interphone du hall").unwrap();
    assert!(pending_at < open_at, "pending subjects first for the CS");
}

#[sqlx::test]
async fn the_page_shows_the_subject_and_its_status(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.neighbour).await;
    let page = get(
        &building.app,
        "demo",
        &format!("/subjects/{}", building.open),
        Some(&cookie),
    )
    .await;
    assert!(page.body.contains("<h1>Interphone du hall</h1>"));
    assert!(page.body.contains("<p>Première ligne.</p>"));
    assert!(page.body.contains("<p>Second paragraphe.</p>"));
    assert!(page.body.contains("Ouvert"));
    assert!(page.body.contains("aria-current=\"page\">Sujets</a>"));
}

#[sqlx::test]
async fn a_subject_pending_for_more_than_a_week_is_flagged_overdue(db: PgPool) {
    let building = building(&db).await;
    support::public_subject(
        &db,
        building.community.id,
        building.author,
        "Ancien sujet",
        8,
        false,
    )
    .await;
    let cookie = sign_in(&db, building.cs).await;
    let list = get(&building.app, "demo", "/subjects", Some(&cookie))
        .await
        .body;
    assert_eq!(list.matches("En retard de validation</span>").count(), 1);
}

#[sqlx::test]
async fn the_syndic_and_visitors_see_no_subject(db: PgPool) {
    let building = building(&db).await;
    let syndic = support::syndic(&db, building.community.id, "syndic@example.test").await;
    assert_eq!(
        building.page(&db, syndic, building.open).await,
        StatusCode::NOT_FOUND
    );
    let visitor = get(&building.app, "demo", "/subjects", None).await;
    assert_eq!(visitor.status, StatusCode::SEE_OTHER);
}

#[sqlx::test]
async fn a_subject_of_another_community_is_not_found(db: PgPool) {
    let building = building(&db).await;
    let elsewhere = support::community(&db, "autre").await;
    let stranger = support::owner(&db, elsewhere.id, "stranger@example.test").await;
    let cookie = sign_in(&db, stranger).await;
    let reply = get(
        &building.app,
        "autre",
        &format!("/subjects/{}", building.open),
        Some(&cookie),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}
