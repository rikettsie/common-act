//! Tagging subjects (0022): the author and the CS tag a subject; once it is
//! closed, the CS alone. Tags are created by typing a new name.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_empty, post_form, send_queued_emails, sign_in};
use uuid::Uuid;

/// Alice proposed an open public subject; Bob is a member; Paul is on the CS.
struct Building {
    community: support::Community,
    app: Router,
    alice: Uuid,
    bob: Uuid,
    paul: Uuid,
    subject: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let paul = support::owner(db, community.id, "paul@example.test").await;
    support::cs_mandate(db, &community, paul).await.unwrap();
    let subject = support::public_subject(db, community.id, alice, "Interphone", 1, true).await;
    Building {
        app: app(db),
        community,
        alice,
        bob,
        paul,
        subject,
    }
}

impl Building {
    async fn tag(&self, db: &PgPool, who: Uuid, name: &str) -> Reply {
        post_form(
            &self.app,
            "demo",
            &format!("/subjects/{}/tags", self.subject),
            &sign_in(db, who).await,
            &[("name", name)],
        )
        .await
    }

    async fn page(&self, db: &PgPool, who: Uuid, path: &str) -> Reply {
        get(&self.app, "demo", path, Some(&sign_in(db, who).await)).await
    }
}

async fn tags_of(db: &PgPool, subject: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "select t.name::text from subject_tags st join tags t on t.id = st.tag_id
         where st.subject_id = $1 order by t.name",
    )
    .bind(subject)
    .fetch_all(db)
    .await
    .unwrap()
}

