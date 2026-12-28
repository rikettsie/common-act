//! Recording the sale of a lot, or its first owner.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use common_act::domain::ids::{CommunityId, MembershipId};
use common_act::lots::weight::owner_weight_at;
use serde_json::Value;
use sqlx::PgPool;
use support::web::{Reply, app, post_form, sign_in};
use time::macros::datetime;
use uuid::Uuid;

struct Building {
    community: support::Community,
    cookie: String,
    app: Router,
    seller: Uuid,
    /// Lot 12 (420 tantièmes), owned by the seller since 2020.
    flat: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let cs = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    let seller = support::owner(db, community.id, "seller@example.test").await;
    let flat = support::lot(db, community.id, "12", 420).await;
    support::ownership(db, community.id, flat, seller, "2020-01-01", None).await;
    let cookie = sign_in(db, cs).await;
    Building {
        community,
        cookie,
        app: app(db),
        seller,
        flat,
    }
}

impl Building {
    async fn sell(&self, lot: Uuid, form: &[(&str, &str)]) -> Reply {
        let mut fields = vec![
            ("owner", ""),
            ("last_name", ""),
            ("first_name", ""),
            ("email", ""),
        ];
        for (name, value) in form {
            fields.retain(|(field, _)| field != name);
            fields.push((name, value));
        }
        post_form(
            &self.app,
            "demo",
            &format!("/lots/{lot}/owner"),
            &self.cookie,
            &fields,
        )
        .await
    }

    async fn weight(&self, db: &PgPool, owner: Uuid, at: time::OffsetDateTime) -> i64 {
        owner_weight_at(
            db,
            self.community
                .id
                .to_string()
                .parse::<CommunityId>()
                .unwrap(),
            owner.to_string().parse::<MembershipId>().unwrap(),
            at,
        )
        .await
        .unwrap()
        .get()
    }
}

async fn paris_today(db: &PgPool) -> String {
    sqlx::query_scalar("select ((now() at time zone 'Europe/Paris')::date)::text")
        .fetch_one(db)
        .await
        .unwrap()
}

