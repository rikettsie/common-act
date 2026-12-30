//! Owners' contact details (0052): the CS sees their addresses on the lots
//! page and corrects a name or an address. A new address moves the owner to
//! that address's account; links and sessions of the old one stop working.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send_queued_emails, sign_in};
use uuid::Uuid;

/// Paul is on the CS; Alice owns lot 12 and has signed in; Bob is listed.
struct Building {
    community: support::Community,
    app: Router,
    paul: Uuid,
    alice: Uuid,
    bob: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    support::data_controller(db, community.id).await;
    let paul = support::owner(db, community.id, "paul@example.test").await;
    support::cs_mandate(db, &community, paul).await.unwrap();
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::listed_owner(db, community.id, "bob@example.test").await;
    let flat = support::lot(db, community.id, "12", 420).await;
    support::ownership(db, community.id, flat, alice, "2020-01-01", None).await;
    let cellar = support::lot(db, community.id, "13", 10).await;
    support::ownership(db, community.id, cellar, bob, "2020-01-01", None).await;
    Building {
        app: app(db),
        community,
        paul,
        alice,
        bob,
    }
}

impl Building {
    async fn edit(&self, db: &PgPool, owner: Uuid, form: &[(&str, &str)]) -> Reply {
        post_form(
            &self.app,
            "demo",
            &format!("/owners/{owner}/edit"),
            &sign_in(db, self.paul).await,
            form,
        )
        .await
    }
}

fn details<'a>(first: &'a str, last: &'a str, email: &'a str) -> [(&'a str, &'a str); 3] {
    [("first_name", first), ("last_name", last), ("email", email)]
}

