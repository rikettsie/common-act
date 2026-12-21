//! Rust mirrors of the PostgreSQL enum types (`schema.md` §3).
//!
//! Matching on them is exhaustive, so adding a status forces every use
//! site to be revisited. A test checks each type against the database.

/// A person's role in a community.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "membership_role", rename_all = "snake_case")]
pub enum MembershipRole {
    /// A co-owner: the voting unit, with their household.
    Owner,
    /// A second login attached to an owner, sharing their vote.
    CoMember,
    /// A contact of the property manager (no vote).
    Syndic,
}

/// Where a membership stands in the invitation process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "membership_status", rename_all = "snake_case")]
pub enum MembershipStatus {
    /// Known from the Syndic's list; no invitation sent yet.
    Listed,
    /// Invited, not yet accepted.
    Invited,
    /// Accepted; the person can sign in.
    Active,
    /// The invitation was declined.
    Declined,
    /// Removed from the community (e.g. after a sale).
    Removed,
}

/// Who can see a subject. Never changes once set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "subject_visibility", rename_all = "snake_case")]
pub enum SubjectVisibility {
    /// Every member of the community.
    Public,
    /// Invited participants and the CS only.
    Private,
}

/// A subject's place in its lifecycle (decisions.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "subject_status", rename_all = "snake_case")]
pub enum SubjectStatus {
    /// Opened by a member, waiting for a CS member to validate it.
    Pending,
    /// Validated: open to discussion and polls.
    Open,
    /// A poll result was certified by the CS majority.
    Decided,
    /// An adopted decision was handed to the property manager.
    HandedToSyndic,
    /// The property manager acknowledged the handoff.
    Acknowledged,
    /// The property manager reported the work as done.
    Done,
    /// Ended without a decision, by its author or a CS member; may reopen.
    Closed,
    /// Abandoned by a CS majority, with a reason.
    Abandoned,
    /// Withdrawn by its author while still pending.
    Withdrawn,
}

/// The outcome recorded on a decided subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "decision_outcome", rename_all = "snake_case")]
pub enum DecisionOutcome {
    /// The proposal was adopted.
    Adopted,
    /// The proposal was rejected.
    Rejected,
}

/// Where a poll stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "poll_status", rename_all = "snake_case")]
pub enum PollStatus {
    /// Accepting votes until its deadline.
    Open,
    /// Past its deadline, waiting for CS certification.
    Closed,
    /// Its result was certified by the CS majority.
    Certified,
    /// The CS majority refused to certify its result.
    NotCertified,
}

/// The result of a closed poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "poll_outcome", rename_all = "snake_case")]
pub enum PollOutcome {
    /// More yes than no tantièmes.
    Adopted,
    /// No more yes than no tantièmes (a tie rejects).
    Rejected,
    /// No yes or no vote was cast.
    RejectedNoVotes,
}

/// A household's answer to a poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "vote_choice", rename_all = "snake_case")]
pub enum VoteChoice {
    /// For the proposal.
    Yes,
    /// Against the proposal.
    No,
    /// Neither; not counted in the outcome.
    Abstain,
}

/// How a vote was cast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "vote_channel", rename_all = "snake_case")]
pub enum VoteChannel {
    /// In the application, while signed in.
    App,
    /// Through a one-use link sent by email.
    Email,
}

/// What a CS motion decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "cs_motion_kind", rename_all = "snake_case")]
pub enum CsMotionKind {
    /// Certifying (or refusing) a poll result.
    PollCertification,
    /// Abandoning a subject.
    SubjectAbandonment,
}

/// Where a CS motion stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "cs_motion_status", rename_all = "snake_case")]
pub enum CsMotionStatus {
    /// Waiting for the CS majority.
    Pending,
    /// Approved by the CS majority.
    Approved,
    /// Rejected by the CS majority.
    Rejected,
}

/// Who a comment is for (0033): the members' discussion, which the Syndic
/// never sees, or the exchanges with the Syndic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "comment_thread", rename_all = "snake_case")]
pub enum CommentThread {
    /// Among members.
    Members,
    /// With the Syndic: its contacts, the CS and the subject's author.
    Syndic,
}

/// What a comment is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "comment_kind", rename_all = "snake_case")]
pub enum CommentKind {
    /// A member's message.
    Comment,
    /// A property manager's reply, recorded by a CS member.
    SyndicResponse,
}

/// What a stored file is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "file_purpose", rename_all = "snake_case")]
pub enum FilePurpose {
    /// Attached to a subject or a comment.
    Attachment,
    /// The community's logo.
    CommunityLogo,
}

/// What a link sent by email allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "token_purpose", rename_all = "snake_case")]
pub enum TokenPurpose {
    /// Signing in.
    Login,
    /// Accepting an invitation.
    Invitation,
    /// Voting on one poll.
    Vote,
    /// Acknowledging or completing a handoff.
    SyndicAction,
}

