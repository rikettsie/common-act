//! Ending a subject (0031): closing it, a light and neutral end by its
//! author or one CS member, which reopening undoes; and abandoning it, by
//! a CS majority and with a reason.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send_queued_emails, sign_in};
use uuid::Uuid;

/// Alice wrote an open subject; Bob, Carol and Eve are the CS (two of
/// three for a majority); Dan is a plain owner.
struct Building {
    community: support::Community,
    alice: Uuid,
    bob: Uuid,
    carol: Uuid,
    dan: Uuid,
    eve: Uuid,
    subject: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let carol = support::owner(db, community.id, "carol@example.test").await;
    let dan = support::owner(db, community.id, "dan@example.test").await;
    let eve = support::owner(db, community.id, "eve@example.test").await;
    for member in [bob, carol, eve] {
        support::cs_mandate(db, &community, member).await.unwrap();
    }
    let subject = support::public_subject(db, community.id, alice, "Interphone", 3, true).await;
    Building {
        community,
        alice,
        bob,
        carol,
        dan,
        eve,
        subject,
    }
}

impl Building {
    async fn post(&self, db: &PgPool, member: Uuid, action: &str, form: &[(&str, &str)]) -> Reply {
        let cookie = sign_in(db, member).await;
        post_form(
            &app(db),
            "demo",
            &format!("/subjects/{}/{action}", self.subject),
            &cookie,
            form,
        )
        .await
    }

    async fn page(&self, db: &PgPool, member: Uuid) -> String {
        let cookie = sign_in(db, member).await;
        get(
            &app(db),
            "demo",
            &format!("/subjects/{}", self.subject),
            Some(&cookie),
        )
        .await
        .body
    }

    async fn status(&self, db: &PgPool) -> String {
        sqlx::query_scalar("select status::text from subjects where id = $1")
            .bind(self.subject)
            .fetch_one(db)
            .await
            .unwrap()
    }
}

