//! A subject's progress bar and history (0024).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_empty, post_form, sign_in};
use uuid::Uuid;

/// Alice (author), Paul (CS) and an open public subject of Alice's.
struct Building {
    community: support::Community,
    app: Router,
    alice: Uuid,
    paul: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    sqlx::query("update users set first_name = 'Alice', last_name = 'Martin' where email = 'alice@example.test'")
        .execute(db)
        .await
        .unwrap();
    let paul = support::owner(db, community.id, "paul@example.test").await;
    sqlx::query("update users set first_name = 'Paul', last_name = 'Président' where email = 'paul@example.test'")
        .execute(db)
        .await
        .unwrap();
    support::cs_mandate(db, &community, paul).await.unwrap();
    Building {
        app: app(db),
        community,
        alice,
        paul,
    }
}

impl Building {
    async fn page(&self, db: &PgPool, subject: Uuid) -> Reply {
        get(
            &self.app,
            "demo",
            &format!("/subjects/{subject}"),
            Some(&sign_in(db, self.paul).await),
        )
        .await
    }
}

/// The steps of the progress bar, as `(label, state)`.
fn steps(body: &str) -> Vec<(String, String)> {
    let start = body.find("<ol class=\"progress\"").expect("a progress bar");
    let bar = &body[start..start + body[start..].find("</ol>").unwrap()];
    bar.split("<li class=\"step ")
        .skip(1)
        .map(|item| {
            let state = item.split(['"', ' ']).next().unwrap().to_owned();
            let label = item
                .split("<span class=\"label\">")
                .nth(1)
                .and_then(|rest| rest.split('<').next())
                .unwrap()
                .to_owned();
            (label, state)
        })
        .collect()
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(label, state)| ((*label).to_owned(), (*state).to_owned()))
        .collect()
}

#[sqlx::test]
async fn a_pending_public_subject_shows_the_whole_path_ahead(db: PgPool) {
    let building = building(&db).await;
    let subject =
        support::public_subject(&db, building.community.id, building.alice, "Hall", 1, false).await;
    let body = building.page(&db, subject).await.body;
    assert_eq!(
        steps(&body),
        pairs(&[
            ("En attente de validation", "current"),
            ("Ouvert", "upcoming"),
            ("Décidé", "upcoming"),
            ("Transmis au Syndic", "upcoming"),
            ("Pris en compte", "upcoming"),
            ("Réalisé", "upcoming"),
        ])
    );
    assert!(body.contains("aria-current=\"step\""));
}

#[sqlx::test]
async fn an_open_subject_has_its_first_step_done_and_dated(db: PgPool) {
    let building = building(&db).await;
    let subject =
        support::public_subject(&db, building.community.id, building.alice, "Hall", 1, true).await;
    let body = building.page(&db, subject).await.body;
    assert_eq!(
        steps(&body)[..2],
        pairs(&[("En attente de validation", "done"), ("Ouvert", "current")])
    );
    assert!(body.contains("<span class=\"date\">"), "dated steps");
}

#[sqlx::test]
async fn a_private_subject_has_two_steps_only(db: PgPool) {
    let building = building(&db).await;
    let subject = support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Entre nous",
        &[],
        true,
    )
    .await;
    let body = building.page(&db, subject).await.body;
    assert_eq!(
        steps(&body),
        pairs(&[("En attente de validation", "done"), ("Ouvert", "current")])
    );
}

#[sqlx::test]
async fn a_rejected_proposal_stops_at_its_decision(db: PgPool) {
    let building = building(&db).await;
    let subject =
        support::public_subject(&db, building.community.id, building.alice, "Hall", 1, true).await;
    sqlx::query(
        "update subjects set status = 'decided', decision_outcome = 'rejected', closed_at = now()
         where id = $1",
    )
    .bind(subject)
    .execute(&db)
    .await
    .unwrap();
    let body = building.page(&db, subject).await.body;
    assert_eq!(
        steps(&body),
        pairs(&[
            ("En attente de validation", "done"),
            ("Ouvert", "done"),
            ("Décidé : rejeté", "ending"),
        ])
    );
}

#[sqlx::test]
async fn a_withdrawn_subject_ends_where_it_stopped(db: PgPool) {
    let building = building(&db).await;
    let subject =
        support::public_subject(&db, building.community.id, building.alice, "Hall", 1, false).await;
    post_empty(
        &building.app,
        "demo",
        &format!("/subjects/{subject}/withdraw"),
        &sign_in(&db, building.alice).await,
    )
    .await;
    let body = building.page(&db, subject).await.body;
    assert_eq!(
        steps(&body),
        pairs(&[
            ("En attente de validation", "done"),
            ("Retiré par son auteur", "ending"),
        ])
    );
}

#[sqlx::test]
async fn the_history_tells_what_happened_in_order_with_who_did_it(db: PgPool) {
    let building = building(&db).await;
    let created = post_form(
        &building.app,
        "demo",
        "/subjects/new",
        &sign_in(&db, building.alice).await,
        &[
            ("title", "Local vélos"),
            ("description", "Il déborde."),
            ("visibility", "public"),
            ("tags", "Vélos"),
        ],
    )
    .await;
    let path = created.location.unwrap();
    post_empty(
        &building.app,
        "demo",
        &format!("{path}/validate"),
        &sign_in(&db, building.paul).await,
    )
    .await;
    let body = get(
        &building.app,
        "demo",
        &path,
        Some(&sign_in(&db, building.paul).await),
    )
    .await
    .body;
    let history = &body[body.find("Historique du sujet").expect("a history")..];
    let proposed = history.find("Sujet proposé").expect("created");
    let tagged = history.find("Étiquette « Vélos » ajoutée").expect("tagged");
    let opened = history.find("Sujet validé et ouvert").expect("validated");
    assert!(proposed < tagged && tagged < opened, "{history}");
    assert!(history.contains("Alice Martin"));
    assert!(history.contains("Paul Président"));
}

#[sqlx::test]
async fn enabling_the_read_only_link_reads_in_the_history(db: PgPool) {
    let building = building(&db).await;
    let subject =
        support::public_subject(&db, building.community.id, building.alice, "Hall", 1, true).await;
    sqlx::query(
        "insert into subject_events (community_id, subject_id, actor_kind, actor_membership_id, kind)
         values ($1, $2, 'member', $3, 'permalink_enabled')",
    )
    .bind(building.community.id)
    .bind(subject)
    .bind(building.paul)
    .execute(&db)
    .await
    .unwrap();
    let page = building.page(&db, subject).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains("Lien de partage en lecture seule activé")
    );
}
