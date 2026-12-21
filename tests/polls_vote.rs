//! Voting in the application (0026): the household's last vote counts, until
//! the last day; participation for all, partial results on demand, names
//! unless hidden; email 06 when a poll opens.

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

/// Alice (author, 300, co-member Ana), Bob (200), Paul (CS, 100), and an
/// open public subject with a poll for those three households.
struct Building {
    community: support::Community,
    app: Router,
    alice: Uuid,
    ana: Uuid,
    bob: Uuid,
    paul: Uuid,
    subject: Uuid,
    poll: Uuid,
}

async fn named(db: &PgPool, email: &str, first: &str, last: &str) {
    sqlx::query("update users set first_name = $2, last_name = $3 where email = $1")
        .bind(email)
        .bind(first)
        .bind(last)
        .execute(db)
        .await
        .unwrap();
}

async fn building(db: &PgPool, anonymous: bool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    named(db, "alice@example.test", "Alice", "Martin").await;
    let ana = support::co_member(db, community.id, alice, "ana@example.test").await;
    named(db, "ana@example.test", "Ana", "Martin").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    named(db, "bob@example.test", "Bob", "Durand").await;
    let paul = support::owner(db, community.id, "paul@example.test").await;
    named(db, "paul@example.test", "Paul", "Président").await;
    support::cs_mandate(db, &community, paul).await.unwrap();
    let subject = support::public_subject(db, community.id, alice, "Interphone", 1, true).await;
    let poll = support::poll(db, community.id, subject, alice)
        .await
        .unwrap();
    sqlx::query("update polls set is_anonymous = $2 where id = $1")
        .bind(poll)
        .bind(anonymous)
        .execute(db)
        .await
        .unwrap();
    for (owner, weight) in [(alice, 300), (bob, 200), (paul, 100)] {
        support::elector(db, community.id, poll, owner, weight).await;
    }
    Building {
        app: app(db),
        community,
        alice,
        ana,
        bob,
        paul,
        subject,
        poll,
    }
}

impl Building {
    async fn vote(&self, db: &PgPool, who: Uuid, choice: &str) -> Reply {
        post_form(
            &self.app,
            "demo",
            &format!("/subjects/{}/poll/vote", self.subject),
            &sign_in(db, who).await,
            &[("choice", choice)],
        )
        .await
    }

    async fn page(&self, db: &PgPool, who: Uuid) -> String {
        get(
            &self.app,
            "demo",
            &format!("/subjects/{}", self.subject),
            Some(&sign_in(db, who).await),
        )
        .await
        .body
    }
}

