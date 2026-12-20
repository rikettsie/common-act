//! One reminder, 10 days after an unanswered invitation, and never more.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use common_act::jobs::sweeper::{SweepOutcome, sweep_once};
use sqlx::PgPool;
use support::web::{app, post_empty, send, send_queued_emails, sign_in};
use uuid::Uuid;

/// Alice, owner of lot 12, invited (email sent) `days_ago` days ago.
async fn invited_days_ago(db: &PgPool, days_ago: i32) -> (Uuid, String) {
    let community = support::community(db, "demo").await;
    support::data_controller(db, community.id).await;
    let cs = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    let alice = support::listed_owner(db, community.id, "alice@example.test").await;
    let flat = support::lot(db, community.id, "12", 420).await;
    support::ownership(db, community.id, flat, alice, "2020-01-01", None).await;
    let cookie = sign_in(db, cs).await;
    post_empty(
        &app(db),
        "demo",
        &format!("/owners/{alice}/invite"),
        &cookie,
    )
    .await;
    let email = send_queued_emails(db).await.pop().expect("the invitation");
    let token = token_in(&email.text);
    sqlx::query(
        "update memberships set invited_at = now() - make_interval(days => $2) where id = $1",
    )
    .bind(alice)
    .bind(days_ago)
    .execute(db)
    .await
    .unwrap();
    (alice, token)
}

fn token_in(text: &str) -> String {
    let marker = "/invitation/";
    let start = text.find(marker).unwrap() + marker.len();
    text[start..start + 64].to_owned()
}

async fn reminders_queued(db: &PgPool) -> u64 {
    match sweep_once(db).await.unwrap() {
        SweepOutcome::Swept(report) => report.invitation_reminders,
        SweepOutcome::Skipped => panic!("the sweep was skipped"),
    }
}

#[sqlx::test]
async fn unanswered_invitation_is_reminded_once_with_a_new_link(db: PgPool) {
    let (alice, first_token) = invited_days_ago(&db, 10).await;
    assert_eq!(reminders_queued(&db).await, 1);
    assert_eq!(reminders_queued(&db).await, 0, "never twice");

    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 1);
    assert!(emails[0].subject.starts_with("Rappel : Invitation"));
    let new_token = token_in(&emails[0].text);
    assert_ne!(new_token, first_token);

    let app = app(&db);
    let join = |token: String| {
        let app = app.clone();
        async move {
            send(
                &app,
                "POST",
                "demo",
                &format!("/invitation/{token}"),
                None,
                Some((
                    "application/x-www-form-urlencoded",
                    b"privacy_read=yes".to_vec(),
                )),
            )
            .await
            .status
        }
    };
    assert_eq!(
        join(first_token).await,
        StatusCode::NOT_FOUND,
        "the old link is revoked"
    );
    assert_eq!(join(new_token).await, StatusCode::SEE_OTHER);

    let reminded: bool = sqlx::query_scalar(
        "select invitation_reminded_at is not null from memberships where id = $1",
    )
    .bind(alice)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(reminded);
}

#[sqlx::test]
async fn recent_invitation_is_not_reminded_yet(db: PgPool) {
    invited_days_ago(&db, 9).await;
    assert_eq!(reminders_queued(&db).await, 0);
}

#[sqlx::test]
async fn invitation_older_than_90_days_is_never_reminded(db: PgPool) {
    invited_days_ago(&db, 91).await;
    assert_eq!(reminders_queued(&db).await, 0);
}

#[sqlx::test]
async fn answered_invitations_are_not_reminded(db: PgPool) {
    let (alice, _) = invited_days_ago(&db, 12).await;
    sqlx::query("update memberships set status = 'declined', do_not_contact = true where id = $1")
        .bind(alice)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(reminders_queued(&db).await, 0);
}
