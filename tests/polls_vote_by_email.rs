//! Voting from email 06 (0027): a personal link, one use, final; opening it
//! never votes, so a mail scanner changes nothing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send, send_queued_emails, sign_in};
use uuid::Uuid;

/// Alice (author, 300, co-member Ana) and Bob (200), and an open public
/// subject on which Alice opens a poll.
struct Building {
    app: Router,
    alice: Uuid,
    ana: Uuid,
    bob: Uuid,
    subject: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let ana = support::co_member(db, community.id, alice, "ana@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    for (number, weight, owner) in [("1", 300, alice), ("2", 200, bob)] {
        let lot = support::lot(db, community.id, number, weight).await;
        support::ownership(db, community.id, lot, owner, "2020-01-01", None).await;
    }
    let subject = support::public_subject(db, community.id, alice, "Interphone", 1, true).await;
    let last_day: String =
        sqlx::query_scalar("select ((now() at time zone 'Europe/Paris')::date + 14)::text")
            .fetch_one(db)
            .await
            .unwrap();
    let app = app(db);
    let opened = post_form(
        &app,
        "demo",
        &format!("/subjects/{subject}/poll"),
        &sign_in(db, alice).await,
        &[
            ("question", "Remplacer l'interphone ?"),
            ("last_day", &last_day),
        ],
    )
    .await;
    assert_eq!(opened.status, StatusCode::SEE_OTHER, "{}", opened.body);
    Building {
        app,
        alice,
        ana,
        bob,
        subject,
    }
}

/// The vote link path of each recipient, from the emails just sent.
async fn vote_links(db: &PgPool) -> Vec<(String, String)> {
    send_queued_emails(db)
        .await
        .into_iter()
        .map(|email| {
            let path = email
                .text
                .split("/vote/")
                .nth(1)
                .and_then(|rest| rest.split_whitespace().next())
                .map(|token| format!("/vote/{token}"))
                .expect("a vote link");
            (email.to.email.to_string(), path)
        })
        .collect()
}

async fn link_of(links: &[(String, String)], email: &str) -> String {
    links
        .iter()
        .find(|(to, _)| to == email)
        .map(|(_, path)| path.clone())
        .unwrap()
}

async fn press(building: &Building, path: &str, choice: &str) -> Reply {
    send(
        &building.app,
        "POST",
        "demo",
        path,
        None,
        Some((
            "application/x-www-form-urlencoded",
            format!("choice={choice}").into_bytes(),
        )),
    )
    .await
}

async fn household_vote(db: &PgPool, owner: Uuid) -> Option<(String, Uuid, String)> {
    sqlx::query_as(
        "select choice::text, cast_by_membership_id, channel::text from poll_votes
         where owner_membership_id = $1",
    )
    .bind(owner)
    .fetch_optional(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn opening_the_link_shows_the_choice_and_never_votes(db: PgPool) {
    let building = building(&db).await;
    let links = vote_links(&db).await;
    let bob = link_of(&links, "bob@example.test").await;
    for _ in 0..3 {
        let page = get(&building.app, "demo", &bob, None).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(page.body.contains("Remplacer l"), "{}", page.body);
        assert!(page.body.contains("value=\"yes\""));
        assert!(
            page.set_cookie.is_none(),
            "opening the link does not sign in"
        );
    }
    assert_eq!(household_vote(&db, building.bob).await, None);
}

#[sqlx::test]
async fn pressing_a_choice_votes_for_the_household_once_and_for_good(db: PgPool) {
    let building = building(&db).await;
    let links = vote_links(&db).await;
    let bob = link_of(&links, "bob@example.test").await;
    let done = press(&building, &bob, "no").await;
    assert_eq!(done.status, StatusCode::OK);
    assert!(
        done.body
            .contains("Votre vote <strong>Non</strong> est enregistré"),
        "{}",
        done.body
    );
    assert!(done.set_cookie.is_none());
    assert_eq!(
        household_vote(&db, building.bob).await,
        Some(("no".to_owned(), building.bob, "email".to_owned()))
    );

    let again = press(&building, &bob, "yes").await;
    assert!(
        again.body.contains("Ce lien a déjà servi"),
        "{}",
        again.body
    );
    assert_eq!(household_vote(&db, building.bob).await.unwrap().0, "no");
    let reopened = get(&building.app, "demo", &bob, None).await;
    assert!(reopened.body.contains("Ce lien a déjà servi"));
}

#[sqlx::test]
async fn a_link_replaces_the_households_earlier_vote_and_says_so(db: PgPool) {
    let building = building(&db).await;
    let links = vote_links(&db).await;
    post_form(
        &building.app,
        "demo",
        &format!("/subjects/{}/poll/vote", building.subject),
        &sign_in(&db, building.alice).await,
        &[("choice", "yes")],
    )
    .await;
    let ana = link_of(&links, "ana@example.test").await;
    let page = get(&building.app, "demo", &ana, None).await;
    assert!(
        page.body
            .contains("Votre foyer a déjà voté <strong>Oui</strong>"),
        "{}",
        page.body
    );
    press(&building, &ana, "abstain").await;
    assert_eq!(
        household_vote(&db, building.alice).await,
        Some(("abstain".to_owned(), building.ana, "email".to_owned()))
    );
}

#[sqlx::test]
async fn no_vote_once_the_poll_is_over(db: PgPool) {
    let building = building(&db).await;
    let links = vote_links(&db).await;
    sqlx::query(
        "update polls set opened_at = now() - interval '20 days', deadline = now() - interval '1 minute'",
    )
    .execute(&db)
    .await
    .unwrap();
    let bob = link_of(&links, "bob@example.test").await;
    for reply in [
        get(&building.app, "demo", &bob, None).await,
        press(&building, &bob, "yes").await,
    ] {
        assert!(reply.body.contains("Le vote est terminé"), "{}", reply.body);
    }
    assert_eq!(household_vote(&db, building.bob).await, None);
}

#[sqlx::test]
async fn an_unknown_or_replaced_link_is_no_longer_valid(db: PgPool) {
    let building = building(&db).await;
    let links = vote_links(&db).await;
    let bob = link_of(&links, "bob@example.test").await;
    sqlx::query("update tokens set revoked_at = now() where purpose = 'vote'")
        .execute(&db)
        .await
        .unwrap();
    for path in [
        bob.as_str(),
        "/vote/inconnu",
        "/vote/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        let page = get(&building.app, "demo", path, None).await;
        assert!(
            page.body.contains("Ce lien n&#39;est plus valable")
                || page.body.contains("Ce lien n'est plus valable"),
            "{path}: {}",
            page.body
        );
        assert!(!page.body.contains("value=\"yes\""));
    }
}

#[sqlx::test]
async fn the_email_carries_a_personal_link_and_says_not_to_forward_it(db: PgPool) {
    building(&db).await;
    let emails = send_queued_emails(&db).await;
    let bobs = emails
        .iter()
        .find(|email| email.to.email.to_string() == "bob@example.test")
        .unwrap();
    assert!(bobs.text.contains("/vote/"));
    assert!(bobs.html.contains("Voter maintenant"));
    assert!(bobs.text.contains("Ne transférez pas"), "{}", bobs.text);
    let tokens: i64 = sqlx::query_scalar("select count(*) from tokens where purpose = 'vote'")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(tokens, 3, "one link per person called");
}
