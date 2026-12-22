//! The application's job kinds. Each kind has a typed payload holding
//! identifiers only (never personal data: see `tech.md`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgExecutor;

use crate::domain::ids::{CommunityId, MembershipId, PollId, SubjectId, UserId};
use crate::history::CommunityEventId;
use crate::jobs::{ClaimedJob, JobError, JobId, enqueue};
pub use crate::subjects::digest::DigestEmail;

/// A job the application knows how to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// Send email 03: a login link for one person in one community.
    LoginLinkEmail(LoginLinkEmail),
    /// Send email 14: the daily comment digest, to one member.
    CommentDigestEmail(DigestEmail),
    /// Send email 16: a lot's tantièmes were corrected.
    TantiemesChangedEmail(TantiemesChangedEmail),
    /// Send email 01: an owner's invitation, or its single reminder.
    InvitationEmail(InvitationEmail),
    /// Send email 02: an owner invites a co-member.
    CoMemberInvitationEmail(CoMemberInvitationEmail),
    /// Send email 04: a new subject waits for the CS.
    SubjectPendingEmail(SubjectEmail),
    /// Send email 05: a subject was opened.
    SubjectOpenedEmail(SubjectEmail),
    /// Send email 17: the CS abandoned a subject, to its author.
    SubjectAbandonedEmail(SubjectEmail),
    /// Send email 12: a decision handed over, to one Syndic contact.
    HandoffEmail(SubjectEmail),
    /// Send email 15: a subject shown to the Syndic, to one contact.
    SubjectShownToSyndicEmail(SubjectEmail),
    /// Send email 13: the Syndic acknowledged, to the author or a CS member.
    SyndicAcknowledgedEmail(SubjectEmail),
    /// Send email 13: the Syndic reported it done, to one member.
    SyndicDoneEmail(SubjectEmail),
    /// Send email 09: a subject still waits for the CS.
    SubjectReminderEmail(SubjectReminderEmail),
    /// Send email 06: a poll opened, to one member of a household called.
    PollOpenedEmail(PollEmail),
    /// Send email 07: two days left, to one member of a household that has
    /// not voted.
    PollReminderEmail(PollEmail),
    /// Send email 08: a poll closed, to one CS member, who certifies it.
    PollClosedEmail(PollEmail),
    /// Send email 09 (certification): to one CS member who has not decided.
    CertificationReminderEmail(PollEmail),
    /// Send email 10: the CS certified a result, to one member.
    PollCertifiedEmail(PollEmail),
    /// Send email 11: the CS refused to certify a result, to one member.
    PollNotCertifiedEmail(PollEmail),
}

/// Payload of the poll emails: which poll, to whom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollEmail {
    /// The community concerned.
    pub community_id: CommunityId,
    /// The poll.
    pub poll_id: PollId,
    /// An owner or co-member of a household called to vote.
    pub recipient: MembershipId,
}

/// Payload of [`Job::LoginLinkEmail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginLinkEmail {
    /// Who asked to sign in.
    pub user_id: UserId,
    /// Where they want to sign in.
    pub community_id: CommunityId,
}

/// Payload of [`Job::TantiemesChangedEmail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TantiemesChangedEmail {
    /// The community concerned.
    pub community_id: CommunityId,
    /// The `tantiemes_changed` history entry: lot, old and new values, author.
    pub event_id: CommunityEventId,
    /// Who receives this email.
    pub recipient: MembershipId,
    /// Which version they receive.
    pub audience: TantiemesAudience,
}

/// The two versions of email 16.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TantiemesAudience {
    /// A CS member: who changed what, and the new total.
    Cs,
    /// The lot's owner: their new voting weight.
    Owner,
}

/// Payload of [`Job::InvitationEmail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitationEmail {
    /// The community inviting.
    pub community_id: CommunityId,
    /// The owner's membership, `invited`.
    pub membership_id: MembershipId,
    /// Whether this is the single reminder.
    pub reminder: bool,
}

/// Payload of [`Job::CoMemberInvitationEmail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoMemberInvitationEmail {
    /// The community.
    pub community_id: CommunityId,
    /// The co-member's membership, `invited`.
    pub membership_id: MembershipId,
    /// The owner who invites them.
    pub owner_membership_id: MembershipId,
}

/// Payload of the subject emails: which subject, to whom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectEmail {
    /// The community.
    pub community_id: CommunityId,
    /// The subject.
    pub subject_id: SubjectId,
    /// Who receives this email.
    pub recipient: MembershipId,
}

