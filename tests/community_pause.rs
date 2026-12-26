//! Pausing a community (0051): a paused community sends no email but login
//! links, its sweeper rules are skipped, and it can be read but not changed.
//! Resuming gives open polls back the days they lost.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::body::Body;
use axum::http::header::{COOKIE, HOST, ORIGIN};
use axum::http::{Request, StatusCode};
use common_act::admin::pause::{resume_community, suspend_community};
use common_act::admin::{self, PersonName};
use common_act::jobs::job::{Job, SubjectEmail, enqueue_job};
use common_act::jobs::sweeper::{SweepOutcome, sweep_once};
use lettre::Address;
use sqlx::PgPool;
use support::web::{app, get, post_form, send, send_queued_emails, sign_in};
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN: &str = "admin@example.org";

/// A typed identifier from a row's `Uuid`.
fn id<T: std::str::FromStr<Err: std::fmt::Debug>>(uuid: Uuid) -> T {
    uuid.to_string().parse().unwrap()
}

fn address(email: &str) -> Address {
    email.parse().unwrap()
}

/// The demo community, with Alice as an owner and a platform admin.
struct Building {
    community: support::Community,
    alice: Uuid,
}

async fn building(db: &PgPool) -> Building {
    admin::grant(
        db,
        &address(ADMIN),
        Some(&PersonName {
            first_name: "Ada".to_owned(),
            last_name: "Admin".to_owned(),
        }),
    )
    .await
    .unwrap();
    let community = support::community(db, "demo").await;
    support::data_controller(db, community.id).await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    Building { community, alice }
}

async fn pause(db: &PgPool) {
    suspend_community(db, "demo", &address(ADMIN))
        .await
        .unwrap();
}

/// Queues email 05 (a subject was opened) for Alice.
async fn queue_subject_opened(db: &PgPool, building: &Building) {
    let subject = support::public_subject(
        db,
        building.community.id,
        building.alice,
        "Interphone",
        1,
        true,
    )
    .await;
    let job = Job::SubjectOpenedEmail(SubjectEmail {
        community_id: id(building.community.id),
        subject_id: id(subject),
        recipient: id(building.alice),
    });
    enqueue_job(db, &job, None).await.unwrap();
}

async fn pending_jobs(db: &PgPool) -> i64 {
    sqlx::query_scalar("select count(*) from jobs where status = 'pending'")
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn emails_queued_before_the_pause_are_dropped(db: PgPool) {
    let building = building(&db).await;
    queue_subject_opened(&db, &building).await;
    pause(&db).await;

    assert!(send_queued_emails(&db).await.is_empty());
    assert_eq!(pending_jobs(&db).await, 0, "the job is finished, not kept");
}

#[sqlx::test]
async fn emails_are_sent_again_after_resuming(db: PgPool) {
    let building = building(&db).await;
    pause(&db).await;
    resume_community(&db, "demo", &address(ADMIN))
        .await
        .unwrap();
    queue_subject_opened(&db, &building).await;

    assert_eq!(send_queued_emails(&db).await.len(), 1);
}

#[sqlx::test]
async fn login_links_are_still_sent_while_paused(db: PgPool) {
    building(&db).await;
    pause(&db).await;
    let reply = send(
        &app(&db),
        "POST",
        "demo",
        "/login",
        None,
        Some((
            "application/x-www-form-urlencoded",
            b"email=alice%40example.test".to_vec(),
        )),
    )
    .await;
    assert!(reply.status.is_success() || reply.status.is_redirection());

    let sent = send_queued_emails(&db).await;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].text.contains("/login/link/"));
}

/// A poll of `community` whose deadline passed an hour ago.
async fn overdue_poll(db: &PgPool, community: Uuid, author: Uuid) -> Uuid {
    let subject = support::public_subject(db, community, author, "Toiture", 1, true).await;
    let poll = support::poll(db, community, subject, author).await.unwrap();
    sqlx::query(
        "update polls set opened_at = now() - interval '8 days',
                          deadline = now() - interval '1 hour'
         where id = $1",
    )
    .bind(poll)
    .execute(db)
    .await
    .unwrap();
    poll
}

