//! The Syndic's access (0033): a subject is shown to them by its author or
//! a CS member, or handed over; signed in, they see only those subjects,
//! never the members' discussion, and talk with the CS in a thread of
//! their own.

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

/// Alice wrote « Interphone » and Dan commented on it; Bob is the CS; the
/// Syndic has one contact. Another subject, « Parking », stays among
/// members.
struct Building {
    alice: Uuid,
    bob: Uuid,
    dan: Uuid,
    syndic: Uuid,
    subject: Uuid,
    other: Uuid,
}

const MEMBERS_ONLY: &str = "Entre nous, le cabinet traîne toujours.";

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let dan = support::owner(db, community.id, "dan@example.test").await;
    support::cs_mandate(db, &community, bob).await.unwrap();
    let syndic = support::syndic(db, community.id, "gestion@cabinet.test").await;
    let subject = support::public_subject(db, community.id, alice, "Interphone", 3, true).await;
    let other = support::public_subject(db, community.id, alice, "Parking", 2, true).await;
    sqlx::query(
        "insert into comments (community_id, subject_id, author_membership_id, body)
         values ($1, $2, $3, $4)",
    )
    .bind(community.id)
    .bind(subject)
    .bind(dan)
    .bind(MEMBERS_ONLY)
    .execute(db)
    .await
    .unwrap();
    Building {
        alice,
        bob,
        dan,
        syndic,
        subject,
        other,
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

    async fn get(&self, db: &PgPool, member: Uuid, path: &str) -> Reply {
        let cookie = sign_in(db, member).await;
        get(&app(db), "demo", path, Some(&cookie)).await
    }

    async fn page(&self, db: &PgPool, member: Uuid) -> String {
        self.get(db, member, &format!("/subjects/{}", self.subject))
            .await
            .body
    }

    async fn show(&self, db: &PgPool) {
        let reply = self
            .post(
                db,
                self.alice,
                "show-to-syndic",
                &[("message", "Pour information : le devis a été refusé.")],
            )
            .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    }
}

#[sqlx::test]
async fn showing_a_subject_tells_the_syndic_without_the_discussion(db: PgPool) {
    let building = building(&db).await;
    building.show(&db).await;
    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 1);
    let email = &emails[0];
    assert_eq!(email.to.email.to_string(), "gestion@cabinet.test");
    assert_eq!(email.subject, "[demo] Pour information : Interphone");
    let reply_to: Vec<String> = email
        .reply_to
        .iter()
        .map(|to| to.email.to_string())
        .collect();
    assert_eq!(reply_to, ["bob@example.test"]);
    assert!(email.text.contains("Aucune action n'est demandée"));
    assert!(
        email
            .text
            .contains("Pour information : le devis a été refusé.")
    );
    assert!(
        email
            .text
            .contains(&format!("/subjects/{}", building.subject))
    );
    assert!(!email.text.contains(MEMBERS_ONLY));
}

#[sqlx::test]
async fn only_the_author_or_the_cs_shows_a_subject_to_the_syndic(db: PgPool) {
    let building = building(&db).await;
    assert_eq!(
        building
            .post(&db, building.dan, "show-to-syndic", &[("message", "")])
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        building
            .post(&db, building.bob, "show-to-syndic", &[("message", "")])
            .await
            .status,
        StatusCode::SEE_OTHER
    );
}

