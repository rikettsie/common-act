//! Business invariants enforced by CHECK, foreign key, unique and exclusion
//! constraints (schema.md §4).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use sqlx::PgPool;
use support::*;

#[sqlx::test]
async fn subject_author_must_belong_to_the_same_community(db: PgPool) {
    let tilleuls = community(&db, "tilleuls").await;
    let autre = community(&db, "autre").await;
    let owner = owner(&db, tilleuls.id, "owner@tilleuls.test").await;
    let result = sqlx::query(
        "insert into subjects (community_id, author_membership_id, title, description, visibility)
         values ($1, $2, 'Titre', 'Description', 'public')",
    )
    .bind(autre.id)
    .bind(owner)
    .execute(&db)
    .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("subjects_author_membership_id_community_id_fkey")
    );
}

#[sqlx::test]
async fn reserved_subdomain_is_rejected(db: PgPool) {
    let admin = user(&db, "admin@demo.test").await;
    let result = sqlx::query(
        "insert into communities (name, subdomain, created_by) values ('Admin', 'admin', $1)",
    )
    .bind(admin)
    .execute(&db)
    .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("communities_subdomain_not_reserved")
    );
}

#[sqlx::test]
async fn punycode_like_subdomain_is_rejected(db: PgPool) {
    let admin = user(&db, "admin@demo.test").await;
    let result = sqlx::query(
        "insert into communities (name, subdomain, created_by) values ('X', 'xn--abc', $1)",
    )
    .bind(admin)
    .execute(&db)
    .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("communities_subdomain_format")
    );
}

#[sqlx::test]
async fn abandoning_a_subject_requires_a_reason(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    let subject = subject(&db, community.id, owner, "public").await;
    let result =
        sqlx::query("update subjects set status = 'abandoned', closed_at = now() where id = $1")
            .bind(subject)
            .execute(&db)
            .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("subjects_abandon_reason")
    );
}

#[sqlx::test]
async fn permalink_is_refused_on_a_private_subject(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    let subject = subject(&db, community.id, owner, "private").await;
    let result = sqlx::query("update subjects set permalink_token = uuidv7() where id = $1")
        .bind(subject)
        .execute(&db)
        .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("subjects_permalink_public_only")
    );
}

#[sqlx::test]
async fn private_subject_cannot_be_made_visible_to_the_syndic(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    let subject = subject(&db, community.id, owner, "private").await;
    let result = sqlx::query("update subjects set syndic_visible_at = now() where id = $1")
        .bind(subject)
        .execute(&db)
        .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("subjects_syndic_visible_public_only")
    );
}

#[sqlx::test]
async fn french_search_ignores_accents_and_plurals(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    sqlx::query(
        "insert into subjects (community_id, author_membership_id, title, description, visibility)
         values ($1, $2, 'Fuite au sous-sol', 'Problème d''électricité', 'public')",
    )
    .bind(community.id)
    .bind(owner)
    .execute(&db)
    .await
    .unwrap();
    let found: i64 = sqlx::query_scalar(
        "select count(*) from subjects
         where search_vector @@ plainto_tsquery('fr_unaccent', 'fuites electricite')",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(found, 1);
}

/// A closed poll whose recorded results are given by the caller.
async fn closed_poll(db: &PgPool, outcome: &str, yes: i64, no: i64) -> Result<(), sqlx::Error> {
    let community = community(db, "demo").await;
    let owner = owner(db, community.id, "owner@demo.test").await;
    let subject = subject(db, community.id, owner, "public").await;
    open_subject(db, subject, owner).await;
    sqlx::query(
        "insert into polls (community_id, subject_id, question, deadline, created_by, status,
                            closed_at, outcome, yes_weight, no_weight, abstain_weight,
                            total_weight, households_voted, households_total)
         values ($1, $2, 'Question ?', now() + interval '1 day', $3, 'closed', now(),
                 $4::poll_outcome, $5, $6, 0, 1000, 2, 35)",
    )
    .bind(community.id)
    .bind(subject)
    .bind(owner)
    .bind(outcome)
    .bind(yes)
    .bind(no)
    .execute(db)
    .await
    .map(|_| ())
}

