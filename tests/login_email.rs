//! The `email.login_link` job: a fresh link per send, old links revoked,
//! nothing sent to someone who is no longer a member.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use std::sync::Arc;

use common_act::config::Config;
use common_act::jobs::job::{Job, LoginLinkEmail, enqueue_job};
use common_act::jobs::runner::AppJobRunner;
use common_act::jobs::worker::{WorkerSettings, process_next};
use common_act::links::Links;
use common_act::mail::fake::FakeMailer;
use common_act::security::token::SecretToken;
use sqlx::PgPool;
use uuid::Uuid;

const LINK_PREFIX: &str = "https://demo.localhost/connexion/lien/";

struct Setup {
    runner: Arc<AppJobRunner<FakeMailer>>,
    mailer: Arc<FakeMailer>,
    job: Job,
    owner: Uuid,
}

async fn setup(db: &PgPool) -> Setup {
    let community = support::community(db, "demo").await;
    let owner = support::owner(db, community.id, "owner@demo.test").await;
    let user_id: Uuid = sqlx::query_scalar("select user_id from memberships where id = $1")
        .bind(owner)
        .fetch_one(db)
        .await
        .unwrap();
    let config = Config::from_lookup(|name| match name {
        "DATABASE_URL" => Some("postgres://unused/none".to_owned()),
        _ => None,
    })
    .unwrap();
    let mailer = Arc::new(FakeMailer::default());
    let runner = Arc::new(AppJobRunner::new(
        db.clone(),
        Arc::clone(&mailer),
        Links::from_config(&config),
    ));
    let job = Job::LoginLinkEmail(LoginLinkEmail {
        user_id: user_id.to_string().parse().unwrap(),
        community_id: community.id.to_string().parse().unwrap(),
    });
    Setup {
        runner,
        mailer,
        job,
        owner,
    }
}

async fn run_job(db: &PgPool, setup: &Setup) {
    enqueue_job(db, &setup.job, None).await.unwrap();
    assert!(
        process_next(db, &setup.runner, "test", &WorkerSettings::default())
            .await
            .unwrap()
    );
}

fn token_in(text: &str) -> SecretToken {
    let start = text.find(LINK_PREFIX).expect("login link in the email") + LINK_PREFIX.len();
    SecretToken::parse(&text[start..start + 64]).expect("well-formed token")
}

async fn token_state(db: &PgPool, token: &SecretToken) -> (bool, bool) {
    sqlx::query_as(
        "select revoked_at is not null, expires_at between now() + interval '14 minutes'
                                                    and now() + interval '15 minutes'
         from tokens where token_hash = $1 and purpose = 'login'",
    )
    .bind(token.hash().as_bytes())
    .fetch_one(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn login_link_is_emailed_and_only_its_hash_is_stored(db: PgPool) {
    let setup = setup(&db).await;
    run_job(&db, &setup).await;

    let sent = setup.mailer.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to.email.to_string(), "owner@demo.test");
    let token = token_in(&sent[0].text);
    assert_eq!(
        token_state(&db, &token).await,
        (false, true),
        "live, valid 15 minutes"
    );

    let stored_in_clear: i64 =
        sqlx::query_scalar("select count(*) from jobs where payload::text like '%' || $1 || '%'")
            .bind(token.expose())
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(
        stored_in_clear, 0,
        "the token must never sit in the job queue"
    );
}

#[sqlx::test]
async fn new_link_revokes_the_previous_one(db: PgPool) {
    let setup = setup(&db).await;
    run_job(&db, &setup).await;
    run_job(&db, &setup).await;

    let sent = setup.mailer.sent();
    let (first, second) = (token_in(&sent[0].text), token_in(&sent[1].text));
    assert_ne!(first, second);
    assert!(token_state(&db, &first).await.0, "first link revoked");
    assert!(!token_state(&db, &second).await.0, "second link live");
}

#[sqlx::test]
async fn removed_member_gets_no_link(db: PgPool) {
    let setup = setup(&db).await;
    sqlx::query("update memberships set status = 'removed', removed_at = now() where id = $1")
        .bind(setup.owner)
        .execute(&db)
        .await
        .unwrap();
    run_job(&db, &setup).await;
    assert!(setup.mailer.sent().is_empty());
}
