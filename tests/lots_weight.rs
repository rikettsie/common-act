//! An owner's weight is the sum of the general tantièmes of the lots they
//! own at the instant considered.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use common_act::domain::ids::{CommunityId, MembershipId};
use common_act::lots::weight::owner_weight_at;
use sqlx::PgPool;
use time::macros::datetime;

#[sqlx::test]
async fn weight_adds_up_the_lots_owned_and_follows_a_sale(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let seller = support::owner(&db, community.id, "seller@demo.test").await;
    let buyer = support::owner(&db, community.id, "buyer@demo.test").await;
    let flat = support::lot(&db, community.id, "12", 420).await;
    let cellar = support::lot(&db, community.id, "C3", 15).await;
    support::ownership(
        &db,
        community.id,
        flat,
        seller,
        "2020-01-01",
        Some("2025-06-01"),
    )
    .await;
    support::ownership(&db, community.id, flat, buyer, "2025-06-01", None).await;
    support::ownership(&db, community.id, cellar, seller, "2020-01-01", None).await;

    let weight = |owner: uuid::Uuid, at| {
        let db = db.clone();
        async move {
            owner_weight_at(
                &db,
                community.id.to_string().parse::<CommunityId>().unwrap(),
                owner.to_string().parse::<MembershipId>().unwrap(),
                at,
            )
            .await
            .unwrap()
            .get()
        }
    };
    let before = datetime!(2025-05-31 12:00 UTC);
    let after = datetime!(2025-06-01 00:00 UTC);
    assert_eq!(weight(seller, before).await, 435);
    assert_eq!(weight(buyer, before).await, 0);
    assert_eq!(weight(seller, after).await, 15);
    assert_eq!(weight(buyer, after).await, 420);
}
