//! Adding a lot and correcting its tantièmes from the CS pages.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use common_act::config::Config;
use common_act::jobs::runner::AppJobRunner;
use common_act::jobs::worker::{WorkerSettings, process_next};
use common_act::links::Links;
use common_act::mail::OutgoingEmail;
use common_act::mail::fake::FakeMailer;
use serde_json::Value;
use sqlx::PgPool;
use support::web::{app, get, post_form, sign_in};
use uuid::Uuid;

struct Building {
    author: Uuid,
    cookie: String,
    app: Router,
    /// Lot 12 (420 tantièmes), owned by an owner who has joined.
    flat: Uuid,
    /// Lot 14 (300 tantièmes), owned by an owner still `listed`.
    listed_flat: Uuid,
}

/// Two CS members (the author and another), lot 12 owned by an active
/// owner, lot 14 owned by an owner not invited yet.
async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let author = support::owner(db, community.id, "author@example.test").await;
    let other_cs = support::owner(db, community.id, "other-cs@example.test").await;
    support::cs_mandate(db, &community, author).await.unwrap();
    support::cs_mandate(db, &community, other_cs).await.unwrap();
    sqlx::query("update users set first_name = 'Alice', last_name = 'Martin' where email = 'author@example.test'")
        .execute(db)
        .await
        .unwrap();

    let owner = support::owner(db, community.id, "owner@example.test").await;
    let listed_user = support::user(db, "listed@example.test").await;
    let listed: Uuid = sqlx::query_scalar(
        "insert into memberships (community_id, user_id, role, status, invited_at)
         values ($1, $2, 'owner', 'listed', null) returning id",
    )
    .bind(community.id)
    .bind(listed_user)
    .fetch_one(db)
    .await
    .unwrap();
    let flat = support::lot(db, community.id, "12", 420).await;
    let cellar = support::lot(db, community.id, "C1", 15).await;
    let listed_flat = support::lot(db, community.id, "14", 300).await;
    support::ownership(db, community.id, flat, owner, "2020-01-01", None).await;
    support::ownership(db, community.id, cellar, owner, "2020-01-01", None).await;
    support::ownership(db, community.id, listed_flat, listed, "2020-01-01", None).await;

    let cookie = sign_in(db, author).await;
    Building {
        author,
        cookie,
        app: app(db),
        flat,
        listed_flat,
    }
}

impl Building {
    async fn set_tantiemes(&self, lot: Uuid, value: &str) -> support::web::Reply {
        post_form(
            &self.app,
            "demo",
            &format!("/lots/{lot}/tantiemes"),
            &self.cookie,
            &[("tantiemes", value)],
        )
        .await
    }

    async fn add_lot(&self, number: &str, tantiemes: &str) -> support::web::Reply {
        post_form(
            &self.app,
            "demo",
            "/lots/new",
            &self.cookie,
            &[
                ("number", number),
                ("description", "Cave"),
                ("tantiemes", tantiemes),
            ],
        )
        .await
    }
}

/// Runs every queued job and returns the emails sent.
async fn send_queued_emails(db: &PgPool) -> Vec<OutgoingEmail> {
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
    while process_next(db, &runner, "test", &WorkerSettings::default())
        .await
        .unwrap()
    {}
    mailer.sent()
}

