//! Closing a poll (0029): once its deadline passes, the sweeper closes it,
//! freezes its results, opens the CS certification motion and sends
//! email 08 to the CS.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use common_act::jobs::sweeper::close_due_polls;
use sqlx::PgPool;
use support::web::{app, get, send_queued_emails, sign_in};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

/// Alice (300, CS) votes yes, Bob (200, CS) no, Carol (100) abstains, Dan
/// (50) does not vote.
struct Building {
    dan: Uuid,
    subject: Uuid,
    poll: Uuid,
}

async fn building(db: &PgPool, with_cs: bool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let carol = support::owner(db, community.id, "carol@example.test").await;
    let dan = support::owner(db, community.id, "dan@example.test").await;
    if with_cs {
        support::cs_mandate(db, &community, alice).await.unwrap();
        support::cs_mandate(db, &community, bob).await.unwrap();
    }
    let subject = support::public_subject(db, community.id, alice, "Interphone", 3, true).await;
    let poll = support::poll(db, community.id, subject, alice)
        .await
        .unwrap();
    for (owner, weight) in [(alice, 300), (bob, 200), (carol, 100), (dan, 50)] {
        support::elector(db, community.id, poll, owner, weight).await;
    }
    for (owner, choice) in [(alice, "yes"), (bob, "no"), (carol, "abstain")] {
        support::vote(db, community.id, poll, owner, owner)
            .await
            .unwrap();
        sqlx::query("update poll_votes set choice = $3::vote_choice where poll_id = $1 and owner_membership_id = $2")
            .bind(poll)
            .bind(owner)
            .bind(choice)
            .execute(db)
            .await
            .unwrap();
    }
    Building { dan, subject, poll }
}

async fn deadline(db: &PgPool, poll: Uuid) -> OffsetDateTime {
    sqlx::query_scalar("select deadline from polls where id = $1")
        .bind(poll)
        .fetch_one(db)
        .await
        .unwrap()
}

async fn sweep(db: &PgPool, at: OffsetDateTime) -> u64 {
    let mut conn = db.acquire().await.unwrap();
    close_due_polls(&mut conn, at).await.unwrap()
}

/// Closes the poll as the sweeper would, a minute after its deadline.
async fn close(db: &PgPool, poll: Uuid) {
    let after = deadline(db, poll).await + Duration::minutes(1);
    assert_eq!(sweep(db, after).await, 1);
}

#[sqlx::test]
async fn a_poll_closes_once_after_its_deadline_with_its_results_frozen(db: PgPool) {
    let building = building(&db, true).await;
    let end = deadline(&db, building.poll).await;
    assert_eq!(
        sweep(&db, end - Duration::minutes(1)).await,
        0,
        "not before"
    );
    assert_eq!(sweep(&db, end + Duration::minutes(1)).await, 1);
    assert_eq!(sweep(&db, end + Duration::minutes(2)).await, 0, "only once");
    let frozen: (String, String, i64, i64, i64, i64, i32, i32) = sqlx::query_as(
        "select status::text, outcome::text, yes_weight, no_weight, abstain_weight, total_weight,
                households_voted, households_total
         from polls where id = $1",
    )
    .bind(building.poll)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(
        frozen,
        ("closed".into(), "adopted".into(), 300, 200, 100, 650, 3, 4)
    );
}

#[sqlx::test]
async fn closing_opens_a_certification_motion_for_a_majority_of_the_cs(db: PgPool) {
    let building = building(&db, true).await;
    close(&db, building.poll).await;
    let motion: (String, String, i16, i16, bool) = sqlx::query_as(
        "select m.kind::text, m.status::text, m.cs_size, m.majority_required,
                (m.deadline at time zone 'Europe/Paris')::date
                    = (closed_at at time zone 'Europe/Paris')::date + 8
         from cs_motions m join polls p on p.id = m.poll_id where p.id = $1",
    )
    .bind(building.poll)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(
        motion,
        ("poll_certification".into(), "pending".into(), 2, 2, true),
        "seven full days after the closing day"
    );
}

#[sqlx::test]
async fn the_cs_is_told_the_results_without_the_voters_names(db: PgPool) {
    let building = building(&db, true).await;
    close(&db, building.poll).await;
    let emails = send_queued_emails(&db).await;
    let mut to: Vec<String> = emails
        .iter()
        .map(|email| email.to.email.to_string())
        .collect();
    to.sort();
    assert_eq!(to, ["alice@example.test", "bob@example.test"]);
    let email = &emails[0];
    assert_eq!(
        email.subject,
        "À certifier : résultat du vote « Interphone »"
    );
    for expected in [
        "Oui : 300 tantièmes",
        "Non : 200 tantièmes",
        "Abstention : 100 tantièmes",
        "Résultat provisoire : proposition adoptée",
        "3 foyers sur 4 ont voté",
        "92 % des tantièmes",
        "2 membres du conseil syndical sur 2",
        "Certifier ou refuser",
        &format!("/subjects/{}#poll", building.subject),
    ] {
        assert!(
            email.text.contains(expected),
            "{expected} missing:\n{}",
            email.text
        );
    }
    assert!(!email.text.contains("Test User"), "no voter names");
    assert!(email.html.contains("Certifier ou refuser"));
}

#[sqlx::test]
async fn a_poll_without_yes_or_no_votes_is_rejected_for_lack_of_votes(db: PgPool) {
    let building = building(&db, true).await;
    sqlx::query("delete from poll_votes where poll_id = $1 and choice <> 'abstain'")
        .bind(building.poll)
        .execute(&db)
        .await
        .unwrap();
    close(&db, building.poll).await;
    let outcome: String = sqlx::query_scalar("select outcome::text from polls where id = $1")
        .bind(building.poll)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(outcome, "rejected_no_votes");
}

#[sqlx::test]
async fn without_a_cs_the_poll_still_closes_but_no_motion_is_opened(db: PgPool) {
    let building = building(&db, false).await;
    close(&db, building.poll).await;
    let motions: i64 = sqlx::query_scalar("select count(*) from cs_motions where poll_id = $1")
        .bind(building.poll)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(motions, 0);
    assert!(send_queued_emails(&db).await.is_empty());
}

#[sqlx::test]
async fn the_subject_page_shows_the_provisional_result_and_no_vote_buttons(db: PgPool) {
    let building = building(&db, true).await;
    close(&db, building.poll).await;
    let cookie = sign_in(&db, building.dan).await;
    let page = get(
        &app(&db),
        "demo",
        &format!("/subjects/{}", building.subject),
        Some(&cookie),
    )
    .await
    .body;
    for expected in [
        "Résultat provisoire : proposition adoptée",
        "Oui : 300 tantièmes (1 foyer)",
        "en attente de certification par le conseil syndical (accord de 2 membres sur 2 requis",
        "Vote terminé",
        "Le vote s&#39;est terminé : proposition adoptée",
    ] {
        assert!(page.contains(expected), "{expected} missing");
    }
    assert!(!page.contains("name=\"choice\""), "no vote buttons");
    assert!(
        !page.contains("<details class=\"partial\""),
        "results shown, not folded"
    );
}