async fn membership_of(db: &PgPool, email: &str) -> (Uuid, String) {
    sqlx::query_as(
        "select m.id, m.status::text from memberships m join users u on u.id = m.user_id
         where u.email = $1",
    )
    .bind(email)
    .fetch_one(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn sale_to_a_new_person_closes_the_period_at_paris_midnight(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .sell(
            building.flat,
            &[
                ("date", "2025-06-15"),
                ("last_name", "Durand"),
                ("first_name", "Bob"),
                ("email", "bob@example.test"),
            ],
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);

    let (buyer, status) = membership_of(&db, "bob@example.test").await;
    assert_eq!(status, "listed");
    // Midnight in Paris on 15 June 2025 is 22:00 UTC the day before (summer time).
    let before = datetime!(2025-06-14 21:59 UTC);
    let after = datetime!(2025-06-14 22:00 UTC);
    assert_eq!(building.weight(&db, building.seller, before).await, 420);
    assert_eq!(building.weight(&db, buyer, before).await, 0);
    assert_eq!(building.weight(&db, building.seller, after).await, 0);
    assert_eq!(building.weight(&db, buyer, after).await, 420);

    let data: Value =
        sqlx::query_scalar("select data from community_events where kind = 'ownership_changed'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(data["number"], "12");
    assert_eq!(data["from_membership_id"], building.seller.to_string());
    assert_eq!(data["to_membership_id"], buyer.to_string());
    assert_eq!(data["date"], "2025-06-15");
}

#[sqlx::test]
async fn sale_to_an_existing_owner(db: PgPool) {
    let building = building(&db).await;
    let neighbour = support::owner(&db, building.community.id, "neighbour@example.test").await;
    let reply = building
        .sell(
            building.flat,
            &[("date", "2025-06-15"), ("owner", &neighbour.to_string())],
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(
        building
            .weight(&db, neighbour, datetime!(2025-07-01 00:00 UTC))
            .await,
        420
    );
}

#[sqlx::test]
async fn sale_dated_today_hands_over_a_lot_imported_today(db: PgPool) {
    let building = building(&db).await;
    let lot = support::lot(&db, building.community.id, "14", 100).await;
    sqlx::query(
        "insert into lot_ownerships (community_id, lot_id, owner_membership_id, valid_during)
         values ($1, $2, $3, tstzrange(now() - interval '1 minute', null))",
    )
    .bind(building.community.id)
    .bind(lot)
    .bind(building.seller)
    .execute(&db)
    .await
    .unwrap();
    let today = paris_today(&db).await;
    let reply = building
        .sell(
            lot,
            &[
                ("date", &today),
                ("last_name", "Durand"),
                ("first_name", "Bob"),
                ("email", "bob@example.test"),
            ],
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
}

#[sqlx::test]
async fn future_sale_is_refused(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .sell(
            building.flat,
            &[
                ("date", "2999-01-01"),
                ("owner", &building.seller.to_string()),
            ],
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("ne peut pas être dans le futur"));
}

#[sqlx::test]
async fn sale_before_the_current_period_is_refused(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .sell(
            building.flat,
            &[
                ("date", "2019-12-31"),
                ("last_name", "Durand"),
                ("first_name", "Bob"),
                ("email", "bob@example.test"),
            ],
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply.body.contains("a commencé le 01/01/2020"),
        "{}",
        reply.body
    );
    let users: i64 =
        sqlx::query_scalar("select count(*) from users where email = 'bob@example.test'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(users, 0, "nothing is created when the sale is refused");
}

#[sqlx::test]
async fn selling_to_the_current_owner_is_refused(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .sell(
            building.flat,
            &[
                ("date", "2025-06-15"),
                ("owner", &building.seller.to_string()),
            ],
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("déjà propriétaire du lot"));
}

#[sqlx::test]
async fn lot_without_owner_gets_its_first_owner(db: PgPool) {
    let building = building(&db).await;
    let lot = support::lot(&db, building.community.id, "C1", 15).await;
    let reply = building
        .sell(
            lot,
            &[
                ("date", "2024-01-01"),
                ("owner", &building.seller.to_string()),
            ],
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(
        building
            .weight(&db, building.seller, datetime!(2024-06-01 00:00 UTC))
            .await,
        435
    );
}

#[sqlx::test]
async fn syndic_contact_cannot_become_an_owner(db: PgPool) {
    let building = building(&db).await;
    support::syndic(&db, building.community.id, "syndic@example.test").await;
    let reply = building
        .sell(
            building.flat,
            &[
                ("date", "2025-06-15"),
                ("last_name", "Cabinet"),
                ("first_name", "Gestion"),
                ("email", "syndic@example.test"),
            ],
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("contact du Syndic"));
}

#[sqlx::test]
async fn incomplete_form_lists_every_problem(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .sell(building.flat, &[("date", "15/06/2025"), ("email", "bob@")])
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    for message in [
        "Date de la mutation invalide.",
        "Adresse e-mail invalide",
        "Nom manquant.",
        "Prénom manquant.",
    ] {
        assert!(reply.body.contains(message), "{message} missing");
    }
}

#[sqlx::test]
async fn owner_of_another_community_is_unknown(db: PgPool) {
    let building = building(&db).await;
    let elsewhere = support::community(&db, "autre").await;
    let stranger = support::owner(&db, elsewhere.id, "stranger@example.test").await;
    let reply = building
        .sell(
            building.flat,
            &[("date", "2025-06-15"), ("owner", &stranger.to_string())],
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Propriétaire inconnu."));
}

#[sqlx::test]
async fn lot_of_another_community_is_not_found(db: PgPool) {
    let building = building(&db).await;
    let elsewhere = support::community(&db, "autre").await;
    let foreign = support::lot(&db, elsewhere.id, "1", 100).await;
    let reply = building
        .sell(
            foreign,
            &[
                ("date", "2025-06-15"),
                ("owner", &building.seller.to_string()),
            ],
        )
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}
