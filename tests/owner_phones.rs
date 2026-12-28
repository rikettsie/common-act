//! Co-owners' phone numbers (0041): to reach them in an emergency. Seen by
//! the CS only (and by each owner for their own); changed by the owner or
//! any CS member.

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
use support::web::{Reply, app, get, post_file, post_form, sign_in};
use uuid::Uuid;

/// Paul is on the CS; Alice and Bob are owners.
struct Building {
    community: support::Community,
    app: Router,
    paul: Uuid,
    alice: Uuid,
    bob: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    sqlx::query(
        "insert into tantieme_keys (community_id, code, label) values ($1, 'general', 'Tantièmes généraux')",
    )
    .bind(community.id)
    .execute(db)
    .await
    .unwrap();
    let paul = support::owner(db, community.id, "paul@example.test").await;
    support::cs_mandate(db, &community, paul).await.unwrap();
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let flat = support::lot(db, community.id, "12", 420).await;
    support::ownership(db, community.id, flat, alice, "2020-01-01", None).await;
    Building {
        app: app(db),
        community,
        paul,
        alice,
        bob,
    }
}

impl Building {
    async fn set_by_cs(&self, db: &PgPool, owner: Uuid, numbers: &str) -> Reply {
        post_form(
            &self.app,
            "demo",
            &format!("/owners/{owner}/phones"),
            &sign_in(db, self.paul).await,
            &[("phone_numbers", numbers)],
        )
        .await
    }
}

