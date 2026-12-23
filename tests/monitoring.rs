//! Monitoring (0039): the operator gets one grouped alert an hour at most
//! about dead, retrying or stalled jobs, without personal data; the check
//! behind the external heartbeat fails when the sweeper is late or emails
//! keep failing; `admin status` sums it all up.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use common_act::jobs::sweeper::sweep_once;
use common_act::mail::fake::FakeMailer;
use common_act::monitoring::{
    Heartbeat, Problem, check, record_heartbeat, send_alert_if_due, status,
};
use lettre::message::Mailbox;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};

fn operator() -> Mailbox {
    "ops@example.test".parse().unwrap()
}

async fn job(db: &PgPool, status: &str, attempts: i32, error: &str, at: OffsetDateTime) {
    sqlx::query(
        "insert into jobs (kind, payload, status, attempts, last_error, run_at, finished_at)
         values ('email.login', '{}', $1::job_status, $2, nullif($3, ''), $4,
                 case when $1 in ('done', 'dead') then $4 end)",
    )
    .bind(status)
    .bind(attempts)
    .bind(error)
    .bind(at)
    .execute(db)
    .await
    .unwrap();
}

#[sqlx::test]
async fn dead_jobs_send_one_grouped_alert_an_hour_without_personal_data(db: PgPool) {
    let now = OffsetDateTime::now_utc();
    let error = "550 rejected for alice@example.test, token abcdefghijklmnopqrstuvwxyz0123456789";
    job(&db, "dead", 8, error, now - Duration::minutes(2)).await;
    job(&db, "dead", 8, error, now - Duration::minutes(1)).await;
    let mailer = FakeMailer::default();

    assert!(
        send_alert_if_due(&db, &mailer, &operator(), now)
            .await
            .unwrap()
    );
    let sent = mailer.sent();
    assert_eq!(sent.len(), 1);
    let alert = &sent[0];
    assert_eq!(alert.to, operator());
    assert!(alert.text.contains("email.login"), "{}", alert.text);
    assert!(alert.text.contains("2 tâches mortes"), "{}", alert.text);
    assert!(alert.text.contains("[adresse]") && alert.text.contains("[jeton]"));
    assert!(!alert.text.contains("alice@") && !alert.text.contains("abcdefghijklmnop"));

    job(&db, "dead", 8, "timeout", now + Duration::minutes(5)).await;
    let later = now + Duration::minutes(10);
    assert!(
        !send_alert_if_due(&db, &mailer, &operator(), later)
            .await
            .unwrap()
    );
    assert_eq!(mailer.sent().len(), 1, "one alert an hour at most");

    let next_hour = now + Duration::minutes(61);
    assert!(
        send_alert_if_due(&db, &mailer, &operator(), next_hour)
            .await
            .unwrap()
    );
    let second = &mailer.sent()[1];
    assert!(
        second.text.contains("1 tâche morte"),
        "only the new one: {}",
        second.text
    );
}

#[sqlx::test]
async fn nothing_wrong_sends_nothing(db: PgPool) {
    let now = OffsetDateTime::now_utc();
    job(&db, "done", 1, "", now - Duration::minutes(1)).await;
    job(&db, "pending", 1, "timeout", now).await;
    let mailer = FakeMailer::default();
    assert!(
        !send_alert_if_due(&db, &mailer, &operator(), now)
            .await
            .unwrap()
    );
    assert!(mailer.sent().is_empty());
}

#[sqlx::test]
async fn retrying_and_stalled_jobs_are_reported(db: PgPool) {
    let now = OffsetDateTime::now_utc();
    job(
        &db,
        "pending",
        3,
        "connection refused",
        now + Duration::minutes(5),
    )
    .await;
    job(&db, "pending", 0, "", now - Duration::minutes(45)).await;
    let mailer = FakeMailer::default();
    assert!(
        send_alert_if_due(&db, &mailer, &operator(), now)
            .await
            .unwrap()
    );
    let text = &mailer.sent()[0].text;
    assert!(text.contains("3 tentatives ou plus"), "{text}");
    assert!(text.contains("45 minutes"), "{text}");
}

#[sqlx::test]
async fn the_heartbeat_check_fails_when_the_sweeper_is_late_or_emails_keep_failing(db: PgPool) {
    let now = OffsetDateTime::now_utc();
    assert_eq!(check(&db, now).await.unwrap(), vec![Problem::SweeperLate]);

    let mut conn = db.acquire().await.unwrap();
    record_heartbeat(&mut conn, Heartbeat::Sweep, now - Duration::minutes(2))
        .await
        .unwrap();
    assert_eq!(check(&db, now).await.unwrap(), vec![]);
    assert_eq!(
        check(&db, now + Duration::minutes(10)).await.unwrap(),
        vec![Problem::SweeperLate]
    );

    job(&db, "dead", 8, "550", now - Duration::hours(2)).await;
    assert_eq!(
        check(&db, now).await.unwrap(),
        vec![],
        "an old death is past"
    );
    job(&db, "dead", 8, "550", now - Duration::minutes(10)).await;
    assert_eq!(
        check(&db, now).await.unwrap(),
        vec![Problem::JobsDying { count: 1 }]
    );
}

#[sqlx::test]
async fn a_sweep_records_its_heartbeat(db: PgPool) {
    sweep_once(&db).await.unwrap();
    let beats: i64 = sqlx::query_scalar("select count(*) from ops_heartbeats where name = 'sweep'")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(beats, 1);
}

#[sqlx::test]
async fn the_status_sums_up_the_queue_the_sweeper_and_the_backup(db: PgPool) {
    let now = OffsetDateTime::now_utc();
    job(&db, "pending", 0, "", now).await;
    job(
        &db,
        "dead",
        8,
        "550 for bob@example.test",
        now - Duration::days(1),
    )
    .await;
    let mut conn = db.acquire().await.unwrap();
    record_heartbeat(&mut conn, Heartbeat::Sweep, now)
        .await
        .unwrap();

    let shown = status(&db, now).await.unwrap().to_string();
    assert!(shown.contains("pending: 1"), "{shown}");
    assert!(shown.contains("dead: 1"), "{shown}");
    assert!(shown.contains("email.login"), "{shown}");
    assert!(!shown.contains("bob@"), "{shown}");
    assert!(shown.contains("last sweep: 0 min ago"), "{shown}");
    assert!(shown.contains("last backup: never"), "{shown}");
}
