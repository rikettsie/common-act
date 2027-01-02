//! The application's job kinds. Each kind has a typed payload holding
//! identifiers only (never personal data: see `tech.md`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgExecutor;

use crate::domain::ids::{CommunityId, MembershipId, PollId, SubjectId, UserId};
use crate::history::CommunityEventId;
use crate::jobs::{ClaimedJob, JobError, JobId, enqueue};
pub use crate::subjects::digest::DigestEmail;

/// Declares every job in one place: its variant, its payload and the name
/// stored in `jobs.kind`, from which the enum and its conversions follow.
/// The names must never change: jobs still queued are read back by them.
macro_rules! jobs {
    ($( $(#[$doc:meta])* $variant:ident($payload:ty) = $kind:expr, )*) => {
        /// A job the application knows how to run.
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum Job {
            $( $(#[$doc])* $variant($payload), )*
        }

        impl Job {
            /// Every name stored in `jobs.kind`, in declaration order.
            #[cfg(test)]
            const KINDS: &'static [&'static str] = &[$( $kind, )*];

            /// The value stored in `jobs.kind`.
            pub fn kind(&self) -> &'static str {
                match self {
                    $( Self::$variant(_) => $kind, )*
                }
            }

            fn payload(&self) -> Result<Value, serde_json::Error> {
                match self {
                    $( Self::$variant(payload) => serde_json::to_value(payload), )*
                }
            }

            /// Reads a claimed job back into a [`Job`].
            ///
            /// # Errors
            ///
            /// Returns [`JobError::Permanent`] for a malformed payload: retrying
            /// would never help. Returns [`JobError::Retryable`] for an unknown
            /// kind: a newer instance of the application, running alongside
            /// during a deployment, may know it.
            pub fn from_claimed(job: &ClaimedJob) -> Result<Self, JobError> {
                let malformed =
                    |_| JobError::Permanent(format!("malformed payload for {}", job.kind));
                $(
                    if job.kind == $kind {
                        return serde_json::from_value(job.payload.clone())
                            .map(Self::$variant)
                            .map_err(malformed);
                    }
                )*
                Err(JobError::Retryable(format!("unknown job kind {:?}", job.kind)))
            }
        }
    };
}

jobs! {
    /// Send email 03: a login link for one person in one community.
    LoginLinkEmail(LoginLinkEmail) = "email.login_link",
    /// Send email 14: the daily comment digest, to one member.
    CommentDigestEmail(DigestEmail) = "email.comment_digest",
    /// Send email 16: a lot's tantièmes were corrected.
    TantiemesChangedEmail(TantiemesChangedEmail) = "email.tantiemes_changed",
    /// Send email 01: an owner's invitation, or its single reminder.
    InvitationEmail(InvitationEmail) = "email.invitation",
    /// Send email 02: an owner invites a co-member.
    CoMemberInvitationEmail(CoMemberInvitationEmail) = CO_MEMBER_INVITATION_EMAIL,
    /// Send email 04: a new subject waits for the CS.
    SubjectPendingEmail(SubjectEmail) = "email.subject_pending",
    /// Send email 05: a subject was opened.
    SubjectOpenedEmail(SubjectEmail) = "email.subject_opened",
    /// Send email 17: the CS abandoned a subject, to its author.
    SubjectAbandonedEmail(SubjectEmail) = "email.subject_abandoned",
    /// Send email 12: a decision handed over, to one Syndic contact.
    HandoffEmail(SubjectEmail) = "email.handoff",
    /// Send email 15: a subject shown to the Syndic, to one contact.
    SubjectShownToSyndicEmail(ShownToSyndicEmail) = "email.subject_shown_to_syndic",
    /// Send email 13: the Syndic acknowledged, to the author or a CS member.
    SyndicAcknowledgedEmail(SubjectEmail) = "email.syndic_acknowledged",
    /// Send email 13: the Syndic reported it done, to one member.
    SyndicDoneEmail(SubjectEmail) = "email.syndic_done",
    /// Send email 09: a subject still waits for the CS.
    SubjectReminderEmail(SubjectReminderEmail) = "email.subject_reminder",
    /// Send email 06: a poll opened, to one member of a household called.
    PollOpenedEmail(PollEmail) = "email.poll_opened",
    /// Send email 07: two days left, to one member of a household that has
    /// not voted.
    PollReminderEmail(PollEmail) = "email.poll_reminder",
    /// Send email 08: a poll closed, to one CS member, who certifies it.
    PollClosedEmail(PollEmail) = "email.poll_closed",
    /// Send email 09 (certification): to one CS member who has not decided.
    CertificationReminderEmail(PollEmail) = "email.certification_reminder",
    /// Send email 10: the CS certified a result, to one member.
    PollCertifiedEmail(PollEmail) = "email.poll_certified",
    /// Send email 11: the CS refused to certify a result, to one member.
    PollNotCertifiedEmail(PollEmail) = "email.poll_not_certified",
    /// A feedback message, to the operator (0045).
    FeedbackEmail(FeedbackEmail) = "email.feedback",
    /// Send email 18: the CS replaced a signed-up owner's address, to the
    /// former one (0052).
    AddressReplacedEmail(AddressReplacedEmail) = "email.address_replaced",
}

impl Job {
    /// The community whose pause stops this job, if any. A login link is
    /// still sent, so that a paused community can be read; a feedback
    /// message goes to the platform.
    pub fn paused_with_community(&self) -> Option<CommunityId> {
        match self {
            Self::LoginLinkEmail(_) | Self::FeedbackEmail(_) => None,
            Self::CommentDigestEmail(payload) => Some(payload.community_id),
            Self::TantiemesChangedEmail(payload) => Some(payload.community_id),
            Self::AddressReplacedEmail(payload) => Some(payload.community_id),
            Self::InvitationEmail(payload) => Some(payload.community_id),
            Self::CoMemberInvitationEmail(payload) => Some(payload.community_id),
            Self::SubjectShownToSyndicEmail(payload) => Some(payload.community_id),
            Self::SubjectPendingEmail(payload)
            | Self::SubjectOpenedEmail(payload)
            | Self::SubjectAbandonedEmail(payload)
            | Self::HandoffEmail(payload)
            | Self::SyndicAcknowledgedEmail(payload)
            | Self::SyndicDoneEmail(payload) => Some(payload.community_id),
            Self::SubjectReminderEmail(payload) => Some(payload.subject.community_id),
            Self::PollOpenedEmail(payload)
            | Self::PollReminderEmail(payload)
            | Self::PollClosedEmail(payload)
            | Self::CertificationReminderEmail(payload)
            | Self::PollCertifiedEmail(payload)
            | Self::PollNotCertifiedEmail(payload) => Some(payload.community_id),
        }
    }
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

/// Payload of [`Job::SubjectShownToSyndicEmail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownToSyndicEmail {
    /// The community concerned.
    pub community_id: CommunityId,
    /// The subject shown.
    pub subject_id: SubjectId,
    /// The Syndic contact who receives this email.
    pub recipient: MembershipId,
    /// Whether this email carries the CS members in copy: one email of a
    /// showing does, so that they get a single copy. Jobs queued before
    /// this field existed carry none.
    #[serde(default)]
    pub copy_cs: bool,
}

/// Payload of [`Job::AddressReplacedEmail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressReplacedEmail {
    /// The community concerned.
    pub community_id: CommunityId,
    /// The owner, now on another account.
    pub membership_id: MembershipId,
    /// The account of the former address, which receives the email.
    pub former_user: UserId,
}

/// Payload of [`Job::FeedbackEmail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackEmail {
    /// The message, in `feedback_messages`.
    pub feedback_id: uuid::Uuid,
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

/// The `jobs.kind` of [`Job::CoMemberInvitationEmail`], also used to count
/// an owner's recent invitations.
pub(crate) const CO_MEMBER_INVITATION_EMAIL: &str = "email.co_member_invitation";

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
            kind: "email.login_link".to_owned(),
            payload: serde_json::json!({ "user_id": "not-a-uuid" }),
            attempt: 1,
        };
        assert!(matches!(
            Job::from_claimed(&claimed),
            Err(JobError::Permanent(_))
        ));
    }

    #[test]
    fn no_two_jobs_share_a_kind() {
        let mut kinds = Job::KINDS.to_vec();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(kinds.len(), Job::KINDS.len());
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
