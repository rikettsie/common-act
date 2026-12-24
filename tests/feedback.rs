//! Feedback to the Common Act team (0045): a signed-in person sends a
//! problem or an idea from the footer link; the operator gets it by email
//! with a Reply-To; five a day at most; kept a year; unlinked from its
//! author when their account is erased.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use std::sync::Arc;

use axum::http::StatusCode;
use common_act::config::Config;
use common_act::jobs::runner::AppJobRunner;
use common_act::jobs::sweeper::sweep_once;
use common_act::jobs::worker::{WorkerSettings, process_next};
use common_act::links::Links;
use common_act::mail::fake::FakeMailer;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send_queued_emails, sign_in};
use uuid::Uuid;

async fn send(db: &PgPool, member: Uuid, form: &[(&str, &str)]) -> Reply {
    let cookie = sign_in(db, member).await;
    post_form(&app(db), "demo", "/feedback", &cookie, form).await
}

async fn messages(db: &PgPool) -> i64 {
    sqlx::query_scalar("select count(*) from feedback_messages")
        .fetch_one(db)
        .await
        .unwrap()
}

const IDEA: &[(&str, &str)] = &[
    ("kind", "idea"),
    ("body", "Pouvoir trier les sujets par date de vote."),
    ("from", "/subjects"),
];

#[sqlx::test]
async fn signed_in_people_find_the_link_in_the_footer(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    let cookie = sign_in(&db, alice).await;
    let page = get(&app(&db), "demo", "/subjects", Some(&cookie)).await;
    assert!(page.body.contains(r#"href="/feedback""#));
    assert!(page.body.contains("Une idée ? Un problème ?"));
    let visitor = get(&app(&db), "demo", "/login", None).await;
    assert!(!visitor.body.contains(r#"href="/feedback""#));

    let form = get(&app(&db), "demo", "/feedback", Some(&cookie)).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(form.body.contains("pas au conseil syndical"));
    assert!(form.body.contains("vous répondre"));
    assert!(
        form.body.contains("name=\"from\" maxlength=\"200\""),
        "the page is a field the person may correct"
    );
}

#[sqlx::test]
async fn a_message_reaches_the_operator_with_a_reply_to(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;

    let reply = send(&db, alice, IDEA).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(reply.body.contains("Merci"));
    assert_eq!(messages(&db).await, 1);

    let sent = send_queued_emails(&db).await;
    assert_eq!(sent.len(), 1);
    let email = &sent[0];
    assert_eq!(email.to.email.to_string(), "ops@example.test");
    assert_eq!(email.reply_to.len(), 1);
    assert_eq!(email.reply_to[0].email.to_string(), "alice@example.test");
    for expected in [
        "Une idée",
        "trier les sujets",
        "/subjects",
        "demo",
        "copropriétaire",
    ] {
        assert!(
            email.text.contains(expected),
            "missing « {expected} »: {}",
            email.text
        );
    }
}

#[sqlx::test]
async fn the_syndic_may_send_feedback_too(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let syndic = support::syndic(&db, community.id, "syndic@example.test").await;
    let reply = send(&db, syndic, IDEA).await;
    assert_eq!(reply.status, StatusCode::OK);
    let sent = send_queued_emails(&db).await;
    assert!(sent[0].text.contains("Syndic"), "{}", sent[0].text);
}

#[sqlx::test]
async fn a_refused_message_comes_back_with_what_was_typed(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    let short = send(&db, alice, &[("kind", "problem"), ("body", "Bug")]).await;
    assert_eq!(short.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(short.body.contains("Bug"), "the draft stays");
    let no_kind = send(&db, alice, &[("body", "Un message assez long.")]).await;
    assert_eq!(no_kind.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(no_kind.body.contains("Un message assez long."));
    let too_long = "x".repeat(201);
    let long_page = send(
        &db,
        alice,
        &[
            ("kind", "other"),
            ("body", "Un message assez long."),
            ("from", too_long.as_str()),
        ],
    )
    .await;
    assert_eq!(long_page.status, StatusCode::UNPROCESSABLE_ENTITY);
    let typed = send(
        &db,
        alice,
        &[
            ("kind", "other"),
            ("body", "Un message assez long."),
            ("from", "  la page des votes  "),
        ],
    )
    .await;
    assert_eq!(typed.status, StatusCode::OK);
    let from: Option<String> = sqlx::query_scalar("select from_path from feedback_messages")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(
        from.as_deref(),
        Some("la page des votes"),
        "the page as typed"
    );
    assert_eq!(messages(&db).await, 1);
}

#[sqlx::test]
async fn five_messages_a_day_at_most(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    for _ in 0..5 {
        assert_eq!(send(&db, alice, IDEA).await.status, StatusCode::OK);
    }
    let sixth = send(&db, alice, IDEA).await;
    assert_eq!(sixth.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(sixth.body.contains("plus tard"));
    assert_eq!(messages(&db).await, 5);
}

#[sqlx::test]
async fn without_an_operator_address_nothing_is_sent(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    send(&db, alice, IDEA).await;
    let config = Config::from_lookup(|name| {
        (name == "DATABASE_URL").then(|| "postgres://unused/none".to_owned())
    })
    .unwrap();
    let mailer = Arc::new(FakeMailer::default());
    let runner = Arc::new(AppJobRunner::new(
        db.clone(),
        Arc::clone(&mailer),
        Links::from_config(&config),
    ));
    while process_next(&db, &runner, "test", &WorkerSettings::default())
        .await
        .unwrap()
    {}
    assert!(mailer.sent().is_empty());
    assert_eq!(messages(&db).await, 1, "the message stays in the database");
}

#[sqlx::test]
async fn messages_are_kept_a_year(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    send(&db, alice, IDEA).await;
    sqlx::query(
        "insert into feedback_messages (community_id, membership_id, kind, body, created_at)
         values ($1, $2, 'idea', 'Une vieille idée, oubliée.', now() - interval '366 days')",
    )
    .bind(community.id)
    .bind(alice)
    .execute(&db)
    .await
    .unwrap();
    sweep_once(&db).await.unwrap();
    assert_eq!(messages(&db).await, 1, "only the old one is purged");
}

#[sqlx::test]
async fn an_erased_account_leaves_its_messages_unsigned(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    send(&db, alice, IDEA).await;
    let cookie = sign_in(&db, alice).await;
    let erased = post_form(&app(&db), "demo", "/account/delete", &cookie, &[]).await;
    assert_eq!(erased.status, StatusCode::OK);
    let (author, body): (Option<Uuid>, String) =
        sqlx::query_as("select membership_id, body from feedback_messages")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(author, None);
    assert!(body.contains("trier les sujets"));
}
