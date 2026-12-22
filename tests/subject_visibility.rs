//! Who may see a subject (0044): the rule is written once, in the SQL
//! function `can_see_subject`, which every query uses.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use sqlx::PgPool;
use uuid::Uuid;

async fn can_see(db: &PgPool, subject: Uuid, member: Uuid, is_cs: bool) -> bool {
    sqlx::query_scalar("select can_see_subject($1, $2, $3)")
        .bind(subject)
        .bind(member)
        .bind(is_cs)
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn the_rule_covers_every_kind_of_subject_and_viewer(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let author = support::owner(&db, community.id, "alice@example.test").await;
    let participant = support::owner(&db, community.id, "bob@example.test").await;
    let other = support::owner(&db, community.id, "carol@example.test").await;
    let cs = support::owner(&db, community.id, "dan@example.test").await;
    let public_open = support::public_subject(&db, community.id, author, "Ouvert", 1, true).await;
    let public_pending =
        support::public_subject(&db, community.id, author, "En attente", 1, false).await;
    let private_open =
        support::private_subject(&db, community.id, author, "Privé", &[participant], true).await;
    let private_pending = support::private_subject(
        &db,
        community.id,
        author,
        "Privé en attente",
        &[participant],
        false,
    )
    .await;

    // (subject, viewer, viewer is CS, expected)
    let cases = [
        (public_open, other, false, true),
        (public_open, author, false, true),
        (public_pending, author, false, true),
        (public_pending, cs, true, true),
        (public_pending, other, false, false),
        (private_open, author, false, true),
        (private_open, participant, false, true),
        (private_open, cs, true, true),
        (private_open, other, false, false),
        (private_pending, participant, false, false),
        (private_pending, author, false, true),
        (private_pending, cs, true, true),
    ];
    for (index, (subject, viewer, is_cs, expected)) in cases.into_iter().enumerate() {
        assert_eq!(
            can_see(&db, subject, viewer, is_cs).await,
            expected,
            "case {index}"
        );
    }
    assert!(
        !can_see(&db, Uuid::nil(), author, true).await,
        "no such subject"
    );
}