/// Payload of [`Job::SubjectReminderEmail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectReminderEmail {
    /// Which subject, to whom.
    #[serde(flatten)]
    pub subject: SubjectEmail,
    /// How many days it has been pending, when the reminder was decided.
    pub days_waiting: i32,
}

const LOGIN_LINK_EMAIL: &str = "email.login_link";
const COMMENT_DIGEST_EMAIL: &str = "email.comment_digest";
const SUBJECT_PENDING_EMAIL: &str = "email.subject_pending";
const SUBJECT_OPENED_EMAIL: &str = "email.subject_opened";
const SUBJECT_ABANDONED_EMAIL: &str = "email.subject_abandoned";
const HANDOFF_EMAIL: &str = "email.handoff";
const SUBJECT_SHOWN_TO_SYNDIC_EMAIL: &str = "email.subject_shown_to_syndic";
const SYNDIC_ACKNOWLEDGED_EMAIL: &str = "email.syndic_acknowledged";
const SYNDIC_DONE_EMAIL: &str = "email.syndic_done";
const SUBJECT_REMINDER_EMAIL: &str = "email.subject_reminder";
const POLL_OPENED_EMAIL: &str = "email.poll_opened";
const POLL_REMINDER_EMAIL: &str = "email.poll_reminder";
const POLL_CLOSED_EMAIL: &str = "email.poll_closed";
const CERTIFICATION_REMINDER_EMAIL: &str = "email.certification_reminder";
const POLL_CERTIFIED_EMAIL: &str = "email.poll_certified";
const POLL_NOT_CERTIFIED_EMAIL: &str = "email.poll_not_certified";
/// The `jobs.kind` of [`Job::CoMemberInvitationEmail`], also used to count
/// an owner's recent invitations.
pub(crate) const CO_MEMBER_INVITATION_EMAIL: &str = "email.co_member_invitation";
const INVITATION_EMAIL: &str = "email.invitation";
const TANTIEMES_CHANGED_EMAIL: &str = "email.tantiemes_changed";