async fn email_of(db: &PgPool, membership: Uuid) -> String {
    sqlx::query_scalar(
        "select u.email::text from memberships m join users u on u.id = m.user_id where m.id = $1",
    )
    .bind(membership)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn status_of(db: &PgPool, membership: Uuid) -> String {
    sqlx::query_scalar("select status::text from memberships where id = $1")
        .bind(membership)
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn the_cs_sees_owners_addresses_and_a_link_to_correct_them(db: PgPool) {
    let building = building(&db).await;
    let page = get(
        &building.app,
        "demo",
        "/lots",
        Some(&sign_in(&db, building.paul).await),
    )
    .await;
    assert!(
        page.body.contains("mailto:alice@example.test"),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains(&format!("/owners/{}/edit", building.alice))
    );
    assert!(page.body.contains("Enregistrer une mutation"));
    assert!(!page.body.contains("Changer de propriétaire"));
}

#[sqlx::test]
async fn an_owner_outside_the_cs_cannot_correct_anyone(db: PgPool) {
    let building = building(&db).await;
    let alice = sign_in(&db, building.alice).await;
    let form = get(
        &building.app,
        "demo",
        &format!("/owners/{}/edit", building.bob),
        Some(&alice),
    )
    .await;
    assert_eq!(form.status, StatusCode::FORBIDDEN);
    let reply = post_form(
        &building.app,
        "demo",
        &format!("/owners/{}/edit", building.bob),
        &alice,
        &details("Bob", "Durand", "alice2@example.test"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(email_of(&db, building.bob).await, "bob@example.test");
}

#[sqlx::test]
async fn the_form_shows_the_owner_s_current_details(db: PgPool) {
    let building = building(&db).await;
    let form = get(
        &building.app,
        "demo",
        &format!("/owners/{}/edit", building.alice),
        Some(&sign_in(&db, building.paul).await),
    )
    .await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(form.body.contains(r#"value="alice@example.test""#));
}

#[sqlx::test]
async fn a_typo_in_a_listed_owner_s_address_is_corrected(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .edit(
            &db,
            building.bob,
            &details("Test", "User", "bob.durand@example.test"),
        )
        .await;
    assert_eq!(reply.location.as_deref(), Some("/lots#owners"));
    assert_eq!(email_of(&db, building.bob).await, "bob.durand@example.test");
    assert_eq!(status_of(&db, building.bob).await, "listed");
    assert!(
        send_queued_emails(&db).await.is_empty(),
        "nobody is told: a listed owner was never contacted"
    );
}

#[sqlx::test]
async fn a_name_is_corrected_when_the_account_is_this_owner_alone(db: PgPool) {
    let building = building(&db).await;
    building
        .edit(
            &db,
            building.bob,
            &details("Robert", "Durand", "bob@example.test"),
        )
        .await;
    let name: (String, String) = sqlx::query_as(
        "select u.first_name, u.last_name from memberships m join users u on u.id = m.user_id
         where m.id = $1",
    )
    .bind(building.bob)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(name, ("Robert".to_owned(), "Durand".to_owned()));
}

#[sqlx::test]
async fn a_name_shared_with_another_community_is_kept(db: PgPool) {
    let building = building(&db).await;
    let other = support::community(&db, "autre").await;
    let user: Uuid = sqlx::query_scalar("select user_id from memberships where id = $1")
        .bind(building.bob)
        .fetch_one(&db)
        .await
        .unwrap();
    sqlx::query(
        "insert into memberships (community_id, user_id, role, status, invited_at)
         values ($1, $2, 'owner', 'listed', null)",
    )
    .bind(other.id)
    .bind(user)
    .execute(&db)
    .await
    .unwrap();

    let reply = building
        .edit(
            &db,
            building.bob,
            &details("Robert", "Durand", "bob@example.test"),
        )
        .await;

    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("autre copropriété"));
}

#[sqlx::test]
async fn the_address_of_another_member_is_refused(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .edit(
            &db,
            building.bob,
            &details("Test", "User", "alice@example.test"),
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("déjà celle d"));
    assert_eq!(email_of(&db, building.bob).await, "bob@example.test");
}

#[sqlx::test]
async fn an_invalid_address_is_refused(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .edit(
            &db,
            building.bob,
            &details("Test", "User", "bob-at-example"),
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// A 32-byte token hash, distinct per `seed`.
fn hash(seed: u8) -> Vec<u8> {
    vec![seed; 32]
}

async fn unused_tokens(db: &PgPool, membership: Uuid) -> i64 {
    sqlx::query_scalar(
        "select count(*) from tokens
         where membership_id = $1 and used_at is null and revoked_at is null",
    )
    .bind(membership)
    .fetch_one(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn an_invited_owner_s_invitation_is_revoked_and_they_are_to_invite_again(db: PgPool) {
    let building = building(&db).await;
    let user: Uuid = sqlx::query_scalar(
        "update memberships set status = 'invited', invited_at = now() where id = $1 returning user_id",
    )
    .bind(building.bob)
    .fetch_one(&db)
    .await
    .unwrap();
    sqlx::query(
        "insert into tokens (token_hash, purpose, user_id, community_id, membership_id, expires_at)
         values ($1, 'invitation', $2, $3, $4, now() + interval '30 days')",
    )
    .bind(hash(1))
    .bind(user)
    .bind(building.community.id)
    .bind(building.bob)
    .execute(&db)
    .await
    .unwrap();

    building
        .edit(
            &db,
            building.bob,
            &details("Test", "User", "bob.durand@example.test"),
        )
        .await;

    assert_eq!(unused_tokens(&db, building.bob).await, 0);
    assert_eq!(status_of(&db, building.bob).await, "listed");
}

#[sqlx::test]
async fn a_signed_in_owner_moves_to_the_new_address_and_the_old_one_is_told(db: PgPool) {
    let building = building(&db).await;
    let alice_session = sign_in(&db, building.alice).await;
    let subject =
        support::public_subject(&db, building.community.id, building.alice, "Cour", 1, true).await;
    let poll = support::poll(&db, building.community.id, subject, building.alice)
        .await
        .unwrap();
    let old_user: Uuid = sqlx::query_scalar("select user_id from memberships where id = $1")
        .bind(building.alice)
        .fetch_one(&db)
        .await
        .unwrap();
    sqlx::query(
        "insert into tokens (token_hash, purpose, user_id, community_id, membership_id, poll_id, expires_at)
         values ($1, 'vote', $2, $3, $4, $5, now() + interval '7 days')",
    )
    .bind(hash(2))
    .bind(old_user)
    .bind(building.community.id)
    .bind(building.alice)
    .bind(poll)
    .execute(&db)
    .await
    .unwrap();

    building
        .edit(
            &db,
            building.alice,
            &details("Test", "User", "alice.new@example.test"),
        )
        .await;

    assert_eq!(
        email_of(&db, building.alice).await,
        "alice.new@example.test"
    );
    assert_eq!(
        status_of(&db, building.alice).await,
        "active",
        "still a member"
    );
    assert_eq!(
        unused_tokens(&db, building.alice).await,
        0,
        "the vote link is revoked"
    );
    let old_page = get(&building.app, "demo", "/household", Some(&alice_session)).await;
    assert!(
        old_page.status.is_redirection() || old_page.status == StatusCode::UNAUTHORIZED,
        "the old session no longer works: {}",
        old_page.status
    );
    let sent = send_queued_emails(&db).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to.email.to_string(), "alice@example.test");
    assert!(sent[0].text.contains("conseil syndical"));
    assert!(
        !sent[0].text.contains("alice.new@example.test"),
        "the new address is not revealed to the old one"
    );
    assert!(
        sent[0]
            .reply_to
            .iter()
            .any(|mailbox| mailbox.email.to_string() == "paul@example.test"),
        "replies go to the CS"
    );
}

#[sqlx::test]
async fn a_correction_is_recorded_without_its_values(db: PgPool) {
    let building = building(&db).await;
    building
        .edit(
            &db,
            building.bob,
            &details("Robert", "User", "bob.durand@example.test"),
        )
        .await;
    let data: serde_json::Value = sqlx::query_scalar(
        "select data from community_events where kind = 'owner_details_changed'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(data["membership_id"], building.bob.to_string());
    let text = data.to_string();
    assert!(
        !text.contains("durand") && !text.contains("Robert"),
        "{text}"
    );
}

#[sqlx::test]
async fn an_owner_of_another_community_cannot_be_reached(db: PgPool) {
    let building = building(&db).await;
    let other = support::community(&db, "autre").await;
    let carl = support::listed_owner(&db, other.id, "carl@example.test").await;
    let reply = building
        .edit(&db, carl, &details("Carl", "User", "carl2@example.test"))
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(email_of(&db, carl).await, "carl@example.test");
}

/// The first invitation's job kept its dedup key for 30 days: inviting
/// again after a new address added no job, and no email left, although
/// the owner showed as invited.
#[sqlx::test]
async fn an_owner_invited_again_after_a_new_address_gets_the_email(db: PgPool) {
    let building = building(&db).await;
    let cs = sign_in(&db, building.paul).await;
    let invite = format!("/owners/{}/invite", building.bob);
    post_form(&building.app, "demo", &invite, &cs, &[]).await;
    let first = send_queued_emails(&db).await;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].to.email.to_string(), "bob@example.test");

    building
        .edit(
            &db,
            building.bob,
            &details("Test", "User", "bob.durand@example.test"),
        )
        .await;
    assert_eq!(status_of(&db, building.bob).await, "listed");
    let again = post_form(&building.app, "demo", &invite, &cs, &[]).await;
    assert!(again.status.is_redirection(), "{}", again.body);

    let sent = send_queued_emails(&db).await;
    assert_eq!(sent.len(), 1, "the new invitation leaves");
    assert_eq!(sent[0].to.email.to_string(), "bob.durand@example.test");
}

#[sqlx::test]
async fn an_owner_invited_again_gets_their_own_reminder(db: PgPool) {
    let building = building(&db).await;
    let cs = sign_in(&db, building.paul).await;
    let invite = format!("/owners/{}/invite", building.bob);
    let age = |days: i32| {
        let db = db.clone();
        let bob = building.bob;
        async move {
            sqlx::query("update memberships set invited_at = now() - make_interval(days => $2) where id = $1")
                .bind(bob)
                .bind(days)
                .execute(&db)
                .await
                .unwrap();
        }
    };
    post_form(&building.app, "demo", &invite, &cs, &[]).await;
    age(11).await;
    common_act::jobs::sweeper::sweep_once(&db).await.unwrap();
    assert_eq!(
        send_queued_emails(&db).await.len(),
        2,
        "invitation and its reminder"
    );

    building
        .edit(
            &db,
            building.bob,
            &details("Test", "User", "bob.durand@example.test"),
        )
        .await;
    post_form(&building.app, "demo", &invite, &cs, &[]).await;
    age(11).await;
    common_act::jobs::sweeper::sweep_once(&db).await.unwrap();
    let sent = send_queued_emails(&db).await;
    assert_eq!(sent.len(), 2, "the new invitation and its own reminder");
    assert!(
        sent.iter()
            .all(|email| email.to.email.to_string() == "bob.durand@example.test")
    );
}
