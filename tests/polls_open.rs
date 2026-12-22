//! Opening and configuring a poll (0025): on an open public subject, by its
//! author or the CS, with a snapshot of the households called to vote.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use serde_json::Value;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, sign_in};
use uuid::Uuid;

/// Alice (author, lot 1: 300), Bob (lot 2: 200), Paul (CS, lot 3: 100),
/// Lucie (listed, lot 4: 400, has not joined), Noé (active, no lot).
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
    let lucie_user = support::user(db, "lucie@example.test").await;
    let lucie: Uuid = sqlx::query_scalar(
        "insert into memberships (community_id, user_id, role, status, invited_at)
         values ($1, $2, 'owner', 'listed', null) returning id",
    )
    .bind(community.id)
    .bind(lucie_user)
    .fetch_one(db)
    .await
    .unwrap();
    support::owner(db, community.id, "noe@example.test").await;
    for (number, weight, owner) in [
        ("1", 300, alice),
        ("2", 200, bob),
        ("3", 100, paul),
        ("4", 400, lucie),
    ] {
        let lot = support::lot(db, community.id, number, weight).await;
        support::ownership(db, community.id, lot, owner, "2020-01-01", None).await;
    }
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

/// A date `days` from today in Paris, as the form sends it.
async fn in_days(db: &PgPool, days: i32) -> String {
    sqlx::query_scalar("select ((now() at time zone 'Europe/Paris')::date + $1)::text")
        .bind(days)
        .fetch_one(db)
        .await
        .unwrap()
}

impl Building {
    async fn open(&self, db: &PgPool, who: Uuid, question: &str, last_day: &str) -> Reply {
        post_form(
            &self.app,
            "demo",
            &format!("/subjects/{}/poll", self.subject),
            &sign_in(db, who).await,
            &[("question", question), ("last_day", last_day)],
        )
        .await
    }

