//! The subject list (0023): status views, tag filter, French full-text
//! search, pages of 100 with « Afficher plus », and the access rule.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::body::Body;
use axum::http::header::{COOKIE, HOST};
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sqlx::PgPool;
use support::web::{Reply, app, get, sign_in};
use tower::ServiceExt;
use uuid::Uuid;

/// Alice and Bob are members, Paul is on the CS.
struct Building {
    community: support::Community,
    app: Router,
    alice: Uuid,
    bob: Uuid,
    paul: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let paul = support::owner(db, community.id, "paul@example.test").await;
    support::cs_mandate(db, &community, paul).await.unwrap();
    Building {
        app: app(db),
        community,
        alice,
        bob,
        paul,
    }
}

impl Building {
    async fn subject(&self, db: &PgPool, title: &str, opened: bool) -> Uuid {
        support::public_subject(db, self.community.id, self.alice, title, 1, opened).await
    }

    async fn list(&self, db: &PgPool, who: Uuid, query: &str) -> Reply {
        get(
            &self.app,
            "demo",
            &format!("/subjects{query}"),
            Some(&sign_in(db, who).await),
        )
        .await
    }
}

async fn decide(db: &PgPool, subject: Uuid) {
    sqlx::query(
        "update subjects set status = 'decided', decision_outcome = 'adopted', closed_at = now()
         where id = $1",
    )
    .bind(subject)
    .execute(db)
    .await
    .unwrap();
}

async fn abandon(db: &PgPool, subject: Uuid) {
    sqlx::query(
        "update subjects set status = 'abandoned', abandon_reason = 'Réglé autrement.',
                             closed_at = now()
         where id = $1",
    )
    .bind(subject)
    .execute(db)
    .await
    .unwrap();
}

#[sqlx::test]
async fn by_default_only_current_subjects_are_listed(db: PgPool) {
    let building = building(&db).await;
    building.subject(&db, "Sujet ouvert", true).await;
    let decided = building.subject(&db, "Sujet décidé", true).await;
    decide(&db, decided).await;
    let abandoned = building.subject(&db, "Sujet abandonné", true).await;
    abandon(&db, abandoned).await;

    let body = building.list(&db, building.bob, "").await.body;
    assert!(body.contains("Sujet ouvert"));
    assert!(!body.contains("Sujet décidé"));
    assert!(!body.contains("Sujet abandonné"));

    let decided_view = building
        .list(&db, building.bob, "?status=decided")
        .await
        .body;
    assert!(decided_view.contains("Sujet décidé"));
    assert!(!decided_view.contains("Sujet ouvert"));

    let closed_view = building
        .list(&db, building.bob, "?status=closed")
        .await
        .body;
    assert!(closed_view.contains("Sujet abandonné"));

    let all = building.list(&db, building.bob, "?status=all").await.body;
    for title in ["Sujet ouvert", "Sujet décidé", "Sujet abandonné"] {
        assert!(all.contains(title), "{title}");
    }
}

#[sqlx::test]
async fn the_cs_sees_subjects_to_validate_first(db: PgPool) {
    let building = building(&db).await;
    building.subject(&db, "En attente", false).await;
    building.subject(&db, "Ouvert plus récent", true).await;
    let body = building.list(&db, building.paul, "").await.body;
    assert!(body.find("En attente").unwrap() < body.find("Ouvert plus récent").unwrap());
}

#[sqlx::test]
async fn an_unknown_view_is_not_found(db: PgPool) {
    let building = building(&db).await;
    let reply = building.list(&db, building.bob, "?status=everything").await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn a_tag_filters_the_list_and_can_be_cleared(db: PgPool) {
    let building = building(&db).await;
    let tagged = building.subject(&db, "Ravalement", true).await;
    building.subject(&db, "Vélos", true).await;
    let tag: Uuid = sqlx::query_scalar(
        "insert into tags (community_id, name) values ($1, 'Travaux') returning id",
    )
    .bind(building.community.id)
    .fetch_one(&db)
    .await
    .unwrap();
    sqlx::query("insert into subject_tags (subject_id, tag_id, community_id) values ($1, $2, $3)")
        .bind(tagged)
        .bind(tag)
        .bind(building.community.id)
        .execute(&db)
        .await
        .unwrap();
    let all = building.list(&db, building.bob, "").await.body;
    assert!(all.contains("href=\"/subjects?tag=Travaux\""), "{all}");
    let body = building.list(&db, building.bob, "?tag=travaux").await.body;
    assert!(body.contains("Ravalement"));
    assert!(!body.contains("Vélos"));
    assert!(body.contains("avec l'étiquette travaux"), "{body}");
    assert!(
        body.contains("aria-current=\"true\" title=\"Retirer ce filtre\">Travaux"),
        "the tag chip shows as the current filter whatever its case: {body}"
    );
    assert!(body.contains("1 sujet en cours"), "{body}");
}

#[sqlx::test]
async fn search_ignores_accents_and_plurals(db: PgPool) {
    let building = building(&db).await;
    building
        .subject(&db, "Panne d'électricité au sous-sol", true)
        .await;
    building
        .subject(&db, "Fuites dans le local vélos", true)
        .await;
    building.subject(&db, "Interphone", true).await;
    let body = building
        .list(&db, building.bob, "?q=electricite")
        .await
        .body;
    assert!(body.contains("Panne d"));
    assert!(!body.contains("Interphone"));
    let body = building.list(&db, building.bob, "?q=fuite").await.body;
    assert!(body.contains("Fuites dans le local"));
    let none = building.list(&db, building.bob, "?q=ascenseur").await.body;
    assert!(none.contains("Aucun sujet ne correspond"), "{none}");
}

#[sqlx::test]
async fn search_never_finds_a_subject_hidden_from_the_reader(db: PgPool) {
    let building = building(&db).await;
    support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Infiltration confidentielle",
        &[building.paul],
        true,
    )
    .await;
    let outsider = building
        .list(&db, building.bob, "?q=infiltration")
        .await
        .body;
    assert!(!outsider.contains("Infiltration confidentielle"));
    let participant = building
        .list(&db, building.paul, "?q=infiltration")
        .await
        .body;
    assert!(participant.contains("Infiltration confidentielle"));
}

