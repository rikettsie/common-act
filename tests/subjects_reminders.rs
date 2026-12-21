//! The CS is reminded of a pending subject from its second day, once a
//! day from 9:00 in Paris.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use common_act::jobs::sweeper::queue_subject_reminders;
use sqlx::PgPool;
use support::web::send_queued_emails;
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;

/// 10:00 in Paris (winter time) on 21 December 2026.
const MORNING: OffsetDateTime = datetime!(2026-12-21 09:00 UTC);

struct Building {
    community: support::Community,
    author: Uuid,
    cs: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let author = support::owner(db, community.id, "author@example.test").await;
    let cs = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    Building {
        community,
        author,
        cs,
    }
}

/// A pending subject created `days` days before `MORNING`.
async fn pending_since(db: &PgPool, building: &Building, author: Uuid, days: i64) -> Uuid {
    let subject =
        support::public_subject(db, building.community.id, author, "Interphone", 0, false).await;
    sqlx::query("update subjects set created_at = $2 where id = $1")
        .bind(subject)
        .bind(MORNING - time::Duration::days(days))
        .execute(db)
        .await
        .unwrap();
    subject
}

async fn sweep(db: &PgPool, at: OffsetDateTime) -> u64 {
    let mut conn = db.acquire().await.unwrap();
    queue_subject_reminders(&mut conn, at).await.unwrap()
}

#[sqlx::test]
async fn a_subject_pending_for_two_days_is_reminded_to_the_cs(db: PgPool) {
    let building = building(&db).await;
    pending_since(&db, &building, building.author, 2).await;
    assert_eq!(sweep(&db, MORNING).await, 1);
    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 1);
    assert_eq!(emails[0].to.email.to_string(), "cs@example.test");
    assert_eq!(
        emails[0].subject,
        "Rappel : sujet en attente depuis 2 jours"
    );
}

#[sqlx::test]
async fn one_reminder_a_day_however_often_the_sweeper_runs(db: PgPool) {
    let building = building(&db).await;
    pending_since(&db, &building, building.author, 3).await;
    assert_eq!(sweep(&db, MORNING).await, 1);
    assert_eq!(sweep(&db, MORNING + time::Duration::hours(5)).await, 0);
    assert_eq!(
        sweep(&db, MORNING + time::Duration::days(1)).await,
        1,
        "the next day"
    );
}

#[sqlx::test]
async fn no_reminder_before_two_days_or_before_nine(db: PgPool) {
    let building = building(&db).await;
    pending_since(&db, &building, building.author, 1).await;
    assert_eq!(sweep(&db, MORNING).await, 0);
    let early = datetime!(2026-12-23 07:59 UTC); // 8:59 in Paris
    assert_eq!(sweep(&db, early).await, 0);
    assert_eq!(sweep(&db, early + time::Duration::minutes(1)).await, 1);
}

#[sqlx::test]
async fn validated_or_withdrawn_subjects_are_not_reminded(db: PgPool) {
    let building = building(&db).await;
    let subject = pending_since(&db, &building, building.author, 4).await;
    sqlx::query("update subjects set status = 'withdrawn', closed_at = now() where id = $1")
        .bind(subject)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(sweep(&db, MORNING).await, 0);
}

#[sqlx::test]
async fn the_author_is_left_out_unless_alone_on_the_cs(db: PgPool) {
    let building = building(&db).await;
    pending_since(&db, &building, building.cs, 2).await;
    assert_eq!(sweep(&db, MORNING).await, 1, "alone on the CS: reminded");
    let other = support::owner(&db, building.community.id, "other@example.test").await;
    support::cs_mandate(&db, &building.community, other)
        .await
        .unwrap();
    let next_day = MORNING + time::Duration::days(1);
    assert_eq!(sweep(&db, next_day).await, 1, "only the other CS member");
}
