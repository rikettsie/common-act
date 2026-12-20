//! The cross-row invariants enforced by triggers (schema.md §5).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use sqlx::PgPool;
use support::*;

/// A community with an owner who is a CS member, and an open public subject.
struct OpenSubject {
    community: Community,
    owner: uuid::Uuid,
    subject: uuid::Uuid,
}

async fn open_public_subject(db: &PgPool) -> OpenSubject {
    let community = community(db, "demo").await;
    let owner = owner(db, community.id, "owner@demo.test").await;
    cs_mandate(db, &community, owner).await.unwrap();
    let subject = subject(db, community.id, owner, "public").await;
    open_subject(db, subject, owner).await;
    OpenSubject {
        community,
        owner,
        subject,
    }
}

// T1 — visibility never changes.

#[sqlx::test]
async fn subject_title_can_change(db: PgPool) {
    let s = open_public_subject(&db).await;
    let result = sqlx::query("update subjects set title = 'Nouveau titre' where id = $1")
        .bind(s.subject)
        .execute(&db)
        .await;
    assert!(result.is_ok());
}

#[sqlx::test]
async fn public_subject_cannot_become_private(db: PgPool) {
    let s = open_public_subject(&db).await;
    let result = sqlx::query("update subjects set visibility = 'private' where id = $1")
        .bind(s.subject)
        .execute(&db)
        .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("subjects_visibility_immutable")
    );
}

// T2 — lifecycle transitions.

#[sqlx::test]
async fn pending_subject_can_be_withdrawn(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    let subject = subject(&db, community.id, owner, "public").await;
    let result =
        sqlx::query("update subjects set status = 'withdrawn', closed_at = now() where id = $1")
            .bind(subject)
            .execute(&db)
            .await;
    assert!(result.is_ok());
}

#[sqlx::test]
async fn open_subject_cannot_go_back_to_pending(db: PgPool) {
    let s = open_public_subject(&db).await;
    let result = sqlx::query(
        "update subjects set status = 'pending', opened_at = null, opened_by_membership_id = null
         where id = $1",
    )
    .bind(s.subject)
    .execute(&db)
    .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("subjects_status_transition")
    );
}

// T3 — proposal text locked once votes exist.

#[sqlx::test]
async fn poll_question_can_change_before_any_vote(db: PgPool) {
    let s = open_public_subject(&db).await;
    let poll = poll(&db, s.community.id, s.subject, s.owner).await.unwrap();
    let result = sqlx::query("update polls set question = 'Autre question ?' where id = $1")
        .bind(poll)
        .execute(&db)
        .await;
    assert!(result.is_ok());
}

#[sqlx::test]
async fn poll_question_cannot_change_after_a_vote(db: PgPool) {
    let s = open_public_subject(&db).await;
    let poll = poll(&db, s.community.id, s.subject, s.owner).await.unwrap();
    elector(&db, s.community.id, poll, s.owner, 100).await;
    vote(&db, s.community.id, poll, s.owner, s.owner)
        .await
        .unwrap();

    let result = sqlx::query("update polls set question = 'Autre question ?' where id = $1")
        .bind(poll)
        .execute(&db)
        .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("polls_question_locked")
    );
}

// T4 — polls only on public, open subjects.

#[sqlx::test]
async fn poll_can_open_on_a_public_open_subject(db: PgPool) {
    let s = open_public_subject(&db).await;
    assert!(poll(&db, s.community.id, s.subject, s.owner).await.is_ok());
}

#[sqlx::test]
async fn poll_cannot_open_on_a_private_subject(db: PgPool) {
    let s = open_public_subject(&db).await;
    let private = subject(&db, s.community.id, s.owner, "private").await;
    open_subject(&db, private, s.owner).await;
    let result = poll(&db, s.community.id, private, s.owner).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("polls_subject_public_and_open")
    );
}

// T5 — votes: open poll before deadline, cast by the household.

#[sqlx::test]
async fn co_member_can_vote_for_their_household(db: PgPool) {
    let s = open_public_subject(&db).await;
    let partner = co_member(&db, s.community.id, s.owner, "partner@demo.test").await;
    let poll = poll(&db, s.community.id, s.subject, s.owner).await.unwrap();
    elector(&db, s.community.id, poll, s.owner, 100).await;
    assert!(
        vote(&db, s.community.id, poll, s.owner, partner)
            .await
            .is_ok()
    );
}