#[sqlx::test]
async fn a_hundred_subjects_then_more_without_gaps_or_repeats(db: PgPool) {
    let building = building(&db).await;
    for n in 0..105 {
        building
            .subject(&db, &format!("Sujet n°{n:03}"), true)
            .await;
    }
    let first = building.list(&db, building.bob, "").await.body;
    assert_eq!(first.matches("class=\"subject card ").count(), 100);
    let next = first
        .split("href=\"/subjects?after=")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("a link to the next subjects");
    let second = building
        .list(&db, building.bob, &format!("?after={next}"))
        .await
        .body;
    assert_eq!(second.matches("class=\"subject card ").count(), 5);
    assert!(!second.contains("Afficher plus"));
    for n in 0..105 {
        let title = format!("Sujet n°{n:03}");
        assert_eq!(
            first.matches(&title).count() + second.matches(&title).count(),
            1,
            "{title}"
        );
    }

    let cookie = sign_in(&db, building.bob).await;
    let response = building
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/subjects?after={next}"))
                .header(HOST, "demo.localhost")
                .header(COOKIE, cookie)
                .header("hx-request", "true")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers().get("vary").unwrap(), "HX-Request");
    let partial = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(!partial.contains("<html"), "htmx gets the items only");
    assert_eq!(partial.matches("class=\"subject card ").count(), 5);
}

#[sqlx::test]
async fn search_forgives_typos_missing_letters_and_case(db: PgPool) {
    let building = building(&db).await;
    building.subject(&db, "Ascenseur en panne", true).await;
    building.subject(&db, "Interphone du hall", true).await;
    for (typed, expected) in [
        ("acsenseur", "Ascenseur en panne"),
        ("ASCENSSEUR", "Ascenseur en panne"),
        ("interfone", "Interphone du hall"),
        ("asc", "Ascenseur en panne"),
    ] {
        let body = building
            .list(&db, building.bob, &format!("?q={typed}"))
            .await
            .body;
        assert!(body.contains(expected), "{typed} should find {expected}");
    }
    let nothing = building.list(&db, building.bob, "?q=zzz").await.body;
    assert!(nothing.contains("Aucun sujet ne correspond"));
}

#[sqlx::test]
async fn a_word_found_only_in_the_description_finds_the_subject(db: PgPool) {
    let building = building(&db).await;
    building.subject(&db, "Sous-sol", true).await;
    let body = building.list(&db, building.bob, "?q=paragraphe").await.body;
    assert!(body.contains("Sous-sol"), "the description is searched too");
}

#[sqlx::test]
async fn the_controls_count_the_results_and_offer_each_tag_with_its_count(db: PgPool) {
    let building = building(&db).await;
    let first = building.subject(&db, "Ravalement", true).await;
    let second = building.subject(&db, "Toiture", true).await;
    building.subject(&db, "Vélos", true).await;
    let tag: Uuid = sqlx::query_scalar(
        "insert into tags (community_id, name) values ($1, 'Travaux') returning id",
    )
    .bind(building.community.id)
    .fetch_one(&db)
    .await
    .unwrap();
    for subject in [first, second] {
        sqlx::query(
            "insert into subject_tags (subject_id, tag_id, community_id) values ($1, $2, $3)",
        )
        .bind(subject)
        .bind(tag)
        .bind(building.community.id)
        .execute(&db)
        .await
        .unwrap();
    }
    let body = building.list(&db, building.bob, "").await.body;
    assert!(body.contains("3 sujets en cours"), "{body}");
    assert!(
        body.contains("Travaux <span class=\"count\">(2)</span>"),
        "{body}"
    );
    let filtered = building.list(&db, building.bob, "?tag=Travaux").await.body;
    assert!(filtered.contains("2 sujets en cours"), "{filtered}");
    assert!(
        filtered.contains("href=\"/subjects\" aria-current=\"true\""),
        "a second click clears the tag: {filtered}"
    );
}

/// The summary under the search bar counts every view, whatever the view
/// shown, and follows the search and the tag filter.
#[sqlx::test]
async fn the_summary_counts_each_view_and_the_total(db: PgPool) {
    let building = building(&db).await;
    building.subject(&db, "Interphone en panne", true).await;
    building.subject(&db, "Vélos dans le hall", true).await;
    let decided = building.subject(&db, "Ravalement de la façade", true).await;
    decide(&db, decided).await;
    let closed = building.subject(&db, "Local à vélos", true).await;
    sqlx::query("update subjects set status = 'closed', closed_at = now() where id = $1")
        .bind(closed)
        .execute(&db)
        .await
        .unwrap();

    let page = building.list(&db, building.bob, "").await;
    let summary = r#"<p class="view-counts">En cours : 2 · Décidés : 1 · Clos, abandonnés ou retirés : 1 · Total : 4</p>"#;
    assert!(page.body.contains(summary), "{}", page.body);
    let decided_view = building.list(&db, building.bob, "?status=decided").await;
    assert!(
        decided_view.body.contains(summary),
        "the same counts in every view"
    );

    let search = building
        .list(&db, building.bob, "?status=all&q=v%C3%A9los")
        .await;
    assert!(
        search
            .body
            .contains("En cours : 1 · Décidés : 0 · Clos, abandonnés ou retirés : 1 · Total : 2"),
        "{}",
        search.body
    );
}
