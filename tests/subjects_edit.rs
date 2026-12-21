//! Its author corrects a subject's title and description while it is
//! pending or open.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use serde_json::Value;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, sign_in};
use uuid::Uuid;

async fn edit(db: &PgPool, who: Uuid, subject: Uuid, title: &str, description: &str) -> Reply {
    let cookie = sign_in(db, who).await;
    post_form(
        &app(db),
        "demo",
        &format!("/subjects/{subject}/edit"),
        &cookie,
        &[("title", title), ("description", description)],
    )
    .await
}

async fn setup(db: &PgPool, opened: bool) -> (Uuid, Uuid, Uuid) {
    let community = support::community(db, "demo").await;
    let author = support::owner(db, community.id, "author@example.test").await;
    let neighbour = support::owner(db, community.id, "neighbour@example.test").await;
    let subject = support::public_subject(db, community.id, author, "Interfone", 1, opened).await;
    (author, neighbour, subject)
}

#[sqlx::test]
async fn the_author_corrects_an_open_subject_and_it_says_so(db: PgPool) {
    let (author, neighbour, subject) = setup(&db, true).await;
    let page = get(
        &app(&db),
        "demo",
        &format!("/subjects/{subject}"),
        Some(&sign_in(&db, author).await),
    )
    .await;
    assert!(page.body.contains("Modifier mon sujet"));
    let reply = edit(
        &db,
        author,
        subject,
        "Interphone",
        "Première ligne.\n\nSecond paragraphe.",
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let title: String = sqlx::query_scalar("select title from subjects")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(title, "Interphone");
    let data: Value = sqlx::query_scalar("select data from subject_events where kind = 'edited'")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(
        data["fields"],
        serde_json::json!(["title"]),
        "only the changed field"
    );
    let page = get(
        &app(&db),
        "demo",
        &format!("/subjects/{subject}"),
        Some(&sign_in(&db, neighbour).await),
    )
    .await;
    assert!(page.body.contains("modifié le "));
    assert!(
        !page.body.contains("Modifier mon sujet"),
        "not offered to others"
    );
}

#[sqlx::test]
async fn no_one_else_corrects_it(db: PgPool) {
    let (_, neighbour, subject) = setup(&db, true).await;
    let reply = edit(&db, neighbour, subject, "Autre titre", "Autre texte").await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn a_withdrawn_subject_can_no_longer_be_corrected(db: PgPool) {
    let (author, _, subject) = setup(&db, false).await;
    sqlx::query("update subjects set status = 'withdrawn', closed_at = now()")
        .execute(&db)
        .await
        .unwrap();
    let reply = edit(&db, author, subject, "Interphone", "Texte").await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn an_unchanged_save_records_nothing(db: PgPool) {
    let (author, _, subject) = setup(&db, false).await;
    edit(
        &db,
        author,
        subject,
        "Interfone",
        "Première ligne.\n\nSecond paragraphe.",
    )
    .await;
    let events: i64 =
        sqlx::query_scalar("select count(*) from subject_events where kind = 'edited'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(events, 0);
}

#[sqlx::test]
async fn an_empty_title_is_refused(db: PgPool) {
    let (author, _, subject) = setup(&db, false).await;
    let reply = edit(&db, author, subject, " ", "Texte").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Donnez un titre au sujet."));
}

#[sqlx::test]
async fn the_edit_page_offers_to_cancel_back_to_the_subject(db: PgPool) {
    let (author, _, subject) = setup(&db, true).await;
    let body = get(
        &app(&db),
        "demo",
        &format!("/subjects/{subject}/edit"),
        Some(&sign_in(&db, author).await),
    )
    .await
    .body;
    assert!(body.contains(&format!(
        "<a class=\"button secondary\" href=\"/subjects/{subject}\">Annuler</a>"
    )));
}