#[sqlx::test]
async fn neighbour_cannot_vote_for_another_household(db: PgPool) {
    let s = open_public_subject(&db).await;
    let neighbour = owner(&db, s.community.id, "neighbour@demo.test").await;
    let poll = poll(&db, s.community.id, s.subject, s.owner).await.unwrap();
    elector(&db, s.community.id, poll, s.owner, 100).await;
    let result = vote(&db, s.community.id, poll, s.owner, neighbour).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("poll_votes_cast_by_household")
    );
}

#[sqlx::test]
async fn removed_co_member_can_no_longer_vote(db: PgPool) {
    let s = open_public_subject(&db).await;
    let partner = co_member(&db, s.community.id, s.owner, "partner@demo.test").await;
    sqlx::query("update memberships set status = 'removed', removed_at = now() where id = $1")
        .bind(partner)
        .execute(&db)
        .await
        .unwrap();
    let poll = poll(&db, s.community.id, s.subject, s.owner).await.unwrap();
    elector(&db, s.community.id, poll, s.owner, 100).await;
    let result = vote(&db, s.community.id, poll, s.owner, partner).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("poll_votes_cast_by_household")
    );
}

#[sqlx::test]
async fn vote_after_deadline_is_rejected(db: PgPool) {
    let s = open_public_subject(&db).await;
    let poll: uuid::Uuid = sqlx::query_scalar(
        "insert into polls (community_id, subject_id, question, opened_at, deadline, created_by)
         values ($1, $2, 'Question ?', now() - interval '2 days', now() - interval '1 day', $3)
         returning id",
    )
    .bind(s.community.id)
    .bind(s.subject)
    .bind(s.owner)
    .fetch_one(&db)
    .await
    .unwrap();
    elector(&db, s.community.id, poll, s.owner, 100).await;
    let result = vote(&db, s.community.id, poll, s.owner, s.owner).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("poll_votes_poll_open")
    );
}

// T6 — co-members attach to owners.

#[sqlx::test]
async fn co_member_cannot_be_attached_to_a_syndic(db: PgPool) {
    let community = community(&db, "demo").await;
    let syndic = syndic(&db, community.id, "syndic@demo.test").await;
    let user = user(&db, "partner@demo.test").await;
    let result = sqlx::query(
        "insert into memberships (community_id, user_id, role, owner_membership_id)
         values ($1, $2, 'co_member', $3)",
    )
    .bind(community.id)
    .bind(user)
    .bind(syndic)
    .execute(&db)
    .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("memberships_co_member_of_owner")
    );
}

#[sqlx::test]
async fn co_member_can_be_attached_to_an_owner(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    // The helper panics if the insert is refused.
    co_member(&db, community.id, owner, "partner@demo.test").await;
}

#[sqlx::test]
async fn owner_with_a_co_member_cannot_change_role(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    co_member(&db, community.id, owner, "partner@demo.test").await;
    let result = sqlx::query("update memberships set role = 'syndic' where id = $1")
        .bind(owner)
        .execute(&db)
        .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("memberships_co_member_of_owner")
    );
}

// T7 — CS mandates.

#[sqlx::test]
async fn owner_can_hold_a_cs_mandate(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    assert!(cs_mandate(&db, &community, owner).await.is_ok());
}

#[sqlx::test]
async fn syndic_cannot_hold_a_cs_mandate(db: PgPool) {
    let community = community(&db, "demo").await;
    let syndic = syndic(&db, community.id, "syndic@demo.test").await;
    let result = cs_mandate(&db, &community, syndic).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("cs_mandates_eligible_member")
    );
}

#[sqlx::test]
async fn owner_and_co_member_cannot_both_hold_a_cs_mandate(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    let partner = co_member(&db, community.id, owner, "partner@demo.test").await;
    cs_mandate(&db, &community, owner).await.unwrap();
    let result = cs_mandate(&db, &community, partner).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("cs_mandates_one_per_household")
    );
}

// T8 — CS motion votes.

