//! The conseil syndical page and recording a general assembly.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, sign_in};
use uuid::Uuid;

struct Building {
    community: support::Community,
    app: Router,
    /// Current CS member (AG of 2025-06-01), signed in.
    president: Uuid,
    cookie: String,
    alice: Uuid,
    bob: Uuid,
    /// Bob's co-member.
    bea: Uuid,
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

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let president = support::owner(db, community.id, "paul@example.test").await;
    named(db, "paul@example.test", "Paul", "Président").await;
    sqlx::query(
        "insert into cs_mandates (community_id, membership_id, ag_date, created_by)
         values ($1, $2, '2025-06-01', $3)",
    )
    .bind(community.id)
    .bind(president)
    .bind(community.admin_user)
    .execute(db)
    .await
    .unwrap();
    let alice = support::owner(db, community.id, "alice@example.test").await;
    named(db, "alice@example.test", "Alice", "Martin").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    named(db, "bob@example.test", "Bob", "Durand").await;
    let bea = support::co_member(db, community.id, bob, "bea@example.test").await;
    named(db, "bea@example.test", "Béa", "Durand").await;
    let cookie = sign_in(db, president).await;
    Building {
        community,
        app: app(db),
        president,
        cookie,
        alice,
        bob,
        bea,
    }
}

impl Building {
    /// Sends the AG form, then confirms its summary: what a CS member does.
    async fn assembly(&self, date: &str, members: &[Uuid], written_mandate: bool) -> Reply {
        self.send_assembly(date, members, written_mandate, Some(("confirm", "yes")))
            .await
    }

    /// Sends the AG form only: the summary, nothing recorded.
    async fn preview(&self, date: &str, members: &[Uuid], written_mandate: bool) -> Reply {
        self.send_assembly(date, members, written_mandate, None)
            .await
    }

    async fn send_assembly(
        &self,
        date: &str,
        members: &[Uuid],
        written_mandate: bool,
        extra: Option<(&str, &str)>,
    ) -> Reply {
        let ids: Vec<String> = members.iter().map(Uuid::to_string).collect();
        let mut form = vec![("ag_date", date)];
        form.extend(ids.iter().map(|id| ("member", id.as_str())));
        if written_mandate {
            form.push(("written_mandate", "yes"));
        }
        form.extend(extra);
        post_form(&self.app, "demo", "/cs/assembly", &self.cookie, &form).await
    }
}

async fn current_cs(db: &PgPool) -> Vec<(Uuid, String)> {
    sqlx::query_as(
        "select membership_id, ag_date::text from cs_mandates where ended_on is null
         order by membership_id",
    )
    .fetch_all(db)
    .await
    .unwrap()
}

fn sorted(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort();
    ids
}

