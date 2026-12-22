//! An email queued earlier must not go out once things moved on: the owner
//! answered their invitation, sold their last lot, had their account
//! anonymized, or the subject left the stage the email was about. The job
//! then ends quietly, neither sent nor failed.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use std::str::FromStr;

use common_act::jobs::job::{
    CoMemberInvitationEmail, InvitationEmail, Job, SubjectEmail, SubjectReminderEmail, enqueue_job,
};
use sqlx::PgPool;
use support::web::send_queued_emails;
use uuid::Uuid;

/// One of our identifier newtypes, from a test's UUID.
fn id<T: FromStr>(uuid: Uuid) -> T
where
    T::Err: std::fmt::Debug,
{
    uuid.to_string().parse().unwrap()
}

/// Queues `job`, runs the queue, and returns how many emails went out;
/// every job must end done, none dead.
async fn run(db: &PgPool, job: Job) -> usize {
    enqueue_job(db, &job, None).await.unwrap();
    let sent = send_queued_emails(db).await.len();
    let unfinished: i64 = sqlx::query_scalar("select count(*) from jobs where status <> 'done'")
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(unfinished, 0, "the job ends quietly, it does not fail");
    sent
}

async fn anonymize(db: &PgPool, membership: Uuid) {
    sqlx::query(
        "update users set email = null, first_name = null, last_name = null,
                          anonymized_at = now()
         where id = (select user_id from memberships where id = $1)",
    )
    .bind(membership)
    .execute(db)
    .await
    .unwrap();
}

/// An owner invited to join, holding one lot.
async fn invited_owner(db: &PgPool) -> (Uuid, Uuid) {
    let community = support::community(db, "demo").await;
    support::data_controller(db, community.id).await;
    let owner = support::listed_owner(db, community.id, "alice@example.test").await;
    sqlx::query("update memberships set status = 'invited', invited_at = now() where id = $1")
        .bind(owner)
        .execute(db)
        .await
        .unwrap();
    let lot = support::lot(db, community.id, "12", 300).await;
    support::ownership(db, community.id, lot, owner, "2020-01-01", None).await;
    (community.id, owner)
}

fn invitation(community: Uuid, owner: Uuid) -> Job {
    Job::InvitationEmail(InvitationEmail {
        community_id: id(community),
        membership_id: id(owner),
        reminder: false,
    })
}

#[sqlx::test]
async fn an_invitation_goes_to_an_invited_owner(db: PgPool) {
    let (community, owner) = invited_owner(&db).await;
    assert_eq!(
        run(&db, invitation(community, owner)).await,
        1,
        "the control case"
    );
}

#[sqlx::test]
async fn no_invitation_once_the_owner_has_answered(db: PgPool) {
    let (community, owner) = invited_owner(&db).await;
    sqlx::query("update memberships set status = 'active', joined_at = now() where id = $1")
        .bind(owner)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(run(&db, invitation(community, owner)).await, 0);
}

#[sqlx::test]
async fn no_invitation_to_an_owner_who_no_longer_holds_a_lot(db: PgPool) {
    let (community, owner) = invited_owner(&db).await;
    sqlx::query("update lot_ownerships set valid_during = tstzrange('2020-01-01', now())")
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(run(&db, invitation(community, owner)).await, 0);
}

#[sqlx::test]
async fn no_invitation_to_an_anonymized_account(db: PgPool) {
    let (community, owner) = invited_owner(&db).await;
    anonymize(&db, owner).await;
    assert_eq!(run(&db, invitation(community, owner)).await, 0);
}

#[sqlx::test]
async fn no_co_member_invitation_once_answered_or_anonymized(db: PgPool) {
    let community = support::community(&db, "demo").await;
    support::data_controller(&db, community.id).await;
    let owner = support::owner(&db, community.id, "alice@example.test").await;
    let co_member = support::co_member(&db, community.id, owner, "ana@example.test").await;
    let job = Job::CoMemberInvitationEmail(CoMemberInvitationEmail {
        community_id: id(community.id),
        membership_id: id(co_member),
        owner_membership_id: id(owner),
    });
    // The helper's co-member has already joined.
    assert_eq!(run(&db, job.clone()).await, 0, "no longer invited");
    sqlx::query("update memberships set status = 'invited', joined_at = null where id = $1")
        .bind(co_member)
        .execute(&db)
        .await
        .unwrap();
    anonymize(&db, owner).await;
    assert_eq!(run(&db, job).await, 0, "the inviting owner was anonymized");
}

/// A community with Alice (author) and Bob (CS), and a subject of Alice's.
async fn subject(db: &PgPool, opened: bool) -> (Uuid, Uuid, Uuid, Uuid) {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    support::cs_mandate(db, &community, bob).await.unwrap();
    let subject = support::public_subject(db, community.id, alice, "Interphone", 3, opened).await;
    (community.id, alice, bob, subject)
}

fn about(community: Uuid, subject: Uuid, recipient: Uuid) -> SubjectEmail {
    SubjectEmail {
        community_id: id(community),
        subject_id: id(subject),
        recipient: id(recipient),
    }
}

#[sqlx::test]
async fn the_cs_hears_of_a_pending_subject_only_while_it_is_pending(db: PgPool) {
    let (community, _, bob, subject) = subject(&db, true).await;
    let pending = Job::SubjectPendingEmail(about(community, subject, bob));
    assert_eq!(run(&db, pending).await, 0, "already validated");
    let reminder = Job::SubjectReminderEmail(SubjectReminderEmail {
        subject: about(community, subject, bob),
        days_waiting: 3,
    });
    assert_eq!(run(&db, reminder).await, 0, "no reminder either");
}

#[sqlx::test]
async fn no_subject_email_to_a_member_who_left(db: PgPool) {
    let (community, alice, bob, subject) = subject(&db, true).await;
    sqlx::query("update memberships set status = 'removed', removed_at = now() where id = $1")
        .bind(bob)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        run(&db, Job::SubjectOpenedEmail(about(community, subject, bob))).await,
        0
    );
    assert_eq!(
        run(
            &db,
            Job::SubjectOpenedEmail(about(community, subject, alice))
        )
        .await,
        1,
        "the control case"
    );
}

#[sqlx::test]
async fn no_abandonment_email_for_a_subject_that_was_not_abandoned(db: PgPool) {
    let (community, alice, _, subject) = subject(&db, true).await;
    assert_eq!(
        run(
            &db,
            Job::SubjectAbandonedEmail(about(community, subject, alice))
        )
        .await,
        0
    );
}