async fn abandonment_motion(db: &PgPool, s: &OpenSubject) -> uuid::Uuid {
    sqlx::query_scalar(
        "insert into cs_motions
             (community_id, subject_id, kind, cs_size, majority_required, proposal_reason,
              created_by, deadline)
         values ($1, $2, 'subject_abandonment', 1, 1, 'Doublon', $3, now() + interval '7 days')
         returning id",
    )
    .bind(s.community.id)
    .bind(s.subject)
    .bind(s.owner)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn motion_vote(
    db: &PgPool,
    community: uuid::Uuid,
    motion: uuid::Uuid,
    voter: uuid::Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into cs_motion_votes (motion_id, membership_id, community_id, approve)
         values ($1, $2, $3, true)",
    )
    .bind(motion)
    .bind(voter)
    .bind(community)
    .execute(db)
    .await
    .map(|_| ())
}

#[sqlx::test]
async fn cs_member_can_vote_on_a_pending_motion(db: PgPool) {
    let s = open_public_subject(&db).await;
    let motion = abandonment_motion(&db, &s).await;
    assert!(
        motion_vote(&db, s.community.id, motion, s.owner)
            .await
            .is_ok()
    );
}

#[sqlx::test]
async fn non_cs_member_cannot_vote_on_a_motion(db: PgPool) {
    let s = open_public_subject(&db).await;
    let neighbour = owner(&db, s.community.id, "neighbour@demo.test").await;
    let motion = abandonment_motion(&db, &s).await;
    let result = motion_vote(&db, s.community.id, motion, neighbour).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("cs_motion_votes_cs_member")
    );
}

#[sqlx::test]
async fn cs_vote_on_a_motion_is_final(db: PgPool) {
    let s = open_public_subject(&db).await;
    let motion = abandonment_motion(&db, &s).await;
    motion_vote(&db, s.community.id, motion, s.owner)
        .await
        .unwrap();
    let result = sqlx::query("update cs_motion_votes set approve = false, reason = 'Changé'")
        .execute(&db)
        .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("cs_motion_votes_final")
    );
}

#[sqlx::test]
async fn vote_on_a_resolved_motion_is_rejected(db: PgPool) {
    let s = open_public_subject(&db).await;
    let motion = abandonment_motion(&db, &s).await;
    sqlx::query("update cs_motions set status = 'rejected', resolved_at = now() where id = $1")
        .bind(motion)
        .execute(&db)
        .await
        .unwrap();
    let result = motion_vote(&db, s.community.id, motion, s.owner).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("cs_motion_votes_motion_pending")
    );
}

// T9 — participants only on private subjects.

async fn add_participant(
    db: &PgPool,
    community: uuid::Uuid,
    subject: uuid::Uuid,
    member: uuid::Uuid,
    added_by: uuid::Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into subject_participants (subject_id, membership_id, community_id, added_by)
         values ($1, $2, $3, $4)",
    )
    .bind(subject)
    .bind(member)
    .bind(community)
    .bind(added_by)
    .execute(db)
    .await
    .map(|_| ())
}

#[sqlx::test]
async fn participant_can_be_added_to_a_private_subject(db: PgPool) {
    let s = open_public_subject(&db).await;
    let neighbour = owner(&db, s.community.id, "neighbour@demo.test").await;
    let private = subject(&db, s.community.id, s.owner, "private").await;
    assert!(
        add_participant(&db, s.community.id, private, neighbour, s.owner)
            .await
            .is_ok()
    );
}

#[sqlx::test]
async fn participant_cannot_be_added_to_a_public_subject(db: PgPool) {
    let s = open_public_subject(&db).await;
    let neighbour = owner(&db, s.community.id, "neighbour@demo.test").await;
    let result = add_participant(&db, s.community.id, s.subject, neighbour, s.owner).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("subject_participants_private_subject")
    );
}

#[sqlx::test]
async fn syndic_cannot_be_invited_to_a_private_subject(db: PgPool) {
    let s = open_public_subject(&db).await;
    let syndic = syndic(&db, s.community.id, "syndic@demo.test").await;
    let private = subject(&db, s.community.id, s.owner, "private").await;
    let result = add_participant(&db, s.community.id, private, syndic, s.owner).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("subject_participants_member_role")
    );
}

// T10 — at most 10 files per comment.