#[sqlx::test]
async fn every_member_sees_the_composition_but_only_the_cs_sees_the_form(db: PgPool) {
    let building = building(&db).await;
    let alice_cookie = sign_in(&db, building.alice).await;
    let page = get(&building.app, "demo", "/cs", Some(&alice_cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains("Paul Président : mandat issu de l'AG du 01/06/2025"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("/cs/assembly"));

    let syndic = support::syndic(&db, building.community.id, "syndic@example.test").await;
    let syndic_cookie = sign_in(&db, syndic).await;
    assert_eq!(
        get(&building.app, "demo", "/cs", Some(&syndic_cookie))
            .await
            .status,
        StatusCode::OK
    );

    let cs_page = get(&building.app, "demo", "/cs", Some(&building.cookie)).await;
    assert!(
        !cs_page.body.contains("action=\"/cs"),
        "no form changes the CS from this page: {}",
        cs_page.body
    );
    assert!(cs_page.body.contains("href=\"/cs/assembly\""));
    assert!(cs_page.body.contains("inscrites dans l'historique"));

    let form = get(
        &building.app,
        "demo",
        "/cs/assembly",
        Some(&building.cookie),
    )
    .await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(form.body.contains("action=\"/cs/assembly\""));
    assert!(
        form.body
            .contains(&format!("value=\"{}\" checked", building.president)),
        "current members are ticked"
    );
    assert_eq!(
        get(&building.app, "demo", "/cs/assembly", Some(&alice_cookie))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
}

#[sqlx::test]
async fn an_assembly_is_summed_up_before_anything_is_recorded(db: PgPool) {
    let building = building(&db).await;
    let summary = building
        .preview("2026-06-12", &[building.alice, building.bob], false)
        .await;
    assert_eq!(summary.status, StatusCode::OK, "{}", summary.body);
    assert!(
        summary.body.contains("AG du 12/06/2026"),
        "{}",
        summary.body
    );
    let leaving = summary
        .body
        .find("Quittent le conseil syndical")
        .expect("who leaves");
    let joining = summary
        .body
        .find("Entrent au conseil syndical")
        .expect("who joins");
    let president = summary.body.find("Paul Président").expect("the president");
    assert!(
        leaving < president && president < joining,
        "the president leaves"
    );
    assert!(summary.body[joining..].contains("Alice Martin"));
    assert!(summary.body[joining..].contains("Bob Durand"));
    assert!(
        summary
            .body
            .contains("Confirmer l'enregistrement de l'AG du 12/06/2026")
    );
    assert_eq!(current_cs(&db).await.len(), 1, "nothing recorded yet");
    assert_eq!(current_cs(&db).await[0].0, building.president);

    let corrected = building
        .send_assembly(
            "2026-06-12",
            &[building.alice, building.bob],
            false,
            Some(("action", "edit")),
        )
        .await;
    assert_eq!(corrected.status, StatusCode::OK);
    assert!(
        corrected.body.contains("value=\"2026-06-12\""),
        "the form comes back filled"
    );
    assert!(
        corrected
            .body
            .contains(&format!("value=\"{}\" checked", building.alice))
    );
    assert_eq!(current_cs(&db).await.len(), 1);
}

#[sqlx::test]
async fn an_assembly_replaces_the_mandates_and_keeps_the_history(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .assembly("2026-06-12", &[building.president, building.alice], false)
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);

    assert_eq!(
        current_cs(&db).await,
        sorted(vec![building.president, building.alice])
            .into_iter()
            .map(|id| (id, "2026-06-12".to_owned()))
            .collect::<Vec<_>>()
    );
    let ended: String =
        sqlx::query_scalar("select ended_on::text from cs_mandates where ag_date = '2025-06-01'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(ended, "2026-06-12");
    let kinds: Vec<String> = sqlx::query_scalar("select kind from community_events order by id")
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(
        kinds,
        [
            "cs_mandate_ended",
            "cs_mandate_started",
            "cs_mandate_started"
        ]
    );

    let page = get(&building.app, "demo", "/cs", Some(&building.cookie)).await;
    assert!(page.body.contains("Mandats passés"));
    assert!(page.body.contains("AG du 01/06/2025, fin le 12/06/2026"));
}

#[sqlx::test]
async fn adding_someone_to_the_same_assembly_keeps_the_current_mandates(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .assembly("2025-06-01", &[building.president, building.alice], false)
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);

    assert_eq!(
        sorted(
            current_cs(&db)
                .await
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        ),
        sorted(vec![building.president, building.alice])
    );
    let mandates_of_the_president: i64 =
        sqlx::query_scalar("select count(*) from cs_mandates where membership_id = $1")
            .bind(building.president)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(mandates_of_the_president, 1, "no zero-length past mandate");
    let ended: i64 =
        sqlx::query_scalar("select count(*) from community_events where kind = 'cs_mandate_ended'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(ended, 0);
}

#[sqlx::test]
async fn unticking_someone_of_the_same_assembly_ends_their_mandate(db: PgPool) {
    let building = building(&db).await;
    building
        .assembly("2025-06-01", &[building.president, building.alice], false)
        .await;
    let reply = building
        .assembly("2025-06-01", &[building.president], false)
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(
        current_cs(&db)
            .await
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        vec![building.president]
    );
}

#[sqlx::test]
async fn the_cs_cannot_be_left_empty(db: PgPool) {
    let building = building(&db).await;
    let reply = building.assembly("2026-06-12", &[], false).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("ne peut pas être vide"));
    assert_eq!(current_cs(&db).await.len(), 1);
}

#[sqlx::test]
async fn dates_in_the_future_or_before_the_current_ag_are_refused(db: PgPool) {
    let building = building(&db).await;
    let future = building
        .assembly("2999-01-01", &[building.alice], false)
        .await;
    assert_eq!(future.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(future.body.contains("dans le futur"));
    let earlier = building
        .assembly("2025-01-01", &[building.alice], false)
        .await;
    assert_eq!(earlier.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(earlier.body.contains("AG du 01/06/2025"));
    assert_eq!(current_cs(&db).await[0].0, building.president);
}

#[sqlx::test]
async fn a_co_member_needs_the_written_mandate_box(db: PgPool) {
    let building = building(&db).await;
    let without = building
        .assembly("2026-06-12", &[building.bea], false)
        .await;
    assert_eq!(without.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(without.body.contains("mandat écrit exprès"));
    let with = building.assembly("2026-06-12", &[building.bea], true).await;
    assert_eq!(with.status, StatusCode::SEE_OTHER);
    assert_eq!(current_cs(&db).await[0].0, building.bea);
}

#[sqlx::test]
async fn an_owner_and_their_co_member_cannot_sit_together(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .assembly("2026-06-12", &[building.bob, building.bea], true)
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply
            .body
            .contains("Bob Durand et Béa Durand sont du même foyer")
    );
}

#[sqlx::test]
async fn only_active_owners_and_co_members_can_be_designated(db: PgPool) {
    let building = building(&db).await;
    let listed = support::listed_owner(&db, building.community.id, "listed@example.test").await;
    let reply = building.assembly("2026-06-12", &[listed], false).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply
            .body
            .contains("pas un propriétaire ou co-membre inscrit")
    );
}

#[sqlx::test]
async fn a_member_outside_the_cs_cannot_record_an_assembly(db: PgPool) {
    let building = building(&db).await;
    let cookie = sign_in(&db, building.alice).await;
    let reply = post_form(
        &building.app,
        "demo",
        "/cs/assembly",
        &cookie,
        &[
            ("ag_date", "2026-06-12"),
            ("member", &building.alice.to_string()),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

mod ending {
    use super::*;

    async fn end(building: &Building, member: Uuid, date: &str) -> Reply {
        post_form(
            &building.app,
            "demo",
            &format!("/cs/mandates/{member}/end"),
            &building.cookie,
            &[("ended_on", date)],
        )
        .await
    }

    #[sqlx::test]
    async fn ending_a_mandate_records_its_date(db: PgPool) {
        let building = building(&db).await;
        building
            .assembly("2026-06-12", &[building.president, building.alice], false)
            .await;
        let reply = end(&building, building.alice, "2026-09-01").await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
        let ended: String = sqlx::query_scalar(
            "select ended_on::text from cs_mandates where membership_id = $1 and ag_date = '2026-06-12'",
        )
        .bind(building.alice)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(ended, "2026-09-01");
        assert_eq!(current_cs(&db).await.len(), 1);
    }

    #[sqlx::test]
    async fn ending_a_mandate_goes_through_a_page_that_names_the_person(db: PgPool) {
        let building = building(&db).await;
        building
            .assembly("2026-06-12", &[building.president, building.alice], false)
            .await;
        let cs_page = get(&building.app, "demo", "/cs", Some(&building.cookie)).await;
        let url = format!("/cs/mandates/{}/end", building.alice);
        assert!(cs_page.body.contains(&format!("href=\"{url}\"")));
        let page = get(&building.app, "demo", &url, Some(&building.cookie)).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(
            page.body
                .contains("Mettre fin au mandat d&#39;Alice Martin"),
            "{}",
            page.body
        );
        assert!(page.body.contains("AG du 12/06/2026"));
        assert!(page.body.contains("href=\"/cs\""), "a way back");
    }

    #[sqlx::test]
    async fn the_last_mandate_cannot_end(db: PgPool) {
        let building = building(&db).await;
        let page = get(&building.app, "demo", "/cs", Some(&building.cookie)).await;
        assert!(
            !page.body.contains("/end\""),
            "no end button for the last member"
        );
        let reply = end(&building, building.president, "2026-01-01").await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(reply.body.contains("dernier membre du conseil syndical"));
        assert_eq!(current_cs(&db).await.len(), 1);
    }

    #[sqlx::test]
    async fn end_date_must_fall_within_the_mandate(db: PgPool) {
        let building = building(&db).await;
        building
            .assembly("2026-06-12", &[building.president, building.alice], false)
            .await;
        let before = end(&building, building.alice, "2026-06-11").await;
        assert_eq!(before.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(before.body.contains("AG du 12/06/2026"));
        let future = end(&building, building.alice, "2999-01-01").await;
        assert_eq!(future.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(future.body.contains("dans le futur"));
        assert_eq!(current_cs(&db).await.len(), 2);
    }

    #[sqlx::test]
    async fn ending_ones_own_mandate_closes_the_cs_pages(db: PgPool) {
        let building = building(&db).await;
        building
            .assembly("2026-06-12", &[building.president, building.alice], false)
            .await;
        let reply = end(&building, building.president, "2026-09-01").await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER);
        let lots = get(&building.app, "demo", "/lots", Some(&building.cookie)).await;
        assert_eq!(lots.status, StatusCode::FORBIDDEN);
        let cs_page = get(&building.app, "demo", "/cs", Some(&building.cookie)).await;
        assert!(!cs_page.body.contains("/cs/assembly"));
    }

    #[sqlx::test]
    async fn someone_without_a_mandate_has_nothing_to_end(db: PgPool) {
        let building = building(&db).await;
        let reply = end(&building, building.alice, "2026-01-01").await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
    }
}
