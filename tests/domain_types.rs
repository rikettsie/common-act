//! Domain types decode from and encode to their database columns.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use common_act::domain::ids::CommunityId;
use common_act::domain::poll_outcome::Tally;
use common_act::domain::tantiemes::TantiemesTotal;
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

/// Records a closed poll with the outcome computed in Rust; the database's
/// `polls_outcome_matches_rule` constraint must accept it.
async fn record_closed_poll(
    db: &PgPool,
    yes: i64,
    no: i64,
    abstain: i64,
) -> Result<(), sqlx::Error> {
    let tally = Tally {
        yes: TantiemesTotal::new(yes).unwrap(),
        no: TantiemesTotal::new(no).unwrap(),
        abstain: TantiemesTotal::new(abstain).unwrap(),
    };
    let community = support::community(db, "demo").await;
    let owner = support::owner(db, community.id, "owner@demo.test").await;
    let subject = support::subject(db, community.id, owner, "public").await;
    support::open_subject(db, subject, owner).await;
    sqlx::query(
        "insert into polls (community_id, subject_id, question, deadline, created_by, status,
                            closed_at, outcome, yes_weight, no_weight, abstain_weight,
                            total_weight, households_voted, households_total)
         values ($1, $2, 'Question ?', now() + interval '1 day', $3, 'closed', now(),
                 $4, $5, $6, $7, $8, 3, 35)",
    )
    .bind(community.id)
    .bind(subject)
    .bind(owner)
    .bind(tally.outcome())
    .bind(tally.yes)
    .bind(tally.no)
    .bind(tally.abstain)
    .bind(yes + no + abstain)
    .execute(db)
    .await
    .map(|_| ())
}

#[sqlx::test]
async fn database_accepts_an_adopted_outcome_computed_in_rust(db: PgPool) {
    assert!(record_closed_poll(&db, 600, 400, 0).await.is_ok());
}

#[sqlx::test]
async fn database_accepts_a_tie_computed_in_rust(db: PgPool) {
    assert!(record_closed_poll(&db, 500, 500, 100).await.is_ok());
}

#[sqlx::test]
async fn database_accepts_a_no_votes_outcome_computed_in_rust(db: PgPool) {
    assert!(record_closed_poll(&db, 0, 0, 300).await.is_ok());
}

#[sqlx::test]
async fn database_accepts_a_rejection_computed_in_rust(db: PgPool) {
    assert!(record_closed_poll(&db, 100, 900, 0).await.is_ok());
}