async fn count(db: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

#[sqlx::test]
async fn adding_a_lot_records_it_in_the_history(db: PgPool) {
    let building = building(&db).await;
    let reply = building.add_lot("C7", "12").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location.as_deref(), Some("/lots"));

    let (number, amount): (String, i32) = sqlx::query_as(
        "select l.number, lt.amount from lots l join lot_tantiemes lt on lt.lot_id = l.id
         where l.number = 'C7'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((number.as_str(), amount), ("C7", 12));
    let data: Value =
        sqlx::query_scalar("select data from community_events where kind = 'lot_added'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(data["number"], "C7");
    assert_eq!(data["owner_membership_id"], Value::Null);
}

#[sqlx::test]
async fn existing_lot_number_is_refused(db: PgPool) {
    let building = building(&db).await;
    let reply = building.add_lot("12", "10").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Le lot 12 existe déjà."));
    assert_eq!(count(&db, "select count(*) from lots").await, 3);
}

#[sqlx::test]
async fn invalid_new_lot_lists_every_problem_and_keeps_the_input(db: PgPool) {
    let building = building(&db).await;
    let reply = building.add_lot(" ", "12,5").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Numéro de lot manquant."));
    assert!(reply.body.contains("Tantièmes invalides « 12,5 »"));
    assert!(reply.body.contains("value=\"12,5\""));
}

#[sqlx::test]
async fn correcting_tantiemes_records_old_and_new_values(db: PgPool) {
    let building = building(&db).await;
    let reply = building.set_tantiemes(building.flat, "410").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);

    let (actor, data): (Uuid, Value) = sqlx::query_as(
        "select actor_user_id, data from community_events where kind = 'tantiemes_changed'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    let author_user: Uuid = sqlx::query_scalar("select user_id from memberships where id = $1")
        .bind(building.author)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(actor, author_user);
    assert_eq!(data["number"], "12");
    assert_eq!(data["old"], 420);
    assert_eq!(data["new"], 410);
    assert_eq!(data["total"], 725);
}

#[sqlx::test]
async fn correction_is_emailed_to_the_other_cs_members_and_the_owner(db: PgPool) {
    let building = building(&db).await;
    building.set_tantiemes(building.flat, "410").await;

    let mut emails = send_queued_emails(&db).await;
    emails.sort_by_key(|email| email.to.email.to_string());
    let recipients: Vec<String> = emails
        .iter()
        .map(|email| email.to.email.to_string())
        .collect();
    assert_eq!(recipients, ["other-cs@example.test", "owner@example.test"]);

    let (to_cs, to_owner) = (&emails[0], &emails[1]);
    assert_eq!(to_cs.subject, "Tantièmes modifiés : lot 12");
    assert!(
        to_cs
            .text
            .contains("Alice Martin a modifié les tantièmes généraux du lot 12 : 420 → 410.")
    );
    assert!(to_cs.text.contains("725 tantièmes"));
    assert!(to_owner.text.contains("votre lot 12 : 420 → 410"));
    assert!(
        to_owner
            .text
            .contains("Votre poids de vote est désormais de 425 tantièmes")
    );
}

#[sqlx::test]
async fn owner_not_yet_invited_is_not_emailed(db: PgPool) {
    let building = building(&db).await;
    building.set_tantiemes(building.listed_flat, "310").await;
    let emails = send_queued_emails(&db).await;
    let recipients: Vec<String> = emails
        .iter()
        .map(|email| email.to.email.to_string())
        .collect();
    assert_eq!(recipients, ["other-cs@example.test"]);
}

#[sqlx::test]
async fn unchanged_value_records_nothing(db: PgPool) {
    let building = building(&db).await;
    let reply = building.set_tantiemes(building.flat, "420").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(count(&db, "select count(*) from community_events").await, 0);
    assert_eq!(count(&db, "select count(*) from jobs").await, 0);
}

#[sqlx::test]
async fn invalid_tantiemes_are_refused(db: PgPool) {
    let building = building(&db).await;
    let reply = building.set_tantiemes(building.flat, "0").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Tantièmes invalides"));
    let amount: i32 = sqlx::query_scalar("select amount from lot_tantiemes where lot_id = $1")
        .bind(building.flat)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(amount, 420);
}

#[sqlx::test]
async fn form_shows_the_current_value(db: PgPool) {
    let building = building(&db).await;
    let reply = get(
        &building.app,
        "demo",
        &format!("/lots/{}/tantiemes", building.flat),
        Some(&building.cookie),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(
        reply
            .body
            .contains("Valeur actuelle : 420 tantièmes généraux.")
    );
}

#[sqlx::test]
async fn lot_of_another_community_is_not_found(db: PgPool) {
    let building = building(&db).await;
    let elsewhere = support::community(&db, "autre").await;
    let foreign = support::lot(&db, elsewhere.id, "1", 100).await;
    let reply = building.set_tantiemes(foreign, "50").await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(
        count(&db, "select count(*) from lot_tantiemes where amount = 100").await,
        1
    );
}

#[sqlx::test]
async fn owner_outside_the_cs_cannot_correct_tantiemes(db: PgPool) {
    let building = building(&db).await;
    let owner: Uuid = sqlx::query_scalar(
        "select m.id from memberships m join users u on u.id = m.user_id
         where u.email = 'owner@example.test'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    let cookie = sign_in(&db, owner).await;
    let reply = post_form(
        &building.app,
        "demo",
        &format!("/lots/{}/tantiemes", building.flat),
        &cookie,
        &[("tantiemes", "1")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn the_lot_edit_pages_offer_to_cancel_back_to_the_lots(db: PgPool) {
    let building = building(&db).await;
    for page in ["tantiemes", "owner"] {
        let body = get(
            &building.app,
            "demo",
            &format!("/lots/{}/{page}", building.flat),
            Some(&building.cookie),
        )
        .await
        .body;
        assert!(
            body.contains("<a class=\"button secondary\" href=\"/lots\">Annuler</a>"),
            "{page}"
        );
    }
}