async fn household_vote(db: &PgPool, poll: Uuid, owner: Uuid) -> Option<(String, Uuid, String)> {
    sqlx::query_as(
        "select choice::text, cast_by_membership_id, channel::text from poll_votes
         where poll_id = $1 and owner_membership_id = $2",
    )
    .bind(poll)
    .bind(owner)
    .fetch_optional(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn an_owner_votes_and_sees_their_households_vote(db: PgPool) {
    let building = building(&db, false).await;
    let reply = building.vote(&db, building.alice, "yes").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(
        household_vote(&db, building.poll, building.alice).await,
        Some(("yes".to_owned(), building.alice, "app".to_owned()))
    );
    let page = building.page(&db, building.alice).await;
    assert!(
        page.contains("Votre foyer a voté <strong>Oui</strong>"),
        "{page}"
    );
    assert!(page.contains("par Alice Martin"));
}

#[sqlx::test]
async fn the_co_members_later_vote_replaces_the_owners(db: PgPool) {
    let building = building(&db, false).await;
    building.vote(&db, building.alice, "yes").await;
    let reply = building.vote(&db, building.ana, "no").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(
        household_vote(&db, building.poll, building.alice).await,
        Some(("no".to_owned(), building.ana, "app".to_owned()))
    );
    let votes: i64 = sqlx::query_scalar("select count(*) from poll_votes")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(votes, 1, "one vote per household");
    let page = building.page(&db, building.alice).await;
    assert!(page.contains("Votre foyer a voté <strong>Non</strong>"));
    assert!(page.contains("par Ana Martin"));
}

#[sqlx::test]
async fn a_household_not_called_to_vote_cannot(db: PgPool) {
    let building = building(&db, false).await;
    let late = support::owner(&db, building.community.id, "late@example.test").await;
    let page = building.page(&db, late).await;
    assert!(
        page.contains("Votre foyer n&#39;est pas appelé à voter")
            || page.contains("Votre foyer n'est pas appelé à voter"),
        "{page}"
    );
    assert!(!page.contains("value=\"yes\""));
    assert_eq!(
        building.vote(&db, late, "yes").await.status,
        StatusCode::FORBIDDEN
    );
}

#[sqlx::test]
async fn no_vote_after_the_deadline(db: PgPool) {
    let building = building(&db, false).await;
    sqlx::query(
        "update polls set opened_at = now() - interval '10 days', deadline = now() - interval '1 minute'
         where id = $1",
    )
    .bind(building.poll)
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(
        building.vote(&db, building.bob, "yes").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(household_vote(&db, building.poll, building.bob).await, None);
    let page = building.page(&db, building.bob).await;
    assert!(!page.contains("value=\"yes\""));
}

#[sqlx::test]
async fn an_unknown_choice_is_refused(db: PgPool) {
    let building = building(&db, false).await;
    let reply = building.vote(&db, building.bob, "maybe").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test]
async fn everyone_sees_participation_and_partial_results_on_demand(db: PgPool) {
    let building = building(&db, false).await;
    building.vote(&db, building.alice, "yes").await;
    building.vote(&db, building.bob, "no").await;
    let page = building.page(&db, building.paul).await;
    assert!(
        page.contains("2 foyers sur 3 ont voté, soit 500 tantièmes sur 600"),
        "{page}"
    );
    assert!(page.contains("<summary>Voir les résultats partiels</summary>"));
    assert!(page.contains("Oui : 300 tantièmes (1 foyer)"), "{page}");
    assert!(page.contains("Non : 200 tantièmes (1 foyer)"));
}

#[sqlx::test]
async fn with_visible_names_everyone_sees_who_voted_what(db: PgPool) {
    let building = building(&db, false).await;
    building.vote(&db, building.ana, "yes").await;
    let page = building.page(&db, building.bob).await;
    assert!(
        page.contains("Foyer d&#39;Alice Martin") || page.contains("Foyer d'Alice Martin"),
        "{page}"
    );
    assert!(page.contains("Oui, par Ana Martin"), "{page}");
}

#[sqlx::test]
async fn with_hidden_names_only_ones_own_household_vote_shows(db: PgPool) {
    let building = building(&db, true).await;
    building.vote(&db, building.alice, "yes").await;
    let other = building.page(&db, building.bob).await;
    assert!(!other.contains("Alice Martin : Oui") && !other.contains("Oui, par Alice Martin"));
    assert!(other.contains("1 foyer sur 3 a voté"), "{other}");
    let own = building.page(&db, building.ana).await;
    assert!(own.contains("Votre foyer a voté <strong>Oui</strong>"));
}

#[sqlx::test]
async fn a_vote_is_not_written_in_the_subjects_history(db: PgPool) {
    let building = building(&db, false).await;
    let before: i64 = sqlx::query_scalar("select count(*) from subject_events")
        .fetch_one(&db)
        .await
        .unwrap();
    building.vote(&db, building.bob, "abstain").await;
    let after: i64 = sqlx::query_scalar("select count(*) from subject_events")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(before, after);
}

#[sqlx::test]
async fn opening_a_poll_emails_every_member_of_the_households_called(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    support::co_member(&db, community.id, alice, "ana@example.test").await;
    let bob = support::owner(&db, community.id, "bob@example.test").await;
    support::owner(&db, community.id, "nolot@example.test").await;
    for (number, weight, owner) in [("1", 300, alice), ("2", 200, bob)] {
        let lot = support::lot(&db, community.id, number, weight).await;
        support::ownership(&db, community.id, lot, owner, "2020-01-01", None).await;
    }
    let subject = support::public_subject(&db, community.id, alice, "Interphone", 1, true).await;
    let last_day: String =
        sqlx::query_scalar("select ((now() at time zone 'Europe/Paris')::date + 14)::text")
            .fetch_one(&db)
            .await
            .unwrap();
    let reply = post_form(
        &app(&db),
        "demo",
        &format!("/subjects/{subject}/poll"),
        &sign_in(&db, alice).await,
        &[
            ("question", "Remplacer l'interphone ?"),
            ("last_day", &last_day),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let mut emails = send_queued_emails(&db).await;
    emails.sort_by_key(|email| email.to.email.to_string());
    let to: Vec<String> = emails
        .iter()
        .map(|email| email.to.email.to_string())
        .collect();
    assert_eq!(
        to,
        ["alice@example.test", "ana@example.test", "bob@example.test"]
    );
    let bobs = &emails[2];
    assert!(
        bobs.subject.starts_with("Votez avant le "),
        "{}",
        bobs.subject
    );
    assert!(bobs.subject.ends_with("« Interphone »"));
    assert!(bobs.text.contains("Remplacer l'interphone ?"));
    assert!(bobs.text.contains("200 tantièmes"));
    assert!(bobs.text.contains(&format!("/subjects/{subject}")));
    assert!(
        emails[0].text.contains("partagé avec"),
        "{}",
        emails[0].text
    );
}