#[sqlx::test]
async fn eleventh_file_on_a_comment_is_rejected(db: PgPool) {
    let s = open_public_subject(&db).await;
    let comment = comment(&db, s.community.id, s.subject, s.owner).await;
    for _ in 0..10 {
        comment_file(&db, s.community.id, s.subject, comment, s.owner)
            .await
            .unwrap();
    }
    let result = comment_file(&db, s.community.id, s.subject, comment, s.owner).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("stored_files_per_comment_limit")
    );
}

#[sqlx::test]
async fn deleted_files_do_not_count_towards_the_limit(db: PgPool) {
    let s = open_public_subject(&db).await;
    let comment = comment(&db, s.community.id, s.subject, s.owner).await;
    for _ in 0..10 {
        comment_file(&db, s.community.id, s.subject, comment, s.owner)
            .await
            .unwrap();
    }
    sqlx::query(
        "update stored_files set deleted_at = now(), deleted_by_membership_id = $2
         where id = (select id from stored_files where comment_id = $1 limit 1)",
    )
    .bind(comment)
    .bind(s.owner)
    .execute(&db)
    .await
    .unwrap();
    assert!(
        comment_file(&db, s.community.id, s.subject, comment, s.owner)
            .await
            .is_ok()
    );
}

// T11 — lots are owned by owners.

async fn own_lot(
    db: &PgPool,
    community: uuid::Uuid,
    member: uuid::Uuid,
) -> Result<(), sqlx::Error> {
    let lot: uuid::Uuid = sqlx::query_scalar(
        "insert into lots (community_id, number) values ($1, '12') returning id",
    )
    .bind(community)
    .fetch_one(db)
    .await?;
    sqlx::query(
        "insert into lot_ownerships (community_id, lot_id, owner_membership_id, valid_during)
         values ($1, $2, $3, tstzrange(now(), null))",
    )
    .bind(community)
    .bind(lot)
    .bind(member)
    .execute(db)
    .await
    .map(|_| ())
}

#[sqlx::test]
async fn owner_can_own_a_lot(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    assert!(own_lot(&db, community.id, owner).await.is_ok());
}

#[sqlx::test]
async fn co_member_cannot_own_a_lot(db: PgPool) {
    let community = community(&db, "demo").await;
    let owner = owner(&db, community.id, "owner@demo.test").await;
    let partner = co_member(&db, community.id, owner, "partner@demo.test").await;
    let result = own_lot(&db, community.id, partner).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("lot_ownerships_owner_role")
    );
}

// T12 — Syndic statuses agree with the handoff, checked at commit.

async fn decide_adopted(db: &PgPool, subject: uuid::Uuid) {
    sqlx::query(
        "update subjects set status = 'decided', decision_outcome = 'adopted', closed_at = now()
         where id = $1",
    )
    .bind(subject)
    .execute(db)
    .await
    .unwrap();
}

#[sqlx::test]
async fn handing_to_syndic_with_a_handoff_commits(db: PgPool) {
    let s = open_public_subject(&db).await;
    decide_adopted(&db, s.subject).await;

    let mut tx = db.begin().await.unwrap();
    sqlx::query(
        "update subjects set status = 'handed_to_syndic', syndic_visible_at = now() where id = $1",
    )
    .bind(s.subject)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "insert into syndic_handoffs (community_id, subject_id, request_text, handed_by_membership_id)
         values ($1, $2, 'Faire intervenir un plombier.', $3)",
    )
    .bind(s.community.id)
    .bind(s.subject)
    .bind(s.owner)
    .execute(&mut *tx)
    .await
    .unwrap();
    assert!(tx.commit().await.is_ok());
}

#[sqlx::test]
async fn handing_to_syndic_without_a_handoff_fails_at_commit(db: PgPool) {
    let s = open_public_subject(&db).await;
    decide_adopted(&db, s.subject).await;

    let mut tx = db.begin().await.unwrap();
    sqlx::query(
        "update subjects set status = 'handed_to_syndic', syndic_visible_at = now() where id = $1",
    )
    .bind(s.subject)
    .execute(&mut *tx)
    .await
    .unwrap();
    assert_eq!(
        violated_constraint(tx.commit().await).as_deref(),
        Some("syndic_handoffs_status_consistency")
    );
}

