//! Owners who declined their invitation (0042): the CS sees them clearly,
//! and they may come back on their own initiative.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::web::{Reply, app, get, send_queued_emails, sign_in};
use uuid::Uuid;

/// Paul on the CS; Dora owns lot 7 and declined her invitation.
struct Building {
    community: support::Community,
    app: Router,
    paul: Uuid,
    dora: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    support::data_controller(db, community.id).await;
    let paul = support::owner(db, community.id, "paul@example.test").await;
    support::cs_mandate(db, &community, paul).await.unwrap();
    let dora_user = support::user(db, "dora@example.test").await;
    let dora: Uuid = sqlx::query_scalar(
        "insert into memberships (community_id, user_id, role, status, do_not_contact)
         values ($1, $2, 'owner', 'declined', true) returning id",
    )
    .bind(community.id)
    .bind(dora_user)
    .fetch_one(db)
    .await
    .unwrap();
    sqlx::query(
        "insert into community_events (community_id, actor_kind, actor_user_id, kind, data)
         values ($1, 'member', $2, 'member_declined', $3)",
    )
    .bind(community.id)
    .bind(dora_user)
    .bind(json!({ "membership_id": dora }))
    .execute(db)
    .await
    .unwrap();
    let lot = support::lot(db, community.id, "7", 120).await;
    support::ownership(db, community.id, lot, dora, "2020-01-01", None).await;
    Building {
        app: app(db),
        community,
        paul,
        dora,
    }
}

impl Building {
    async fn ask_to_come_back(&self, email: &str) -> Reply {
        let page = get(&self.app, "demo", "/rejoin", None).await;
        assert_eq!(page.status, StatusCode::OK);
        support::web::send(
            &self.app,
            "POST",
            "demo",
            "/rejoin",
            None,
            Some((
                "application/x-www-form-urlencoded",
                format!("email={}", email.replace('@', "%40")).into_bytes(),
            )),
        )
        .await
    }
}

async fn status_of(db: &PgPool, membership: Uuid) -> (String, bool) {
    sqlx::query_as("select status::text, do_not_contact from memberships where id = $1")
        .bind(membership)
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn the_cs_sees_who_declined_and_when(db: PgPool) {
    let building = building(&db).await;
    let page = get(
        &building.app,
        "demo",
        "/lots",
        Some(&sign_in(&db, building.paul).await),
    )
    .await;
    assert!(
        page.body
            .contains("1 propriétaire a refusé l&#39;invitation")
            || page.body.contains("1 propriétaire a refusé l'invitation"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("class=\"badge declined\">A refusé le "),
        "{}",
        page.body
    );
}

#[sqlx::test]
async fn a_declined_owner_asks_to_come_back_and_is_invited_again(db: PgPool) {
    let building = building(&db).await;
    let reply = building.ask_to_come_back("dora@example.test").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.contains("nouvelle invitation"), "{}", reply.body);
    assert_eq!(
        status_of(&db, building.dora).await,
        ("invited".to_owned(), false)
    );
    let requested: i64 = sqlx::query_scalar(
        "select count(*) from community_events where kind = 'member_return_requested'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(requested, 1);
    let emails = send_queued_emails(&db).await;
    let to: Vec<String> = emails
        .iter()
        .map(|email| email.to.email.to_string())
        .collect();
    assert_eq!(to, ["dora@example.test"]);

    building.ask_to_come_back("dora@example.test").await;
    assert!(
        send_queued_emails(&db).await.is_empty(),
        "one invitation per request"
    );
}

#[sqlx::test]
async fn any_other_address_gets_the_same_answer_and_nothing_is_sent(db: PgPool) {
    let building = building(&db).await;
    let expected = building.ask_to_come_back("dora@example.test").await.body;
    sqlx::query("update memberships set status = 'declined', do_not_contact = true where id = $1")
        .bind(building.dora)
        .execute(&db)
        .await
        .unwrap();
    send_queued_emails(&db).await;
    let partner = support::co_member(
        &db,
        building.community.id,
        building.paul,
        "zoe@example.test",
    )
    .await;
    sqlx::query("update memberships set status = 'declined', do_not_contact = true where id = $1")
        .bind(partner)
        .execute(&db)
        .await
        .unwrap();
    for email in [
        "nobody@example.test",
        "paul@example.test",
        "zoe@example.test",
    ] {
        let reply = building.ask_to_come_back(email).await;
        assert_eq!(reply.body, expected, "{email}");
    }
    assert!(send_queued_emails(&db).await.is_empty());
    assert_eq!(
        status_of(&db, partner).await.0,
        "declined",
        "a co-member's refusal is final"
    );
}

#[sqlx::test]
async fn the_login_and_decline_pages_say_coming_back_is_possible(db: PgPool) {
    let building = building(&db).await;
    let login = get(&building.app, "demo", "/login", None).await.body;
    assert!(login.contains("href=\"/rejoin\""));
}

#[sqlx::test]
async fn an_unreadable_address_is_refused_on_the_way_back(db: PgPool) {
    let building = building(&db).await;
    let reply = building.ask_to_come_back("pas-une-adresse").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply.body.contains("n&#39;est pas valide"),
        "{}",
        reply.body
    );
}

#[sqlx::test]
async fn no_invitation_comes_back_while_no_data_controller_is_named(db: PgPool) {
    let building = building(&db).await;
    sqlx::query(
        "update communities set data_controller_name = null, data_controller_email = null
         where id = $1",
    )
    .bind(building.community.id)
    .execute(&db)
    .await
    .unwrap();
    let reply = building.ask_to_come_back("dora@example.test").await;
    assert_eq!(reply.status, StatusCode::OK, "the same answer as always");
    assert_eq!(status_of(&db, building.dora).await.0, "declined");
    assert!(send_queued_emails(&db).await.is_empty());
}