/// Who performed a recorded action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "actor_kind", rename_all = "snake_case")]
pub enum ActorKind {
    /// A signed-in member.
    Member,
    /// The property manager, through an emailed action link.
    SyndicLink,
    /// A platform administrator.
    PlatformAdmin,
    /// The application itself (sweeper, jobs).
    System,
}

/// Where a background job stands (0009).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[cfg_attr(test, derive(strum::EnumIter))]
#[sqlx(type_name = "job_status", rename_all = "snake_case")]
pub enum JobStatus {
    /// Waiting to run, from its `run_at` time (also after a retryable failure).
    Pending,
    /// Claimed by a worker and running.
    Running,
    /// Finished successfully.
    Done,
    /// Given up: permanent error or no attempt left.
    Dead,
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::{PgPool, Postgres};
    use strum::IntoEnumIterator;

    /// The labels PostgreSQL defines for `type_name`, in declaration order.
    async fn database_labels(db: &PgPool, type_name: &str) -> Vec<String> {
        sqlx::query_scalar(
            "select e.enumlabel::text from pg_enum e
             join pg_type t on t.oid = e.enumtypid
             where t.typname = $1 order by e.enumsortorder",
        )
        .bind(type_name)
        .fetch_all(db)
        .await
        .expect("read pg_enum")
    }

    /// Each Rust variant, encoded by sqlx and read back as text by PostgreSQL.
    /// Also checks that the variant decodes back to itself.
    async fn rust_labels<E>(db: &PgPool) -> Vec<String>
    where
        E: IntoEnumIterator
            + sqlx::Type<Postgres>
            + for<'q> sqlx::Encode<'q, Postgres>
            + for<'r> sqlx::Decode<'r, Postgres>
            + PartialEq
            + std::fmt::Debug
            + Copy
            + Send
            + Unpin,
    {
        let mut labels = Vec::new();
        for variant in E::iter() {
            let (label, decoded): (String, E) = sqlx::query_as("select $1::text, $1")
                .bind(variant)
                .fetch_one(db)
                .await
                .expect("encode and decode variant");
            assert_eq!(decoded, variant, "decoding {label}");
            labels.push(label);
        }
        labels
    }

    #[sqlx::test]
    async fn membership_role_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<MembershipRole>(&db).await,
            database_labels(&db, "membership_role").await
        );
    }

    #[sqlx::test]
    async fn membership_status_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<MembershipStatus>(&db).await,
            database_labels(&db, "membership_status").await
        );
    }

    #[sqlx::test]
    async fn subject_visibility_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<SubjectVisibility>(&db).await,
            database_labels(&db, "subject_visibility").await
        );
    }

    #[sqlx::test]
    async fn subject_status_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<SubjectStatus>(&db).await,
            database_labels(&db, "subject_status").await
        );
    }

    #[sqlx::test]
    async fn decision_outcome_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<DecisionOutcome>(&db).await,
            database_labels(&db, "decision_outcome").await
        );
    }

    #[sqlx::test]
    async fn poll_status_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<PollStatus>(&db).await,
            database_labels(&db, "poll_status").await
        );
    }

    #[sqlx::test]
    async fn poll_outcome_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<PollOutcome>(&db).await,
            database_labels(&db, "poll_outcome").await
        );
    }

    #[sqlx::test]
    async fn vote_choice_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<VoteChoice>(&db).await,
            database_labels(&db, "vote_choice").await
        );
    }

    #[sqlx::test]
    async fn vote_channel_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<VoteChannel>(&db).await,
            database_labels(&db, "vote_channel").await
        );
    }

    #[sqlx::test]
    async fn cs_motion_kind_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<CsMotionKind>(&db).await,
            database_labels(&db, "cs_motion_kind").await
        );
    }

    #[sqlx::test]
    async fn cs_motion_status_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<CsMotionStatus>(&db).await,
            database_labels(&db, "cs_motion_status").await
        );
    }

    #[sqlx::test]
    async fn comment_kind_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<CommentKind>(&db).await,
            database_labels(&db, "comment_kind").await
        );
    }

    #[sqlx::test]
    async fn file_purpose_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<FilePurpose>(&db).await,
            database_labels(&db, "file_purpose").await
        );
    }

    #[sqlx::test]
    async fn token_purpose_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<TokenPurpose>(&db).await,
            database_labels(&db, "token_purpose").await
        );
    }

    #[sqlx::test]
    async fn actor_kind_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<ActorKind>(&db).await,
            database_labels(&db, "actor_kind").await
        );
    }

    #[sqlx::test]
    async fn job_status_matches_the_database(db: PgPool) {
        assert_eq!(
            rust_labels::<JobStatus>(&db).await,
            database_labels(&db, "job_status").await
        );
    }
}