#[sqlx::test]
async fn handoff_on_a_subject_not_handed_over_fails_at_commit(db: PgPool) {
    let s = open_public_subject(&db).await;
    decide_adopted(&db, s.subject).await;
    let result = sqlx::query(
        "insert into syndic_handoffs (community_id, subject_id, request_text, handed_by_membership_id)
         values ($1, $2, 'Faire intervenir un plombier.', $3)",
    )
    .bind(s.community.id)
    .bind(s.subject)
    .bind(s.owner)
    .execute(&db)
    .await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("syndic_handoffs_status_consistency")
    );
}

#[sqlx::test]
async fn acknowledged_status_requires_an_acknowledgement_date(db: PgPool) {
    let s = open_public_subject(&db).await;
    decide_adopted(&db, s.subject).await;
    let mut tx = db.begin().await.unwrap();
    sqlx::query(
        "update subjects set status = 'handed_to_syndic', syndic_visible_at = now() where id = $1",
    )
    .bind(s.subject)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "insert into syndic_handoffs (community_id, subject_id, request_text, handed_by_membership_id)
         values ($1, $2, 'Faire intervenir un plombier.', $3)",
    )
    .bind(s.community.id)
    .bind(s.subject)
    .bind(s.owner)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("update subjects set status = 'acknowledged' where id = $1")
        .bind(s.subject)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        violated_constraint(tx.commit().await).as_deref(),
        Some("syndic_handoffs_status_consistency")
    );
}

// T13 — history is append-only.

async fn subject_event(db: &PgPool, s: &OpenSubject) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into subject_events (community_id, subject_id, actor_kind, actor_membership_id, kind)
         values ($1, $2, 'member', $3, 'created')",
    )
    .bind(s.community.id)
    .bind(s.subject)
    .bind(s.owner)
    .execute(db)
    .await
    .map(|_| ())
}

#[sqlx::test]
async fn history_rows_can_be_added(db: PgPool) {
    let s = open_public_subject(&db).await;
    assert!(subject_event(&db, &s).await.is_ok());
}

#[sqlx::test]
async fn history_rows_cannot_be_deleted(db: PgPool) {
    let s = open_public_subject(&db).await;
    subject_event(&db, &s).await.unwrap();
    let result = sqlx::query("delete from subject_events").execute(&db).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("history_append_only")
    );
}

#[sqlx::test]
async fn history_cannot_be_truncated(db: PgPool) {
    let s = open_public_subject(&db).await;
    subject_event(&db, &s).await.unwrap();
    let result = sqlx::query("truncate subject_events").execute(&db).await;
    assert_eq!(
        violated_constraint(result).as_deref(),
        Some("history_append_only")
    );
}

#[sqlx::test]
async fn app_role_cannot_update_history(db: PgPool) {
    let s = open_public_subject(&db).await;
    subject_event(&db, &s).await.unwrap();
    let mut conn = db.acquire().await.unwrap();
    act_as_app_role(&mut conn).await;
    let result = sqlx::query("update subject_events set kind = 'edited'")
        .execute(&mut *conn)
        .await;
    assert_eq!(sqlstate(result).as_deref(), Some("42501")); // insufficient_privilege
}

#[sqlx::test]
async fn app_role_can_add_history(db: PgPool) {
    let s = open_public_subject(&db).await;
    let mut conn = db.acquire().await.unwrap();
    act_as_app_role(&mut conn).await;
    let result = sqlx::query(
        "insert into subject_events (community_id, subject_id, actor_kind, kind)
         values ($1, $2, 'system', 'created')",
    )
    .bind(s.community.id)
    .bind(s.subject)
    .execute(&mut *conn)
    .await;
    assert!(result.is_ok());
}

// T14 — updated_at follows changes.

#[sqlx::test]
async fn updating_a_subject_refreshes_updated_at(db: PgPool) {
    let s = open_public_subject(&db).await;
    sqlx::query("update subjects set updated_at = '2000-01-01' where id = $1")
        .bind(s.subject)
        .execute(&db)
        .await
        .unwrap();
    let refreshed: bool = sqlx::query_scalar(
        "select updated_at > '2001-01-01'::timestamptz from subjects where id = $1",
    )
    .bind(s.subject)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(refreshed);
}