async fn poll_status(db: &PgPool, poll: Uuid) -> String {
    sqlx::query_scalar("select status::text from polls where id = $1")
        .bind(poll)
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn the_sweeper_leaves_a_paused_community_alone(db: PgPool) {
    let building = building(&db).await;
    let paused_poll = overdue_poll(&db, building.community.id, building.alice).await;
    let other = support::community(&db, "autre").await;
    let bob = support::owner(&db, other.id, "bob@example.test").await;
    let active_poll = overdue_poll(&db, other.id, bob).await;
    let invited = support::listed_owner(&db, building.community.id, "carl@example.test").await;
    sqlx::query(
        "update memberships set status = 'invited', invited_at = now() - interval '11 days'
         where id = $1",
    )
    .bind(invited)
    .execute(&db)
    .await
    .unwrap();
    pause(&db).await;

    assert!(matches!(
        sweep_once(&db).await.unwrap(),
        SweepOutcome::Swept(_)
    ));

    assert_eq!(poll_status(&db, paused_poll).await, "open");
    assert_eq!(poll_status(&db, active_poll).await, "closed");
    let reminded: bool = sqlx::query_scalar(
        "select invitation_reminded_at is not null from memberships where id = $1",
    )
    .bind(invited)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(!reminded, "no invitation reminder while paused");
}

#[sqlx::test]
async fn resuming_gives_open_polls_back_the_days_of_the_pause(db: PgPool) {
    let building = building(&db).await;
    let subject =
        support::public_subject(&db, building.community.id, building.alice, "Cour", 1, true).await;
    let poll = support::poll(&db, building.community.id, subject, building.alice)
        .await
        .unwrap();
    pause(&db).await;
    // The pause began three days ago.
    sqlx::query("update communities set suspended_at = now() - interval '3 days'")
        .execute(&db)
        .await
        .unwrap();
    let before: time::OffsetDateTime =
        sqlx::query_scalar("select deadline from polls where id = $1")
            .bind(poll)
            .fetch_one(&db)
            .await
            .unwrap();

    let outcome = resume_community(&db, "demo", &address(ADMIN))
        .await
        .unwrap();

    let after: time::OffsetDateTime =
        sqlx::query_scalar("select deadline from polls where id = $1")
            .bind(poll)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(outcome.days_given_back, 3);
    assert_eq!(outcome.polls_extended, 1);
    let shift = after - before;
    assert!(
        (shift.whole_hours() - 72).abs() <= 1,
        "three days later, give or take a change of time: {shift}"
    );
    let recorded: i64 = sqlx::query_scalar(
        "select count(*) from subject_events
         where subject_id = $1 and kind = 'poll_deadline_changed' and actor_kind = 'system'",
    )
    .bind(subject)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(
        recorded, 1,
        "the new deadline shows in the subject's history"
    );
}

#[sqlx::test]
async fn pausing_twice_or_resuming_an_active_community_is_refused(db: PgPool) {
    building(&db).await;
    assert!(
        resume_community(&db, "demo", &address(ADMIN))
            .await
            .is_err()
    );
    pause(&db).await;
    assert!(
        suspend_community(&db, "demo", &address(ADMIN))
            .await
            .is_err()
    );
}

#[sqlx::test]
async fn pausing_and_resuming_are_recorded_in_the_community_history(db: PgPool) {
    building(&db).await;
    pause(&db).await;
    resume_community(&db, "demo", &address(ADMIN))
        .await
        .unwrap();
    let kinds: Vec<String> = sqlx::query_scalar(
        "select kind from community_events
         where actor_kind = 'platform_admin' order by id",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(kinds, ["suspended", "resumed"]);
}

#[sqlx::test]
async fn a_paused_community_shows_its_banner(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.alice).await;
    let app = app(&db);
    let before = get(&app, "demo", "/subjects", Some(&cookie)).await;
    assert!(!before.body.contains("est en pause"));

    pause(&db).await;
    let page = get(&app, "demo", "/subjects", Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK, "it can still be read");
    assert!(page.body.contains("Cette copropriété est en pause"));
}

#[sqlx::test]
async fn a_paused_community_refuses_changes(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.alice).await;
    pause(&db).await;

    let reply = post_form(&app(&db), "demo", "/household/digest", &cookie, &[]).await;

    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert!(reply.body.contains("en pause"));
    let digest: bool = sqlx::query_scalar("select digest_enabled from memberships where id = $1")
        .bind(building.alice)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(digest, "the setting did not change");
}

#[sqlx::test]
async fn an_htmx_change_on_a_paused_community_reloads_the_page(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.alice).await;
    pause(&db).await;

    let response = app(&db)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/household/digest")
                .header(HOST, "demo.localhost")
                .header(ORIGIN, "https://demo.localhost")
                .header(COOKIE, cookie)
                .header("hx-request", "true")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(response.headers().get("hx-refresh").unwrap(), "true");
}

#[sqlx::test]
async fn signing_out_still_works_while_paused(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.alice).await;
    pause(&db).await;

    let reply = post_form(&app(&db), "demo", "/logout", &cookie, &[]).await;

    assert!(reply.status.is_redirection(), "{}", reply.status);
}

#[sqlx::test]
async fn the_status_lists_paused_communities(db: PgPool) {
    building(&db).await;
    let now = time::OffsetDateTime::now_utc();
    let before = common_act::monitoring::status(&db, now).await.unwrap();
    assert!(before.to_string().contains("paused communities: none"));

    pause(&db).await;
    let after = common_act::monitoring::status(&db, now).await.unwrap();
    assert!(after.to_string().contains("paused communities: demo"));
}