#[sqlx::test]
async fn majority_of_votes_cast_is_recorded_as_adopted(db: PgPool) {
    assert!(closed_poll(&db, "adopted", 101, 100).await.is_ok());
}

#[sqlx::test]
async fn tie_cannot_be_recorded_as_adopted(db: PgPool) {
    let result = closed_poll(&db, "adopted", 100, 100).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("polls_outcome_matches_rule")
    );
}

#[sqlx::test]
async fn poll_without_votes_cast_must_be_rejected_no_votes(db: PgPool) {
    let result = closed_poll(&db, "rejected", 0, 0).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("polls_outcome_matches_rule")
    );
}

#[sqlx::test]
async fn subject_has_at_most_one_active_poll(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    let subject = subject(&db, community.id, owner, "public").await;
    open_subject(&db, subject, owner).await;
    poll(&db, community.id, subject, owner).await.unwrap();
    let result = poll(&db, community.id, subject, owner).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("polls_one_active_per_subject")
    );
}

#[sqlx::test]
async fn cs_majority_must_be_more_than_half(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    let subject = subject(&db, community.id, owner, "public").await;
    let result = sqlx::query(
        "insert into cs_motions
             (community_id, subject_id, kind, cs_size, majority_required, proposal_reason,
              created_by, deadline)
         values ($1, $2, 'subject_abandonment', 5, 2, 'Doublon', $3, now() + interval '7 days')",
    )
    .bind(community.id)
    .bind(subject)
    .bind(owner)
    .execute(&db)
    .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("cs_motions_majority")
    );
}

#[sqlx::test]
async fn lot_cannot_have_two_owners_at_the_same_time(db: PgPool) {
    let community = community(&db, "demo").await;
    let first = owner(&db, community.id, "first@demo.test").await;
    let second = owner(&db, community.id, "second@demo.test").await;
    let lot: uuid::Uuid = sqlx::query_scalar(
        "insert into lots (community_id, number) values ($1, '12') returning id",
    )
    .bind(community.id)
    .fetch_one(&db)
    .await
    .unwrap();
    let own = |member| {
        sqlx::query(
            "insert into lot_ownerships (community_id, lot_id, owner_membership_id, valid_during)
             values ($1, $2, $3, tstzrange('2020-01-01', null))",
        )
        .bind(community.id)
        .bind(lot)
        .bind(member)
        .execute(&db)
    };
    own(first).await.unwrap();
    assert_eq!(
        violated_constraint(own(second).await).as_deref(),
        Some("lot_ownerships_no_overlap")
    );
}

#[sqlx::test]
async fn login_token_cannot_live_longer_than_fifteen_minutes(db: PgPool) {
    let community = community(&db, "demo").await;
    let result = sqlx::query(
        "insert into tokens (token_hash, purpose, user_id, community_id, expires_at)
         values (sha256('x'), 'login', $1, $2, now() + interval '1 hour')",
    )
    .bind(community.admin_user)
    .bind(community.id)
    .execute(&db)
    .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("tokens_login_lifetime")
    );
}

#[sqlx::test]
async fn email_vote_link_is_used_only_once_per_person(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    let subject = subject(&db, community.id, owner, "public").await;
    open_subject(&db, subject, owner).await;
    let poll = poll(&db, community.id, subject, owner).await.unwrap();
    let used_token = |secret: &'static str| {
        sqlx::query(
            "insert into tokens (token_hash, purpose, user_id, community_id, membership_id,
                                 poll_id, expires_at, used_at)
             select sha256($1::bytea), 'vote', user_id, $2, $3, $4,
                    now() + interval '7 days', now()
             from memberships where id = $3",
        )
        .bind(secret.as_bytes())
        .bind(community.id)
        .bind(owner)
        .bind(poll)
        .execute(&db)
    };
    used_token("first").await.unwrap();
    assert_eq!(
        violated_constraint(used_token("second").await).as_deref(),
        Some("tokens_one_email_vote_per_person")
    );
}
