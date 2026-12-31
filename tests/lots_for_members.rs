//! Lots and tantièmes for every member (0055): once the CS turns it on,
//! owners and co-members see each lot, its description, its tantièmes and
//! its owner's name, never their contact details or their status.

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

/// Paul is on the CS; Alice owns lot 1 (300) with her co-member Ana, Bob
/// lot 2 (100); lot 3 (50) has no owner. Bob has a phone number.
struct Building {
    app: Router,
    paul: Uuid,
    alice: Uuid,
    ana: Uuid,
    syndic: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let paul = support::owner(db, community.id, "paul@example.test").await;
    support::cs_mandate(db, &community, paul).await.unwrap();
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let ana = support::co_member(db, community.id, alice, "ana@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let syndic = support::syndic(db, community.id, "gestion@cabinet.test").await;
    sqlx::query("update users set first_name = 'Bob', last_name = 'Durand' where email = 'bob@example.test'")
        .execute(db)
        .await
        .unwrap();
    sqlx::query(
        "update memberships set contact_phone_numbers = '{\"+33 6 12 34 56 78\"}' where id = $1",
    )
    .bind(bob)
    .execute(db)
    .await
    .unwrap();
    let flat = support::lot(db, community.id, "1", 300).await;
    support::ownership(db, community.id, flat, alice, "2020-01-01", None).await;
    let studio = support::lot(db, community.id, "2", 100).await;
    sqlx::query("update lots set description = 'Logement porte GAUCHE, étage 2' where id = $1")
        .bind(studio)
        .execute(db)
        .await
        .unwrap();
    support::ownership(db, community.id, studio, bob, "2020-01-01", None).await;
    support::lot(db, community.id, "3", 50).await;
    Building {
        app: app(db),
        paul,
        alice,
        ana,
        syndic,
    }
}

impl Building {
    async fn page(&self, db: &PgPool, member: Uuid, path: &str) -> Reply {
        get(&self.app, "demo", path, Some(&sign_in(db, member).await)).await
    }

    async fn set_visible(&self, db: &PgPool, visible: bool) -> Reply {
        let form: &[(&str, &str)] = if visible { &[("visible", "on")] } else { &[] };
        post_form(
            &self.app,
            "demo",
            "/settings/lots-visibility",
            &sign_in(db, self.paul).await,
            form,
        )
        .await
    }
}

#[sqlx::test]
async fn members_see_nothing_until_the_cs_turns_it_on(db: PgPool) {
    let building = building(&db).await;
    let page = building.page(&db, building.alice, "/lots").await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    let home = building.page(&db, building.alice, "/subjects").await;
    assert!(!home.body.contains(r#"href="/lots""#), "no menu entry yet");
}

#[sqlx::test]
async fn once_turned_on_members_see_lots_owners_and_tantiemes(db: PgPool) {
    let building = building(&db).await;
    let reply = building.set_visible(&db, true).await;
    assert!(reply.status.is_redirection(), "{}", reply.body);

    let page = building.page(&db, building.alice, "/lots").await;
    assert_eq!(page.status, StatusCode::OK);
    let body = page.body;
    assert!(body.contains("Logement porte GAUCHE, étage 2"), "{body}");
    assert!(body.contains("Bob Durand"));
    assert!(body.contains("450"), "the total");
    assert!(body.contains("sans propriétaire"));
    assert!(body.contains("66,7 %"), "Alice's share of 450");
    assert!(body.contains(r#"href="/lots""#), "the menu entry");
}

#[sqlx::test]
async fn members_never_see_contacts_statuses_or_management(db: PgPool) {
    let building = building(&db).await;
    building.set_visible(&db, true).await;
    let body = building.page(&db, building.alice, "/lots").await.body;
    for hidden in [
        "bob@example.test",
        "mailto:",
        "+33 6 12 34 56 78",
        "membre de l",
        "Inviter",
        "/edit",
        "Enregistrer une mutation",
    ] {
        assert!(!body.contains(hidden), "{hidden} is shown: {body}");
    }
}

#[sqlx::test]
async fn co_members_see_it_and_the_syndic_does_not(db: PgPool) {
    let building = building(&db).await;
    building.set_visible(&db, true).await;
    let co_member = building.page(&db, building.ana, "/lots").await;
    assert_eq!(co_member.status, StatusCode::OK);
    let syndic = building.page(&db, building.syndic, "/lots").await;
    assert_eq!(syndic.status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn the_cs_keeps_its_management_page(db: PgPool) {
    let building = building(&db).await;
    building.set_visible(&db, true).await;
    let body = building.page(&db, building.paul, "/lots").await.body;
    assert!(body.contains("mailto:bob@example.test"), "{body}");
    assert!(body.contains("Enregistrer une mutation"));
}

#[sqlx::test]
async fn the_privacy_notice_says_so_only_when_turned_on(db: PgPool) {
    let building = building(&db).await;
    let sentence = "la liste des lots";
    let before = building.page(&db, building.alice, "/privacy").await;
    assert!(!before.body.contains(sentence));
    building.set_visible(&db, true).await;
    let after = building.page(&db, building.alice, "/privacy").await;
    assert!(after.body.contains(sentence), "{}", after.body);
}

#[sqlx::test]
async fn turning_it_on_and_off_is_recorded(db: PgPool) {
    let building = building(&db).await;
    building.set_visible(&db, true).await;
    building.set_visible(&db, false).await;
    let fields: Vec<String> = sqlx::query_scalar(
        "select data->>'new' from community_events
         where kind = 'setting_changed' and data->>'field' = 'lots_visible' order by id",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(fields, ["activée", "désactivée"]);
    let off = building.page(&db, building.alice, "/lots").await;
    assert_eq!(off.status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn only_the_cs_changes_the_setting(db: PgPool) {
    let building = building(&db).await;
    let reply = post_form(
        &building.app,
        "demo",
        "/settings/lots-visibility",
        &sign_in(&db, building.alice).await,
        &[("visible", "on")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}