#[sqlx::test]
async fn the_author_closes_an_open_subject_with_an_optional_note(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .post(
            &db,
            building.alice,
            "close",
            &[("note", "Réparé par l'entreprise.")],
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(building.status(&db).await, "closed");
    let page = building.page(&db, building.dan).await;
    assert!(page.contains("Sujet clos"));
    assert!(page.contains("Réparé par l&#39;entreprise."));
    assert!(page.contains("Ce sujet est clos"));
}

#[sqlx::test]
async fn a_cs_member_closes_without_a_note_but_another_member_cannot(db: PgPool) {
    let building = building(&db).await;
    assert_eq!(
        building
            .post(&db, building.dan, "close", &[("note", "")])
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    building
        .post(&db, building.carol, "close", &[("note", "")])
        .await;
    assert_eq!(building.status(&db).await, "closed");
}

#[sqlx::test]
async fn a_subject_with_a_running_poll_cannot_be_closed(db: PgPool) {
    let building = building(&db).await;
    support::poll(&db, building.community.id, building.subject, building.alice)
        .await
        .unwrap();
    let reply = building
        .post(&db, building.alice, "close", &[("note", "")])
        .await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(building.status(&db).await, "open");
}

#[sqlx::test]
async fn reopening_a_closed_subject_makes_a_new_poll_possible(db: PgPool) {
    let building = building(&db).await;
    building
        .post(&db, building.bob, "close", &[("note", "Plus d'actualité.")])
        .await;
    assert_eq!(
        building.post(&db, building.dan, "reopen", &[]).await.status,
        StatusCode::FORBIDDEN
    );
    let reply = building.post(&db, building.alice, "reopen", &[]).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(building.status(&db).await, "open");
    let page = building.page(&db, building.alice).await;
    assert!(page.contains("Ouvrir un scrutin"));
    assert!(page.contains("Sujet rouvert"));
    assert!(
        !page.contains("Ce sujet est clos"),
        "the closing banner is gone"
    );
}

#[sqlx::test]
async fn abandoning_needs_a_reason(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .post(&db, building.bob, "abandon", &[("reason", " ")])
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Indiquez pourquoi abandonner ce sujet"));
    assert_eq!(
        building
            .post(&db, building.alice, "abandon", &[("reason", "Doublon.")])
            .await
            .status,
        StatusCode::FORBIDDEN,
        "only the CS proposes"
    );
}

#[sqlx::test]
async fn a_cs_majority_abandons_a_subject_and_its_author_is_told(db: PgPool) {
    let building = building(&db).await;
    building
        .post(
            &db,
            building.bob,
            "abandon",
            &[("reason", "Doublon du sujet sur l'ascenseur.")],
        )
        .await;
    assert_eq!(
        building.status(&db).await,
        "open",
        "the proposal counts as one of two"
    );
    let page = building.page(&db, building.carol).await;
    assert!(page.contains("Abandon proposé"));
    assert!(page.contains("1 approbation sur les 2 nécessaires"));
    building
        .post(
            &db,
            building.carol,
            "abandon/vote",
            &[("decision", "approve"), ("reason", "")],
        )
        .await;
    assert_eq!(building.status(&db).await, "abandoned");
    assert!(
        building
            .page(&db, building.dan)
            .await
            .contains("Doublon du sujet sur l&#39;ascenseur.")
    );
    let emails = send_queued_emails(&db).await;
    let to: Vec<String> = emails
        .iter()
        .map(|email| email.to.email.to_string())
        .collect();
    assert_eq!(to, ["alice@example.test"]);
    assert_eq!(emails[0].subject, "Sujet abandonné : « Interphone »");
    assert!(emails[0].text.contains("Doublon du sujet sur l'ascenseur."));
}

#[sqlx::test]
async fn an_abandonment_fails_once_a_majority_can_no_longer_approve_it(db: PgPool) {
    let building = building(&db).await;
    building
        .post(&db, building.bob, "abandon", &[("reason", "Doublon.")])
        .await;
    assert_eq!(
        building
            .post(
                &db,
                building.carol,
                "abandon/vote",
                &[("decision", "oppose"), ("reason", "")]
            )
            .await
            .status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "opposing needs a reason"
    );
    for member in [building.carol, building.eve] {
        building
            .post(
                &db,
                member,
                "abandon/vote",
                &[("decision", "oppose"), ("reason", "Le sujet est distinct.")],
            )
            .await;
    }
    assert_eq!(building.status(&db).await, "open");
    let pending: i64 =
        sqlx::query_scalar("select count(*) from cs_motions where status = 'pending'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(pending, 0);
    assert!(send_queued_emails(&db).await.is_empty());
}

#[sqlx::test]
async fn a_lone_cs_member_refuses_a_pending_private_subject_at_once(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    let bob = support::owner(&db, community.id, "bob@example.test").await;
    support::cs_mandate(&db, &community, bob).await.unwrap();
    let subject = support::subject(&db, community.id, alice, "private").await;
    let cookie = sign_in(&db, bob).await;
    let reply = post_form(
        &app(&db),
        "demo",
        &format!("/subjects/{subject}/abandon"),
        &cookie,
        &[("reason", "Relève du Syndic directement.")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let status: String = sqlx::query_scalar("select status::text from subjects where id = $1")
        .bind(subject)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(status, "abandoned");
    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 1);
    assert_eq!(emails[0].subject, "Votre sujet privé a été abandonné");
    assert!(
        !emails[0].text.contains("Fuite au sous-sol"),
        "no private title"
    );
}

#[sqlx::test]
async fn a_refused_action_shows_a_page_saying_why(db: PgPool) {
    let building = building(&db).await;
    support::poll(&db, building.community.id, building.subject, building.alice)
        .await
        .unwrap();
    let reply = building
        .post(&db, building.alice, "close", &[("note", "")])
        .await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert!(reply.body.contains("Action impossible"));
    assert!(
        reply
            .body
            .contains("Un scrutin ou une décision du conseil syndical est en cours")
    );
    assert!(
        reply.body.contains("Retour aux sujets"),
        "a way back, within the site's layout"
    );
}
