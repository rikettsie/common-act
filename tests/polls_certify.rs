//! Certifying a poll result (0030): the CS majority certifies, or refuses
//! with a reason; the subject is then decided, or stays open for a new
//! poll, and every member is told.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use common_act::jobs::sweeper::{close_due_polls, queue_certification_reminders};
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send_queued_emails, sign_in};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

/// A CS of three (Alice, Bob, Carol: two of three needed), and Dan, a
/// plain owner. Alice (300) voted yes and Bob (200) no: adopted. The poll
/// is closed and waits for the CS.
struct Building {
    alice: Uuid,
    bob: Uuid,
    carol: Uuid,
    dan: Uuid,
    subject: Uuid,
    poll: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let carol = support::owner(db, community.id, "carol@example.test").await;
    let dan = support::owner(db, community.id, "dan@example.test").await;
    for member in [alice, bob, carol] {
        support::cs_mandate(db, &community, member).await.unwrap();
    }
    let subject = support::public_subject(db, community.id, alice, "Interphone", 3, true).await;
    let poll = support::poll(db, community.id, subject, alice)
        .await
        .unwrap();
    for (owner, weight) in [(alice, 300), (bob, 200), (carol, 100), (dan, 50)] {
        support::elector(db, community.id, poll, owner, weight).await;
    }
    support::vote(db, community.id, poll, alice, alice)
        .await
        .unwrap();
    support::vote(db, community.id, poll, bob, bob)
        .await
        .unwrap();
    sqlx::query("update poll_votes set choice = 'no' where owner_membership_id = $1")
        .bind(bob)
        .execute(db)
        .await
        .unwrap();
    let deadline: OffsetDateTime = sqlx::query_scalar("select deadline from polls where id = $1")
        .bind(poll)
        .fetch_one(db)
        .await
        .unwrap();
    let mut conn = db.acquire().await.unwrap();
    assert_eq!(
        close_due_polls(&mut conn, deadline + Duration::minutes(1))
            .await
            .unwrap(),
        1
    );
    drop(conn);
    send_queued_emails(db).await;
    Building {
        alice,
        bob,
        carol,
        dan,
        subject,
        poll,
    }
}

impl Building {
    async fn decide(&self, db: &PgPool, member: Uuid, decision: &str, reason: &str) -> Reply {
        let cookie = sign_in(db, member).await;
        post_form(
            &app(db),
            "demo",
            &format!("/subjects/{}/poll/certification", self.subject),
            &cookie,
            &[("decision", decision), ("reason", reason)],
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

    async fn statuses(&self, db: &PgPool) -> (String, String, Option<String>) {
        sqlx::query_as(
            "select p.status::text, s.status::text, s.decision_outcome::text
             from polls p join subjects s on s.id = p.subject_id where p.id = $1",
        )
        .bind(self.poll)
        .fetch_one(db)
        .await
        .unwrap()
    }
}

#[sqlx::test]
async fn a_majority_of_the_cs_certifies_and_the_subject_is_decided(db: PgPool) {
    let building = building(&db).await;
    let reply = building.decide(&db, building.alice, "certify", "").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert!(
        building
            .page(&db, building.dan)
            .await
            .contains("1 certification sur les 2 nécessaires")
    );
    assert_eq!(
        building.statuses(&db).await,
        ("closed".into(), "open".into(), None)
    );

    building.decide(&db, building.bob, "certify", "").await;
    assert_eq!(
        building.statuses(&db).await,
        ("certified".into(), "decided".into(), Some("adopted".into()))
    );
    let page = building.page(&db, building.dan).await;
    assert!(page.contains("Résultat certifié"));
    assert!(page.contains("Décidé : adopté"));
}

#[sqlx::test]
async fn refusing_to_certify_needs_a_reason(db: PgPool) {
    let building = building(&db).await;
    let reply = building.decide(&db, building.alice, "refuse", "  ").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply
            .body
            .contains("Indiquez pourquoi vous refusez de certifier")
    );
    let votes: i64 = sqlx::query_scalar("select count(*) from cs_motion_votes")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(votes, 0);
}

#[sqlx::test]
async fn the_result_is_not_certified_once_a_majority_can_no_longer_certify(db: PgPool) {
    let building = building(&db).await;
    building
        .decide(&db, building.alice, "refuse", "Trop peu de participation.")
        .await;
    assert_eq!(
        building.statuses(&db).await.0,
        "closed",
        "one refusal of three"
    );
    building
        .decide(&db, building.bob, "refuse", "Proposition mal formulée.")
        .await;
    assert_eq!(
        building.statuses(&db).await,
        ("not_certified".into(), "open".into(), None)
    );
    let page = building.page(&db, building.alice).await;
    assert!(page.contains("Vote non certifié"));
    assert!(page.contains("Trop peu de participation."));
    assert!(page.contains("Ouvrir un scrutin"), "a new poll is possible");
}

#[sqlx::test]
async fn only_cs_members_decide_and_only_once(db: PgPool) {
    let building = building(&db).await;
    assert_eq!(
        building
            .decide(&db, building.dan, "certify", "")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    building.decide(&db, building.alice, "certify", "").await;
    assert_eq!(
        building
            .decide(&db, building.alice, "refuse", "Je change d'avis.")
            .await
            .status,
        StatusCode::CONFLICT
    );
    let votes: i64 = sqlx::query_scalar("select count(*) from cs_motion_votes")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(votes, 1);
}

#[sqlx::test]
async fn the_history_names_the_cs_member_and_their_decision(db: PgPool) {
    let building = building(&db).await;
    building
        .decide(&db, building.carol, "refuse", "Trop peu de participation.")
        .await;
    let page = building.page(&db, building.dan).await;
    assert!(
        page.contains("A refusé de certifier le résultat : « Trop peu de participation. »"),
        "{page}"
    );
}

#[sqlx::test]
async fn every_member_is_told_the_certified_result_without_names(db: PgPool) {
    let building = building(&db).await;
    building.decide(&db, building.alice, "certify", "").await;
    building.decide(&db, building.bob, "certify", "").await;
    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 4, "every member, CS included");
    let email = &emails[0];
    assert_eq!(email.subject, "Décision adoptée : « Interphone »");
    for expected in [
        "Oui : 300 tantièmes",
        "Non : 200 tantièmes",
        "2 foyers sur 4 ont voté",
        "transmise au Syndic",
        "/decisions",
    ] {
        assert!(email.text.contains(expected), "{expected}:\n{}", email.text);
    }
    assert!(!email.text.contains("Test User"));
}

#[sqlx::test]
async fn every_member_is_told_why_the_result_was_not_certified(db: PgPool) {
    let building = building(&db).await;
    building
        .decide(&db, building.alice, "refuse", "Trop peu de participation.")
        .await;
    building
        .decide(&db, building.bob, "refuse", "Proposition mal formulée.")
        .await;
    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 4);
    let email = &emails[0];
    assert_eq!(email.subject, "Vote non certifié : « Interphone »");
    assert!(email.text.contains("Trop peu de participation."));
    assert!(email.text.contains("Proposition mal formulée."));
    assert!(email.text.contains("Le sujet reste ouvert"));
    assert!(!email.text.contains("Test User"));
}