    async fn edit(&self, db: &PgPool, who: Uuid, fields: &[(&str, &str)]) -> Reply {
        post_form(
            &self.app,
            "demo",
            &format!("/subjects/{}/poll/edit", self.subject),
            &sign_in(db, who).await,
            fields,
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

async fn poll_id(db: &PgPool) -> Uuid {
    sqlx::query_scalar("select id from polls")
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn the_author_opens_a_poll_for_the_households_who_joined(db: PgPool) {
    let building = building(&db).await;
    let last_day = in_days(&db, 14).await;
    let reply = building
        .open(
            &db,
            building.alice,
            "Remplacer l'interphone par un modèle à badge.",
            &last_day,
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);

    let electors: Vec<(Uuid, i32)> = sqlx::query_as(
        "select owner_membership_id, weight from poll_electors order by weight desc",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(
        electors,
        [
            (building.alice, 300),
            (building.bob, 200),
            (building.paul, 100)
        ],
        "the listed owner and the owner without a lot do not vote"
    );
    let (deadline_day, anonymous): (String, bool) = sqlx::query_as(
        "select ((deadline at time zone 'Europe/Paris') - interval '1 day')::date::text, is_anonymous
         from polls",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((deadline_day, anonymous), (last_day, false));
    let opened: Value =
        sqlx::query_scalar("select data from subject_events where kind = 'poll_opened'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(opened["poll_id"], poll_id(&db).await.to_string());

    let page = building.page(&db, building.bob).await;
    assert!(
        page.contains("Remplacer l&#39;interphone par un modèle à badge.")
            || page.contains("Remplacer l'interphone"),
        "{page}"
    );
    assert!(
        page.contains("3 foyers appelés à voter sur 4 propriétaires"),
        "{page}"
    );
    assert!(page.contains("600 tantièmes"));
    assert!(page.contains("inclus"));
    assert!(page.contains("Scrutin ouvert"));
}

#[sqlx::test]
async fn only_the_author_or_the_cs_opens_a_poll(db: PgPool) {
    let building = building(&db).await;
    let last_day = in_days(&db, 14).await;
    assert_eq!(
        building
            .open(&db, building.bob, "Proposition", &last_day)
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        building
            .open(&db, building.paul, "Proposition", &last_day)
            .await
            .status,
        StatusCode::SEE_OTHER
    );
    let page = building.page(&db, building.bob).await;
    assert!(!page.contains("Ouvrir un scrutin"));
}

#[sqlx::test]
async fn no_poll_on_a_pending_or_private_subject(db: PgPool) {
    let building = building(&db).await;
    let last_day = in_days(&db, 14).await;
    let pending = support::public_subject(
        &db,
        building.community.id,
        building.alice,
        "En attente",
        1,
        false,
    )
    .await;
    let private = support::private_subject(
        &db,
        building.community.id,
        building.alice,
        "Privé",
        &[],
        true,
    )
    .await;
    for subject in [pending, private] {
        let reply = post_form(
            &building.app,
            "demo",
            &format!("/subjects/{subject}/poll"),
            &sign_in(&db, building.alice).await,
            &[("question", "Proposition"), ("last_day", &last_day)],
        )
        .await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{subject}");
    }
    let count: i64 = sqlx::query_scalar("select count(*) from polls")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test]
async fn one_poll_at_a_time(db: PgPool) {
    let building = building(&db).await;
    let last_day = in_days(&db, 14).await;
    building
        .open(&db, building.alice, "Première", &last_day)
        .await;
    let again = building
        .open(&db, building.alice, "Seconde", &last_day)
        .await;
    assert_eq!(again.status, StatusCode::FORBIDDEN);
    let page = building.page(&db, building.alice).await;
    assert!(!page.contains("Ouvrir un scrutin"));
}

#[sqlx::test]
async fn the_deadline_is_three_to_sixty_days_away(db: PgPool) {
    let building = building(&db).await;
    for days in [2, 61] {
        let reply = building
            .open(
                &db,
                building.alice,
                "Proposition",
                &in_days(&db, days).await,
            )
            .await;
        assert_eq!(
            reply.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{days} days"
        );
        assert!(reply.body.contains("entre 3 et 60 jours"), "{}", reply.body);
    }
    for days in [3, 60] {
        let reply = building
            .open(
                &db,
                building.alice,
                "Proposition",
                &in_days(&db, days).await,
            )
            .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{days} days");
        sqlx::query("delete from poll_electors")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("delete from polls").execute(&db).await.unwrap();
    }
}

#[sqlx::test]
async fn a_deadline_change_is_recorded_with_both_dates(db: PgPool) {
    let building = building(&db).await;
    let first = in_days(&db, 14).await;
    building
        .open(&db, building.alice, "Proposition", &first)
        .await;
    let later = in_days(&db, 21).await;
    let reply = building
        .edit(
            &db,
            building.paul,
            &[("question", "Proposition"), ("last_day", &later)],
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let change: Value =
        sqlx::query_scalar("select data from subject_events where kind = 'poll_deadline_changed'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(change["old"], first);
    assert_eq!(change["new"], later);
    let page = building.page(&db, building.alice).await;
    assert!(page.contains("Échéance du scrutin"), "{page}");
}

#[sqlx::test]
async fn the_text_and_anonymity_freeze_once_someone_voted(db: PgPool) {
    let building = building(&db).await;
    let last_day = in_days(&db, 14).await;
    building
        .open(&db, building.alice, "Proposition", &last_day)
        .await;
    let before = building
        .edit(
            &db,
            building.alice,
            &[
                ("question", "Proposition corrigée"),
                ("last_day", &last_day),
            ],
        )
        .await;
    assert_eq!(before.status, StatusCode::SEE_OTHER);
    sqlx::query(
        "insert into poll_votes (poll_id, owner_membership_id, community_id, choice, channel, cast_by_membership_id)
         values ($1, $2, $3, 'yes', 'app', $2)",
    )
    .bind(poll_id(&db).await)
    .bind(building.bob)
    .bind(building.community.id)
    .execute(&db)
    .await
    .unwrap();
    let after = building
        .edit(
            &db,
            building.alice,
            &[
                ("question", "Autre proposition"),
                ("last_day", &last_day),
                ("anonymous", "yes"),
            ],
        )
        .await;
    assert_eq!(after.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(after.body.contains("déjà voté"), "{}", after.body);
    let (question, anonymous): (String, bool) =
        sqlx::query_as("select question, is_anonymous from polls")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(
        (question.as_str(), anonymous),
        ("Proposition corrigée", false)
    );
}

#[sqlx::test]
async fn the_form_suggests_a_deadline_two_weeks_away_and_only_while_no_poll_runs(db: PgPool) {
    let building = building(&db).await;
    let form = |who: Uuid| {
        let db = db.clone();
        let app = building.app.clone();
        let path = format!("/subjects/{}/poll/new", building.subject);
        async move { get(&app, "demo", &path, Some(&sign_in(&db, who).await)).await }
    };
    let page = form(building.alice).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains(&in_days(&db, 14).await),
        "the default last day"
    );
    assert_eq!(
        form(building.bob).await.status,
        StatusCode::FORBIDDEN,
        "not the author nor the CS"
    );
    building
        .open(
            &db,
            building.alice,
            "Changer l'interphone ?",
            &in_days(&db, 10).await,
        )
        .await;
    assert_eq!(
        form(building.alice).await.status,
        StatusCode::FORBIDDEN,
        "one poll at a time"
    );
}

#[sqlx::test]
async fn a_poll_needs_a_proposal_and_a_readable_last_day(db: PgPool) {
    let building = building(&db).await;
    let reply = building.open(&db, building.alice, "   ", "demain").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply
            .body
            .contains("Écrivez la proposition soumise au vote.")
    );
    assert!(reply.body.contains("Indiquez le dernier jour pour voter."));
    let long = "a".repeat(5001);
    let reply = building
        .open(&db, building.alice, &long, &in_days(&db, 10).await)
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("caractères au plus"));
}

#[sqlx::test]
async fn the_edit_form_shows_the_running_poll_and_refuses_a_past_last_day(db: PgPool) {
    let building = building(&db).await;
    building
        .open(
            &db,
            building.alice,
            "Changer l'interphone ?",
            &in_days(&db, 10).await,
        )
        .await;
    let page = get(
        &building.app,
        "demo",
        &format!("/subjects/{}/poll/edit", building.subject),
        Some(&sign_in(&db, building.paul).await),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Changer l&#39;interphone ?"));
    let reply = building
        .edit(
            &db,
            building.alice,
            &[
                ("question", "Changer l'interphone ?"),
                ("last_day", &in_days(&db, -1).await),
            ],
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("ne peut pas être passé"));
    let unchanged = building
        .edit(
            &db,
            building.alice,
            &[
                ("question", "Changer l'interphone ?"),
                ("last_day", &in_days(&db, 10).await),
            ],
        )
        .await;
    assert_eq!(
        unchanged.status,
        StatusCode::SEE_OTHER,
        "nothing to change, nothing recorded"
    );
}