async fn numbers_of(db: &PgPool, membership: Uuid) -> Option<Vec<String>> {
    sqlx::query_scalar("select contact_phone_numbers from memberships where id = $1")
        .bind(membership)
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn the_cs_records_an_owners_numbers_and_sees_them_on_the_lots_page(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .set_by_cs(&db, building.alice, "01 23 45 67 89\n06 12 34 56 78")
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(
        numbers_of(&db, building.alice).await,
        Some(vec![
            "+33 1 23 45 67 89".to_owned(),
            "+33 6 12 34 56 78".to_owned()
        ])
    );
    let lots = get(
        &building.app,
        "demo",
        "/lots",
        Some(&sign_in(&db, building.paul).await),
    )
    .await;
    assert!(
        lots.body
            .contains("<a href=\"tel:+33612345678\">+33 6 12 34 56 78</a>"),
        "{}",
        lots.body
    );

    let data: Value = sqlx::query_scalar(
        "select data from community_events where kind = 'phone_numbers_changed'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(data["membership_id"], building.alice.to_string());
    assert!(
        !data.to_string().contains("45 67"),
        "no number in the history"
    );
}

#[sqlx::test]
async fn an_owner_corrects_or_erases_their_own_numbers(db: PgPool) {
    let building = building(&db).await;
    building
        .set_by_cs(&db, building.alice, "01 23 45 67 89")
        .await;
    let cookie = sign_in(&db, building.alice).await;
    let page = get(&building.app, "demo", "/household", Some(&cookie)).await;
    assert!(page.body.contains("+33 1 23 45 67 89"), "{}", page.body);
    assert!(page.body.contains("conseil syndical"));
    let reply = post_form(
        &building.app,
        "demo",
        "/household/phones",
        &cookie,
        &[("phone_numbers", "07 00 00 00 00")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(
        numbers_of(&db, building.alice).await,
        Some(vec!["+33 7 00 00 00 00".to_owned()])
    );
    post_form(
        &building.app,
        "demo",
        "/household/phones",
        &cookie,
        &[("phone_numbers", "  ")],
    )
    .await;
    assert_eq!(numbers_of(&db, building.alice).await, None);
}

#[sqlx::test]
async fn an_owner_outside_the_cs_can_neither_see_nor_change_anothers_numbers(db: PgPool) {
    let building = building(&db).await;
    building
        .set_by_cs(&db, building.alice, "01 23 45 67 89")
        .await;
    let bob = sign_in(&db, building.bob).await;
    let form = get(
        &building.app,
        "demo",
        &format!("/owners/{}/phones", building.alice),
        Some(&bob),
    )
    .await;
    assert_eq!(form.status, StatusCode::FORBIDDEN);
    let change = post_form(
        &building.app,
        "demo",
        &format!("/owners/{}/phones", building.alice),
        &bob,
        &[("phone_numbers", "06 66 66 66 66")],
    )
    .await;
    assert_eq!(change.status, StatusCode::FORBIDDEN);
    assert_eq!(
        numbers_of(&db, building.alice).await,
        Some(vec!["+33 1 23 45 67 89".to_owned()])
    );
}

#[sqlx::test]
async fn an_invalid_number_is_refused(db: PgPool) {
    let building = building(&db).await;
    let reply = building.set_by_cs(&db, building.alice, "appelez-moi").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Numéro de téléphone invalide"));
    assert_eq!(numbers_of(&db, building.alice).await, None);
}

#[sqlx::test]
async fn the_lots_file_may_carry_phone_numbers(db: PgPool) {
    let community = support::community(&db, "demo").await;
    sqlx::query(
        "insert into tantieme_keys (community_id, code, label) values ($1, 'general', 'Tantièmes généraux')",
    )
    .bind(community.id)
    .execute(&db)
    .await
    .unwrap();
    let cs = support::owner(&db, community.id, "cs@example.test").await;
    support::cs_mandate(&db, &community, cs).await.unwrap();
    let cookie = sign_in(&db, cs).await;
    let app = app(&db);
    // The preview checks the file; a second import is refused before.
    let invalid = "lot;description;tantiemes;nom;prenom;email;telephones\n\
                   1;Appartement;300;Durand;Bob;bob@example.test;appelez-moi\n";
    let preview = post_file(&app, "demo", "/lots/import", &cookie, invalid.as_bytes()).await;
    assert_eq!(preview.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        preview.body.contains("Numéro de téléphone invalide"),
        "{}",
        preview.body
    );
    let file = "lot;description;tantiemes;nom;prenom;email;Téléphones\n\
                1;Appartement;300;Durand;Bob;bob@example.test;01 23 45 67 89 / 06 12 34 56 78\n\
                2;Cave;15;Durand;Bob;bob@example.test;\n\
                3;Appartement;200;Martin;Alice;alice@example.test;\n";
    let reply = post_form(
        &app,
        "demo",
        "/lots/import/confirm",
        &cookie,
        &[("csv", file)],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let bob: Option<Vec<String>> = sqlx::query_scalar(
        "select m.contact_phone_numbers from memberships m join users u on u.id = m.user_id
         where u.email = 'bob@example.test'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(
        bob,
        Some(vec![
            "+33 1 23 45 67 89".to_owned(),
            "+33 6 12 34 56 78".to_owned()
        ])
    );
}

#[sqlx::test]
async fn a_new_owner_may_get_numbers_when_a_lot_is_assigned(db: PgPool) {
    let building = building(&db).await;
    let lot = support::lot(&db, building.community.id, "14", 300).await;
    let reply = post_form(
        &building.app,
        "demo",
        &format!("/lots/{lot}/owner"),
        &sign_in(&db, building.paul).await,
        &[
            ("date", "2021-01-01"),
            ("owner", ""),
            ("last_name", "Neuf"),
            ("first_name", "Nina"),
            ("email", "nina@example.test"),
            ("phone_numbers", "06 11 22 33 44"),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let nina: Option<Vec<String>> = sqlx::query_scalar(
        "select m.contact_phone_numbers from memberships m join users u on u.id = m.user_id
         where u.email = 'nina@example.test'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(nina, Some(vec!["+33 6 11 22 33 44".to_owned()]));
}

#[sqlx::test]
async fn the_privacy_notice_mentions_the_phone_numbers(db: PgPool) {
    let building = building(&db).await;
    let page = get(&building.app, "demo", "/privacy", None).await;
    assert!(page.body.contains("téléphone"), "{}", page.body);
    assert!(page.body.contains("urgence"));
}

#[sqlx::test]
async fn an_owner_s_own_invalid_number_is_refused_and_a_co_member_keeps_none(db: PgPool) {
    let building = building(&db).await;
    let reply = post_form(
        &building.app,
        "demo",
        "/household/phones",
        &sign_in(&db, building.alice).await,
        &[("phone_numbers", "appelez-moi")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Numéro de téléphone invalide"));
    let ana = support::co_member(
        &db,
        building.community.id,
        building.alice,
        "ana@example.test",
    )
    .await;
    let reply = post_form(
        &building.app,
        "demo",
        "/household/phones",
        &sign_in(&db, ana).await,
        &[("phone_numbers", "06 12 34 56 78")],
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::FORBIDDEN,
        "only the owner has numbers here"
    );
    assert_eq!(numbers_of(&db, building.alice).await, None);
}

#[sqlx::test]
async fn the_cs_form_shows_the_owner_s_numbers(db: PgPool) {
    let building = building(&db).await;
    building
        .set_by_cs(&db, building.alice, "06 12 34 56 78")
        .await;
    let stored = numbers_of(&db, building.alice).await.unwrap();
    let form = get(
        &building.app,
        "demo",
        &format!("/owners/{}/phones", building.alice),
        Some(&sign_in(&db, building.paul).await),
    )
    .await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(form.body.contains(&stored[0]), "{}", form.body);
}

#[sqlx::test]
async fn an_owner_of_another_community_is_not_found_even_with_an_invalid_number(db: PgPool) {
    let building = building(&db).await;
    let other = support::community(&db, "autre").await;
    let carl = support::owner(&db, other.id, "carl@example.test").await;
    sqlx::query("update users set first_name = 'Carlos', last_name = 'Secret' where email = 'carl@example.test'")
        .execute(&db)
        .await
        .unwrap();

    let reply = building.set_by_cs(&db, carl, "pas un numéro").await;

    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert!(
        !reply.body.contains("Secret"),
        "no name from another community"
    );
}
