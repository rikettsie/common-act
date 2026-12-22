//! The decision register (0034): every certified result, filtered by
//! outcome, tag and period (since the last general assembly by default),
//! printable and exportable as CSV.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{app, get, sign_in};
use uuid::Uuid;

/// The last general assembly was 30 days ago. Since then: « Interphone »
/// (adopted 10 days ago, handed to the Syndic and acknowledged) and
/// « Peinture » (rejected 20 days ago). Before it: « Ascenseur » (adopted
/// 60 days ago, tagged « ascenseur ») and « Toiture » (adopted 400 days
/// ago). « Parking » was not certified.
struct Building {
    alice: Uuid,
    syndic: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    support::cs_mandate(db, &community, bob).await.unwrap();
    sqlx::query("update cs_mandates set ag_date = current_date - 30")
        .execute(db)
        .await
        .unwrap();
    let syndic = support::syndic(db, community.id, "gestion@cabinet.test").await;
    let interphone = decision(db, community.id, alice, "Interphone", "adopted", 10).await;
    decision(db, community.id, alice, "Peinture", "rejected", 20).await;
    let lift = decision(db, community.id, alice, "Ascenseur", "adopted", 60).await;
    decision(db, community.id, alice, "Toiture", "adopted", 400).await;
    let parking = support::public_subject(db, community.id, alice, "Parking", 5, true).await;
    let poll = support::poll(db, community.id, parking, alice)
        .await
        .unwrap();
    freeze(db, poll, "not_certified", "adopted", 3).await;
    let mut tx = db.begin().await.unwrap();
    sqlx::query(
        "insert into syndic_handoffs (community_id, subject_id, request_text,
                                      handed_by_membership_id, handed_at, acknowledged_at)
         values ($1, $2, 'Réparer.', $3, now() - interval '9 days', now() - interval '8 days')",
    )
    .bind(community.id)
    .bind(interphone)
    .bind(bob)
    .execute(&mut *tx)
    .await
    .unwrap();
    for status in ["handed_to_syndic", "acknowledged"] {
        sqlx::query(
            "update subjects set status = $2::subject_status, syndic_visible_at = now()
             where id = $1",
        )
        .bind(interphone)
        .bind(status)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    sqlx::query(
        "with tag as (insert into tags (community_id, name)
                      values ($1, 'ascenseur') returning id)
         insert into subject_tags (subject_id, tag_id, community_id)
         select $2, id, $1 from tag",
    )
    .bind(community.id)
    .bind(lift)
    .execute(db)
    .await
    .unwrap();
    Building { alice, syndic }
}

/// A subject decided by a poll certified `days` ago.
async fn decision(
    db: &PgPool,
    community: Uuid,
    author: Uuid,
    title: &str,
    outcome: &str,
    days: i32,
) -> Uuid {
    let subject = support::public_subject(db, community, author, title, days + 20, true).await;
    let poll = support::poll(db, community, subject, author).await.unwrap();
    freeze(db, poll, "certified", outcome, days).await;
    sqlx::query(
        "update subjects set status = 'decided', decision_outcome = $2::decision_outcome,
                             closed_at = now() - make_interval(days => $3)
         where id = $1",
    )
    .bind(subject)
    .bind(outcome)
    .bind(days)
    .execute(db)
    .await
    .unwrap();
    subject
}

/// Closes `poll` `days` ago with frozen results: 300 yes against 200 no
/// when adopted, the reverse when rejected.
async fn freeze(db: &PgPool, poll: Uuid, status: &str, outcome: &str, days: i32) {
    let (yes, no) = if outcome == "adopted" {
        (300, 200)
    } else {
        (200, 300)
    };
    sqlx::query(
        "update polls
         set status = $2::poll_status, outcome = $3::poll_outcome,
             opened_at = now() - make_interval(days => $4 + 15),
             deadline = now() - make_interval(days => $4 + 1),
             closed_at = now() - make_interval(days => $4 + 1),
             certified_at = case when $2 = 'certified'
                                 then now() - make_interval(days => $4) end,
             yes_weight = $5, no_weight = $6, abstain_weight = 50, total_weight = 1000,
             households_voted = 3, households_total = 5
         where id = $1",
    )
    .bind(poll)
    .bind(status)
    .bind(outcome)
    .bind(days)
    .bind(yes)
    .bind(no)
    .execute(db)
    .await
    .unwrap();
}