impl Job {
    /// The value stored in `jobs.kind`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::LoginLinkEmail(_) => LOGIN_LINK_EMAIL,
            Self::CommentDigestEmail(_) => COMMENT_DIGEST_EMAIL,
            Self::TantiemesChangedEmail(_) => TANTIEMES_CHANGED_EMAIL,
            Self::InvitationEmail(_) => INVITATION_EMAIL,
            Self::CoMemberInvitationEmail(_) => CO_MEMBER_INVITATION_EMAIL,
            Self::SubjectPendingEmail(_) => SUBJECT_PENDING_EMAIL,
            Self::SubjectOpenedEmail(_) => SUBJECT_OPENED_EMAIL,
            Self::SubjectAbandonedEmail(_) => SUBJECT_ABANDONED_EMAIL,
            Self::HandoffEmail(_) => HANDOFF_EMAIL,
            Self::SubjectShownToSyndicEmail(_) => SUBJECT_SHOWN_TO_SYNDIC_EMAIL,
            Self::SyndicAcknowledgedEmail(_) => SYNDIC_ACKNOWLEDGED_EMAIL,
            Self::SyndicDoneEmail(_) => SYNDIC_DONE_EMAIL,
            Self::SubjectReminderEmail(_) => SUBJECT_REMINDER_EMAIL,
            Self::PollOpenedEmail(_) => POLL_OPENED_EMAIL,
            Self::PollReminderEmail(_) => POLL_REMINDER_EMAIL,
            Self::PollClosedEmail(_) => POLL_CLOSED_EMAIL,
            Self::CertificationReminderEmail(_) => CERTIFICATION_REMINDER_EMAIL,
            Self::PollCertifiedEmail(_) => POLL_CERTIFIED_EMAIL,
            Self::PollNotCertifiedEmail(_) => POLL_NOT_CERTIFIED_EMAIL,
        }
    }

    fn payload(&self) -> Result<Value, serde_json::Error> {
        match self {
            Self::LoginLinkEmail(payload) => serde_json::to_value(payload),
            Self::CommentDigestEmail(payload) => serde_json::to_value(payload),
            Self::TantiemesChangedEmail(payload) => serde_json::to_value(payload),
            Self::InvitationEmail(payload) => serde_json::to_value(payload),
            Self::CoMemberInvitationEmail(payload) => serde_json::to_value(payload),
            Self::SubjectReminderEmail(payload) => serde_json::to_value(payload),
            Self::PollOpenedEmail(payload)
            | Self::PollReminderEmail(payload)
            | Self::PollClosedEmail(payload)
            | Self::CertificationReminderEmail(payload)
            | Self::PollCertifiedEmail(payload)
            | Self::PollNotCertifiedEmail(payload) => serde_json::to_value(payload),
            Self::SubjectPendingEmail(payload)
            | Self::SubjectOpenedEmail(payload)
            | Self::SubjectAbandonedEmail(payload)
            | Self::HandoffEmail(payload)
            | Self::SubjectShownToSyndicEmail(payload)
            | Self::SyndicAcknowledgedEmail(payload)
            | Self::SyndicDoneEmail(payload) => serde_json::to_value(payload),
        }
    }

    /// Reads a claimed job back into a [`Job`].
    ///
    /// # Errors
    ///
    /// Returns [`JobError::Permanent`] for a malformed payload: retrying
    /// would never help. Returns [`JobError::Retryable`] for an unknown kind:
    /// a newer instance of the application, running alongside during a
    /// deployment, may know it.
    pub fn from_claimed(job: &ClaimedJob) -> Result<Self, JobError> {
        let malformed = |_| JobError::Permanent(format!("malformed payload for {}", job.kind));
        match job.kind.as_str() {
            COMMENT_DIGEST_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::CommentDigestEmail)
                .map_err(malformed),
            LOGIN_LINK_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::LoginLinkEmail)
                .map_err(malformed),
            TANTIEMES_CHANGED_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::TantiemesChangedEmail)
                .map_err(malformed),
            INVITATION_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::InvitationEmail)
                .map_err(malformed),
            CO_MEMBER_INVITATION_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::CoMemberInvitationEmail)
                .map_err(malformed),
            SUBJECT_PENDING_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::SubjectPendingEmail)
                .map_err(malformed),
            SUBJECT_OPENED_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::SubjectOpenedEmail)
                .map_err(malformed),
            SUBJECT_ABANDONED_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::SubjectAbandonedEmail)
                .map_err(malformed),
            HANDOFF_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::HandoffEmail)
                .map_err(malformed),
            SUBJECT_SHOWN_TO_SYNDIC_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::SubjectShownToSyndicEmail)
                .map_err(malformed),
            SYNDIC_ACKNOWLEDGED_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::SyndicAcknowledgedEmail)
                .map_err(malformed),
            SYNDIC_DONE_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::SyndicDoneEmail)
                .map_err(malformed),
            SUBJECT_REMINDER_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::SubjectReminderEmail)
                .map_err(malformed),
            POLL_OPENED_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::PollOpenedEmail)
                .map_err(malformed),
            POLL_REMINDER_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::PollReminderEmail)
                .map_err(malformed),
            POLL_CLOSED_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::PollClosedEmail)
                .map_err(malformed),
            CERTIFICATION_REMINDER_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::CertificationReminderEmail)
                .map_err(malformed),
            POLL_CERTIFIED_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::PollCertifiedEmail)
                .map_err(malformed),
            POLL_NOT_CERTIFIED_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::PollNotCertifiedEmail)
                .map_err(malformed),
            // Another instance of the application, newer than this one, may
            // know this kind (during a deployment): leave it for it to run.
            other => Err(JobError::Retryable(format!("unknown job kind {other:?}"))),
        }
    }
}

