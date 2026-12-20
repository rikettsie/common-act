//! Domain types decode from and encode to their database columns.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use common_act::domain::ids::CommunityId;
use sqlx::PgPool;

#[sqlx::test]
async fn identifier_decodes_from_a_uuid_column(db: PgPool) {
    let id: CommunityId = sqlx::query_scalar("select uuidv7()")
        .fetch_one(&db)
        .await
        .unwrap();
    let echoed: CommunityId = sqlx::query_scalar("select $1::uuid")
        .bind(id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(echoed, id);
}