async fn register(db: &PgPool, member: Uuid, query: &str) -> support::web::Reply {
    let cookie = sign_in(db, member).await;
    get(
        &app(db),
        "demo",
        &format!("/decisions{query}"),
        Some(&cookie),
    )
    .await
}

#[sqlx::test]
async fn the_register_shows_the_decisions_since_the_last_assembly_by_default(db: PgPool) {
    let building = building(&db).await;
    let reply = register(&db, building.alice, "").await;
    assert_eq!(reply.status, StatusCode::OK);
    let page = reply.body;
    let interphone = page.find("Interphone").expect("Interphone listed");
    let paint = page.find("Peinture").expect("Peinture listed");
    assert!(interphone < paint, "latest first");
    for absent in ["Ascenseur", "Toiture", "Parking"] {
        assert!(!page.contains(absent), "{absent} should not be listed");
    }
    assert!(page.contains("Depuis la dernière AG"));
}

#[sqlx::test]
async fn each_decision_shows_its_result_and_the_syndics_follow_up(db: PgPool) {
    let building = building(&db).await;
    let page = register(&db, building.alice, "").await.body;
    for expected in [
        "proposition adoptée",
        "proposition rejetée",
        "Oui : 300",
        "Non : 200",
        "3 foyers sur 5",
        "Transmise au Syndic le",
        "prise en compte le",
    ] {
        assert!(page.contains(expected), "{expected} missing");
    }
}

#[sqlx::test]
async fn the_register_filters_by_outcome_tag_and_period(db: PgPool) {
    let building = building(&db).await;
    let adopted = register(&db, building.alice, "?outcome=adopted").await.body;
    assert!(adopted.contains("Interphone") && !adopted.contains("Peinture"));
    let all = register(&db, building.alice, "?period=all").await.body;
    for title in ["Interphone", "Peinture", "Ascenseur", "Toiture"] {
        assert!(all.contains(title), "{title} in « Toutes »");
    }
    assert!(!all.contains("Parking"), "not certified is no decision");
    let tagged = register(&db, building.alice, "?period=all&tag=ascenseur")
        .await
        .body;
    assert!(tagged.contains("Ascenseur") && !tagged.contains("Interphone"));
    let year: i32 = sqlx::query_scalar(
        "select extract(year from (now() - interval '400 days') at time zone 'Europe/Paris')::int",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    let that_year = register(&db, building.alice, &format!("?period={year}"))
        .await
        .body;
    assert!(that_year.contains("Toiture"));
    assert_eq!(
        register(&db, building.alice, "?period=nonsense")
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test]
async fn the_register_exports_the_filtered_decisions_as_csv(db: PgPool) {
    let building = building(&db).await;
    sqlx::query("update subjects set title = '=HYPERLINK(\"x\")' where title = 'Peinture'")
        .execute(&db)
        .await
        .unwrap();
    let reply = register(&db, building.alice, ".csv?period=all").await;
    assert_eq!(reply.status, StatusCode::OK);
    let csv = reply.body;
    assert!(
        csv.starts_with('\u{feff}'),
        "a byte order mark for spreadsheets"
    );
    let lines: Vec<&str> = csv.trim_end().split("\r\n").collect();
    assert!(lines[0].contains("Date de certification;Sujet;Proposition;Issue"));
    assert_eq!(lines.len(), 5, "a header and four decisions");
    assert!(
        csv.contains("'=HYPERLINK"),
        "no formula reaches the spreadsheet"
    );
    let adopted_only = register(&db, building.alice, ".csv?period=all&outcome=rejected").await;
    assert_eq!(adopted_only.body.trim_end().split("\r\n").count(), 2);
}

#[sqlx::test]
async fn the_syndic_has_no_access_to_the_register(db: PgPool) {
    let building = building(&db).await;
    assert_eq!(
        register(&db, building.syndic, "").await.status,
        StatusCode::NOT_FOUND
    );
}