/// Adds a typed job to the queue (see [`enqueue`]).
///
/// # Errors
///
/// Returns the database error.
pub async fn enqueue_job<'c>(
    executor: impl PgExecutor<'c>,
    job: &Job,
    dedup_key: Option<&str>,
) -> Result<Option<JobId>, sqlx::Error> {
    let payload = job
        .payload()
        .map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    enqueue(executor, job.kind(), &payload, dedup_key).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_round_trips_through_its_stored_form() {
        let job = Job::LoginLinkEmail(LoginLinkEmail {
            user_id: "0193f6a2-7b1c-7d3e-8f40-123456789abc".parse().unwrap(),
            community_id: "0193f6a2-7b1c-7d3e-8f40-cba987654321".parse().unwrap(),
        });
        let claimed = ClaimedJob {
            id: JobId(1),
            kind: job.kind().to_owned(),
            payload: job.payload().unwrap(),
            attempt: 1,
        };
        assert_eq!(Job::from_claimed(&claimed).unwrap(), job);
    }

    #[test]
    fn tantiemes_changed_job_round_trips_through_its_stored_form() {
        let job = Job::TantiemesChangedEmail(TantiemesChangedEmail {
            community_id: "0193f6a2-7b1c-7d3e-8f40-cba987654321".parse().unwrap(),
            event_id: serde_json::from_value(serde_json::json!(42)).unwrap(),
            recipient: "0193f6a2-7b1c-7d3e-8f40-123456789abc".parse().unwrap(),
            audience: TantiemesAudience::Owner,
        });
        let claimed = ClaimedJob {
            id: JobId(1),
            kind: job.kind().to_owned(),
            payload: job.payload().unwrap(),
            attempt: 1,
        };
        assert_eq!(Job::from_claimed(&claimed).unwrap(), job);
    }

    #[test]
    fn invitation_job_round_trips_through_its_stored_form() {
        let job = Job::InvitationEmail(InvitationEmail {
            community_id: "0193f6a2-7b1c-7d3e-8f40-cba987654321".parse().unwrap(),
            membership_id: "0193f6a2-7b1c-7d3e-8f40-123456789abc".parse().unwrap(),
            reminder: true,
        });
        let claimed = ClaimedJob {
            id: JobId(1),
            kind: job.kind().to_owned(),
            payload: job.payload().unwrap(),
            attempt: 1,
        };
        assert_eq!(Job::from_claimed(&claimed).unwrap(), job);
    }

    #[test]
    fn co_member_invitation_job_round_trips_through_its_stored_form() {
        let job = Job::CoMemberInvitationEmail(CoMemberInvitationEmail {
            community_id: "0193f6a2-7b1c-7d3e-8f40-cba987654321".parse().unwrap(),
            membership_id: "0193f6a2-7b1c-7d3e-8f40-123456789abc".parse().unwrap(),
            owner_membership_id: "0193f6a2-7b1c-7d3e-8f40-aaaaaaaaaaaa".parse().unwrap(),
        });
        let claimed = ClaimedJob {
            id: JobId(1),
            kind: job.kind().to_owned(),
            payload: job.payload().unwrap(),
            attempt: 1,
        };
        assert_eq!(Job::from_claimed(&claimed).unwrap(), job);
    }

    #[test]
    fn subject_reminder_job_round_trips_through_its_stored_form() {
        let job = Job::SubjectReminderEmail(SubjectReminderEmail {
            subject: SubjectEmail {
                community_id: "0193f6a2-7b1c-7d3e-8f40-cba987654321".parse().unwrap(),
                subject_id: "0193f6a2-7b1c-7d3e-8f40-bbbbbbbbbbbb".parse().unwrap(),
                recipient: "0193f6a2-7b1c-7d3e-8f40-123456789abc".parse().unwrap(),
            },
            days_waiting: 3,
        });
        let claimed = ClaimedJob {
            id: JobId(1),
            kind: job.kind().to_owned(),
            payload: job.payload().unwrap(),
            attempt: 1,
        };
        assert_eq!(Job::from_claimed(&claimed).unwrap(), job);
    }

    #[test]
    fn malformed_payload_is_a_permanent_failure() {
        let claimed = ClaimedJob {
            id: JobId(1),
            kind: LOGIN_LINK_EMAIL.to_owned(),
            payload: serde_json::json!({ "user_id": "not-a-uuid" }),
            attempt: 1,
        };
        assert!(matches!(
            Job::from_claimed(&claimed),
            Err(JobError::Permanent(_))
        ));
    }

    #[test]
    fn unknown_kind_is_retried_for_a_newer_instance() {
        let claimed = ClaimedJob {
            id: JobId(1),
            kind: "nothing.known".to_owned(),
            payload: serde_json::json!({}),
            attempt: 1,
        };
        assert!(matches!(
            Job::from_claimed(&claimed),
            Err(JobError::Retryable(_))
        ));
    }

    #[test]
    fn poll_opened_job_round_trips_through_its_stored_form() {
        let job = Job::PollOpenedEmail(PollEmail {
            community_id: "0193f6a2-7b1c-7d3e-8f40-cba987654321".parse().unwrap(),
            poll_id: "0193f6a2-7b1c-7d3e-8f40-bbbbbbbbbbbb".parse().unwrap(),
            recipient: "0193f6a2-7b1c-7d3e-8f40-123456789abc".parse().unwrap(),
        });
        let claimed = ClaimedJob {
            id: JobId(1),
            kind: job.kind().to_owned(),
            payload: job.payload().unwrap(),
            attempt: 1,
        };
        assert_eq!(Job::from_claimed(&claimed).unwrap(), job);
    }
}