async fn events(db: &PgPool, kind: &str) -> i64 {
    sqlx::query_scalar("select count(*) from subject_events where kind = $1")
        .bind(kind)
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn the_author_tags_a_subject_and_everyone_sees_it(db: PgPool) {
    let building = building(&db).await;
    let reply = building.tag(&db, building.alice, " Travaux ").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(tags_of(&db, building.subject).await, ["Travaux"]);
    assert_eq!(events(&db, "tag_added").await, 1);
    let path = format!("/subjects/{}", building.subject);
    let page = building.page(&db, building.bob, &path).await;
    assert!(
        page.body
            .contains("class=\"tag\" href=\"/subjects?status=all&#38;tag=Travaux\">Travaux<"),
        "{}",
        page.body
    );
    let list = building.page(&db, building.bob, "/subjects").await;
    assert!(
        list.body
            .contains("class=\"tag\" href=\"/subjects?tag=Travaux\">Travaux<")
    );
}

#[sqlx::test]
async fn a_known_name_in_another_case_reuses_the_tag(db: PgPool) {
    let building = building(&db).await;
    building.tag(&db, building.alice, "Travaux").await;
    let other =
        support::public_subject(&db, building.community.id, building.alice, "Hall", 1, true).await;
    post_form(
        &building.app,
        "demo",
        &format!("/subjects/{other}/tags"),
        &sign_in(&db, building.alice).await,
        &[("name", "travaux")],
    )
    .await;
    let tags: i64 = sqlx::query_scalar("select count(*) from tags")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(tags, 1);
    assert_eq!(tags_of(&db, other).await, ["Travaux"]);
}

#[sqlx::test]
async fn removing_a_tag_is_recorded(db: PgPool) {
    let building = building(&db).await;
    building.tag(&db, building.alice, "Travaux").await;
    let tag: Uuid = sqlx::query_scalar("select id from tags")
        .fetch_one(&db)
        .await
        .unwrap();
    let reply = post_empty(
        &building.app,
        "demo",
        &format!("/subjects/{}/tags/{tag}/remove", building.subject),
        &sign_in(&db, building.alice).await,
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert!(tags_of(&db, building.subject).await.is_empty());
    assert_eq!(events(&db, "tag_removed").await, 1);
}

#[sqlx::test]
async fn a_subject_takes_five_tags_at_most(db: PgPool) {
    let building = building(&db).await;
    for name in ["Un", "Deux", "Trois", "Quatre", "Cinq"] {
        building.tag(&db, building.alice, name).await;
    }
    let reply = building.tag(&db, building.alice, "Six").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply.body.contains("5 étiquettes au plus"),
        "{}",
        reply.body
    );
    assert_eq!(tags_of(&db, building.subject).await.len(), 5);
}

#[sqlx::test]
async fn invalid_names_are_refused(db: PgPool) {
    let building = building(&db).await;
    for (name, message) in [
        ("  ", "Donnez un nom"),
        (&"a".repeat(41) as &str, "40 caractères au plus"),
        ("Hall, entrée", "virgule"),
    ] {
        let reply = building.tag(&db, building.alice, name).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{name}");
        assert!(reply.body.contains(message), "{message}");
    }
}

#[sqlx::test]
async fn another_member_may_not_tag_but_the_cs_may(db: PgPool) {
    let building = building(&db).await;
    assert_eq!(
        building.tag(&db, building.bob, "Travaux").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        building.tag(&db, building.paul, "Travaux").await.status,
        StatusCode::SEE_OTHER
    );
}

#[sqlx::test]
async fn once_closed_only_the_cs_changes_the_tags(db: PgPool) {
    let building = building(&db).await;
    sqlx::query(
        "update subjects set status = 'abandoned', abandon_reason = 'Fait autrement.',
                             closed_at = now()
         where id = $1",
    )
    .bind(building.subject)
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(
        building.tag(&db, building.alice, "Archives").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        building.tag(&db, building.paul, "Archives").await.status,
        StatusCode::SEE_OTHER
    );
}

#[sqlx::test]
async fn a_tag_used_only_on_a_private_subject_is_not_suggested_to_others(db: PgPool) {
    let building = building(&db).await;
    building.tag(&db, building.alice, "Visible").await;
    let private = support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Privé",
        &[],
        true,
    )
    .await;
    post_form(
        &building.app,
        "demo",
        &format!("/subjects/{private}/tags"),
        &sign_in(&db, building.alice).await,
        &[("name", "Confidentiel")],
    )
    .await;
    let bobs =
        support::public_subject(&db, building.community.id, building.bob, "Vélos", 1, true).await;
    let page = building
        .page(&db, building.bob, &format!("/subjects/{bobs}"))
        .await;
    assert!(
        page.body.contains("<option value=\"Visible\">"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("Confidentiel"));
}

#[sqlx::test]
async fn tags_can_be_given_when_proposing(db: PgPool) {
    let building = building(&db).await;
    let reply = post_form(
        &building.app,
        "demo",
        "/subjects/new",
        &sign_in(&db, building.bob).await,
        &[
            ("title", "Local vélos"),
            ("description", "Il déborde."),
            ("visibility", "public"),
            ("tags", "Vélos, Parties communes"),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let subject: Uuid = sqlx::query_scalar("select id from subjects where title = 'Local vélos'")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(tags_of(&db, subject).await, ["Parties communes", "Vélos"]);
}

#[sqlx::test]
async fn the_opening_email_of_a_public_subject_shows_its_tags(db: PgPool) {
    let building = building(&db).await;
    let pending = support::public_subject(
        &db,
        building.community.id,
        building.alice,
        "Ascenseur",
        1,
        false,
    )
    .await;
    post_form(
        &building.app,
        "demo",
        &format!("/subjects/{pending}/tags"),
        &sign_in(&db, building.alice).await,
        &[("name", "Travaux")],
    )
    .await;
    post_empty(
        &building.app,
        "demo",
        &format!("/subjects/{pending}/validate"),
        &sign_in(&db, building.paul).await,
    )
    .await;
    let emails = send_queued_emails(&db).await;
    let to_bob = emails
        .iter()
        .find(|email| email.to.email.to_string() == "bob@example.test")
        .expect("bob is told");
    assert!(to_bob.text.contains("Travaux"), "{}", to_bob.text);
}
