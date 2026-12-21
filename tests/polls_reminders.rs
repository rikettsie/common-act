//! Vote reminders (0028): the day before the last day, at 9:00 in Paris,
//! the members of households that have not voted get email 07 with a new
//! personal link.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use common_act::jobs::sweeper::queue_vote_reminders;
use sqlx::PgPool;
use support::web::send_queued_emails;
use time::OffsetDateTime;
use uuid::Uuid;

/// Alice (300, co-member Ana) has not voted; Bob (200) voted. The last
/// day to vote is ten days ahead.
struct Building {
    community: support::Community,
    alice: Uuid,
    poll: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    support::co_member(db, community.id, alice, "ana@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let subject = support::public_subject(db, community.id, alice, "Interphone", 1, true).await;
    let poll = support::poll(db, community.id, subject, alice)
        .await
        .unwrap();
    set_last_day(db, poll, 10).await;
    support::elector(db, community.id, poll, alice, 300).await;
    support::elector(db, community.id, poll, bob, 200).await;
    support::vote(db, community.id, poll, bob, bob)
        .await
        .unwrap();
    Building {
        community,
        alice,
        poll,
    }
}

/// Makes the last day to vote `days` from today in Paris.
async fn set_last_day(db: &PgPool, poll: Uuid, days: i32) {
    sqlx::query(
        "update polls set deadline =
             (((now() at time zone 'Europe/Paris')::date + $2 + 1)::timestamp
              at time zone 'Europe/Paris')
         where id = $1",
    )
    .bind(poll)
    .bind(days)
    .execute(db)
    .await
    .unwrap();
}

/// The day before the last day, at `time` in Paris.
async fn day_before_last(db: &PgPool, poll: Uuid, time: &str) -> OffsetDateTime {
    sqlx::query_scalar(
        "select ((((deadline at time zone 'Europe/Paris')::date - 2)::timestamp + $2::time)
                 at time zone 'Europe/Paris')
         from polls where id = $1",
    )
    .bind(poll)
    .bind(time)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn sweep(db: &PgPool, at: OffsetDateTime) -> u64 {
    let mut conn = db.acquire().await.unwrap();
    queue_vote_reminders(&mut conn, at).await.unwrap()
}

#[sqlx::test]
async fn households_that_have_not_voted_are_reminded_at_nine_the_day_before(db: PgPool) {
    let building = building(&db).await;
    assert_eq!(
        sweep(&db, day_before_last(&db, building.poll, "08:59").await).await,
        0
    );
    assert_eq!(
        sweep(&db, day_before_last(&db, building.poll, "09:00").await).await,
        2,
        "Alice and Ana, not Bob, whose household voted"
    );
    assert_eq!(
        sweep(&db, day_before_last(&db, building.poll, "09:01").await).await,
        0,
        "once per person"
    );
    let mut emails = send_queued_emails(&db).await;
    emails.sort_by_key(|email| email.to.email.to_string());
    let to: Vec<String> = emails
        .iter()
        .map(|email| email.to.email.to_string())
        .collect();
    assert_eq!(to, ["alice@example.test", "ana@example.test"]);
    let alices = &emails[0];
    assert_eq!(
        alices.subject,
        "Plus que deux jours pour voter : « Interphone »"
    );
    assert!(
        alices.text.contains("1 foyer sur 2 a voté"),
        "{}",
        alices.text
    );
    assert!(
        alices.text.contains("40 % des tantièmes"),
        "{}",
        alices.text
    );
    assert!(alices.text.contains("/vote/"));
    assert!(alices.text.contains("Ne transférez pas"));
    assert!(
        !alices.text.contains("Oui :") && !alices.text.contains("Non :"),
        "no partial results"
    );
}

#[sqlx::test]
async fn the_reminder_link_replaces_the_one_sent_before(db: PgPool) {
    let building = building(&db).await;
    sqlx::query(
        "insert into tokens (token_hash, purpose, user_id, community_id, membership_id, poll_id,
                             expires_at)
         select sha256('ancien'::bytea), 'vote', user_id, community_id, id, $1,
                now() + interval '20 days'
         from memberships where id = $2",
    )
    .bind(building.poll)
    .bind(building.alice)
    .execute(&db)
    .await
    .unwrap();
    sweep(&db, day_before_last(&db, building.poll, "09:00").await).await;
    send_queued_emails(&db).await;
    let (valid, revoked): (i64, i64) = sqlx::query_as(
        "select count(*) filter (where revoked_at is null), count(*) filter (where revoked_at is not null)
         from tokens where purpose = 'vote' and membership_id = $1",
    )
    .bind(building.alice)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((valid, revoked), (1, 1));
}

#[sqlx::test]
async fn nothing_is_sent_if_the_household_voted_meanwhile(db: PgPool) {
    let building = building(&db).await;
    sweep(&db, day_before_last(&db, building.poll, "09:00").await).await;
    support::vote(
        &db,
        building.community.id,
        building.poll,
        building.alice,
        building.alice,
    )
    .await
    .unwrap();
    assert!(send_queued_emails(&db).await.is_empty());
}

#[sqlx::test]
async fn a_pushed_back_deadline_brings_a_new_reminder(db: PgPool) {
    let building = building(&db).await;
    sweep(&db, day_before_last(&db, building.poll, "09:00").await).await;
    set_last_day(&db, building.poll, 15).await;
    assert_eq!(
        sweep(&db, day_before_last(&db, building.poll, "09:00").await).await,
        2
    );
}

#[sqlx::test]
async fn no_reminder_once_the_vote_is_over(db: PgPool) {
    let building = building(&db).await;
    let after: OffsetDateTime =
        sqlx::query_scalar("select deadline + interval '1 minute' from polls where id = $1")
            .bind(building.poll)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(sweep(&db, after).await, 0);
}