/// The closing day at `days` later, at `time` in Paris.
async fn days_after_closing(db: &PgPool, poll: Uuid, days: i32, time: &str) -> OffsetDateTime {
    sqlx::query_scalar(
        "select ((((closed_at at time zone 'Europe/Paris')::date + $2)::timestamp + $3::time)
                 at time zone 'Europe/Paris')
         from polls where id = $1",
    )
    .bind(poll)
    .bind(days)
    .bind(time)
    .fetch_one(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn cs_members_who_have_not_decided_are_reminded_on_days_three_and_six(db: PgPool) {
    let building = building(&db).await;
    let sweep = |at: OffsetDateTime| {
        let db = db.clone();
        async move {
            let mut conn = db.acquire().await.unwrap();
            queue_certification_reminders(&mut conn, at).await.unwrap()
        }
    };
    assert_eq!(
        sweep(days_after_closing(&db, building.poll, 3, "08:59").await).await,
        0
    );
    assert_eq!(
        sweep(days_after_closing(&db, building.poll, 3, "09:00").await).await,
        3
    );
    assert_eq!(
        sweep(days_after_closing(&db, building.poll, 4, "09:00").await).await,
        0
    );
    building.decide(&db, building.alice, "certify", "").await;
    send_queued_emails(&db).await;
    assert_eq!(
        sweep(days_after_closing(&db, building.poll, 6, "09:00").await).await,
        2,
        "Bob and Carol, not Alice"
    );
    let emails = send_queued_emails(&db).await;
    assert_eq!(emails.len(), 2);
    assert!(
        emails[0]
            .subject
            .starts_with("Rappel : résultat à certifier")
    );
    assert!(
        emails[0]
            .text
            .contains("1 certification sur les 2 nécessaires")
    );
}

#[sqlx::test]
async fn a_certification_past_its_deadline_is_flagged_to_everyone(db: PgPool) {
    let building = building(&db).await;
    assert!(
        !building
            .page(&db, building.dan)
            .await
            .contains("En retard de validation")
    );
    sqlx::query(
        "update cs_motions
         set created_at = now() - interval '8 days', deadline = now() - interval '1 day'",
    )
    .execute(&db)
    .await
    .unwrap();
    assert!(
        building
            .page(&db, building.dan)
            .await
            .contains("En retard de validation")
    );
}