#[sqlx::test]
async fn the_syndic_sees_only_the_subjects_shown_or_handed_to_them(db: PgPool) {
    let building = building(&db).await;
    let list = building.get(&db, building.syndic, "/subjects").await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(!list.body.contains("Interphone"), "nothing shown yet");
    building.show(&db).await;
    let list = building.get(&db, building.syndic, "/subjects").await.body;
    assert!(list.contains("Interphone"));
    assert!(!list.contains("Parking"));
    let other = building
        .get(
            &db,
            building.syndic,
            &format!("/subjects/{}", building.other),
        )
        .await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn the_syndic_never_sees_the_members_discussion(db: PgPool) {
    let building = building(&db).await;
    building.show(&db).await;
    let page = building.page(&db, building.syndic).await;
    assert!(page.contains("Première ligne."), "the description");
    assert!(page.contains("le devis a été refusé."), "the message sent");
    assert!(!page.contains(MEMBERS_ONLY));
    assert!(!page.contains("Discussion"));
    assert!(
        building
            .page(&db, building.dan)
            .await
            .contains(MEMBERS_ONLY),
        "members still see it"
    );
}

#[sqlx::test]
async fn the_syndic_and_the_cs_talk_in_a_thread_of_their_own(db: PgPool) {
    let building = building(&db).await;
    building.show(&db).await;
    let reply = building
        .post(
            &db,
            building.syndic,
            "syndic-thread",
            &[("body", "Nous relançons l'entreprise.")],
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    building
        .post(
            &db,
            building.bob,
            "syndic-thread",
            &[("body", "Merci, tenez-nous informés.")],
        )
        .await;
    assert_eq!(
        building
            .post(&db, building.dan, "syndic-thread", &[("body", "Et moi ?")])
            .await
            .status,
        StatusCode::FORBIDDEN,
        "only the CS and the author write to the Syndic"
    );
    let syndic_page = building.page(&db, building.syndic).await;
    assert!(syndic_page.contains("Merci, tenez-nous informés."));
    let member_page = building.page(&db, building.dan).await;
    assert!(member_page.contains("Échanges avec le Syndic"));
    assert!(member_page.contains("Nous relançons l&#39;entreprise."));
}

#[sqlx::test]
async fn the_syndic_cannot_write_on_a_subject_they_do_not_see(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .post(
            &db,
            building.syndic,
            "syndic-thread",
            &[("body", "Bonjour.")],
        )
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn the_syndic_acknowledges_a_handed_decision_from_the_app(db: PgPool) {
    let building = building(&db).await;
    sqlx::query(
        "update subjects set status = 'decided', decision_outcome = 'adopted', closed_at = now()
         where id = $1",
    )
    .bind(building.subject)
    .execute(&db)
    .await
    .unwrap();
    building
        .post(
            &db,
            building.bob,
            "handoff",
            &[("request", "Réparer l'interphone.")],
        )
        .await;
    let emails = send_queued_emails(&db).await;
    assert!(
        emails[0]
            .text
            .contains(&format!("/subjects/{}", building.subject)),
        "email 12 now links to the dossier"
    );
    assert!(
        building
            .page(&db, building.syndic)
            .await
            .contains("Accuser réception")
    );
    let reply = building
        .post(
            &db,
            building.syndic,
            "syndic-step",
            &[("action", "acknowledge")],
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let status: String = sqlx::query_scalar("select status::text from subjects where id = $1")
        .bind(building.subject)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(status, "acknowledged");
}

#[sqlx::test]
async fn a_subject_is_shown_once_and_with_a_message_of_reasonable_length(db: PgPool) {
    let building = building(&db).await;
    let long = "a".repeat(2001);
    let reply = building
        .post(&db, building.alice, "show-to-syndic", &[("message", &long)])
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Le message dépasse 2 000 caractères."));
    building.show(&db).await;
    let again = building
        .post(&db, building.bob, "show-to-syndic", &[("message", "")])
        .await;
    assert_eq!(
        again.status,
        StatusCode::CONFLICT,
        "the Syndic already sees it"
    );
}

#[sqlx::test]
async fn an_empty_message_to_or_from_the_syndic_is_refused(db: PgPool) {
    let building = building(&db).await;
    building.show(&db).await;
    for member in [building.syndic, building.bob] {
        let reply = building
            .post(&db, member, "syndic-thread", &[("body", "  ")])
            .await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(reply.body.contains("Le commentaire est vide."));
    }
}

#[sqlx::test]
async fn only_the_syndic_reports_a_step_and_only_on_a_handed_subject(db: PgPool) {
    let building = building(&db).await;
    building.show(&db).await;
    assert_eq!(
        building
            .post(
                &db,
                building.bob,
                "syndic-step",
                &[("action", "acknowledge")]
            )
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        building
            .post(&db, building.syndic, "syndic-step", &[("action", "cancel")])
            .await
            .status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        building
            .post(
                &db,
                building.syndic,
                "syndic-step",
                &[("action", "acknowledge")]
            )
            .await
            .status,
        StatusCode::CONFLICT,
        "shown for information, never handed over"
    );
}
