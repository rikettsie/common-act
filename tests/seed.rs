//! The development seed (`dev/seed.sql`) still loads on the current schema,
//! so a migration can never break `just seed` unnoticed.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use sqlx::PgPool;

const SEED: &str = include_str!("../dev/seed.sql");

#[sqlx::test]
async fn seed_loads_the_demo_community(db: PgPool) {
    sqlx::raw_sql(SEED).execute(&db).await.unwrap();
    let owners: i64 = sqlx::query_scalar(
        "select count(*) from memberships m
         join communities c on c.id = m.community_id
         where c.subdomain = 'demo' and m.role = 'owner'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(owners, 20);
}

#[sqlx::test]
async fn seed_can_run_twice(db: PgPool) {
    sqlx::raw_sql(SEED).execute(&db).await.unwrap();
    sqlx::raw_sql(SEED).execute(&db).await.unwrap();
    let communities: i64 = sqlx::query_scalar("select count(*) from communities")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(communities, 1);
}
