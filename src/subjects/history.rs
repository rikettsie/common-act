//! A subject's history (`subject_events`): append-only, identifiers and
//! values only, shown on the subject page from 0024.

use serde_json::Value;
use sqlx::PgConnection;

use crate::domain::ids::{CommunityId, MembershipId, SubjectId};

/// A change in a subject's life. The database checks the stored names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(strum::EnumIter))]
pub(crate) enum SubjectEvent {
    /// Proposed by a member.
    Created,
    /// Its author corrected it: `{fields}`.
    Edited,
    /// Validated by a CS member: now open.
    Validated,
    /// Withdrawn by its author while pending.
    Withdrawn,
    /// A CS member hid a comment: `{comment_id, reason}`.
    CommentHidden,
    /// A CS member recorded a decision taken outside the application
    /// (0053): `{source, decided_on, outcome}`.
    DecidedOutside,
    /// A CS member recorded when such a decision was carried out:
    /// `{done_on}`.
    DoneOutside,
    /// A CS member named a contact as involved (0056): `{contact_id, name}`.
    ContactAttached,
    /// A CS member removed a contact from those involved: `{contact_id, name}`.
    ContactDetached,
    /// A CS member recorded the Syndic's answer: `{comment_id, received_on}`.
    SyndicResponseRecorded,
    /// Someone was let into a private subject: `{membership_id}`.
    ParticipantAdded,
    /// A tag was put on it: `{tag_id}`.
    TagAdded,
    /// A tag was taken off it: `{tag_id}`.
    TagRemoved,
    /// A poll was opened: `{poll_id, last_day}`.
    PollOpened,
    /// A poll's text or anonymity changed: `{poll_id, fields}`.
    PollQuestionEdited,
    /// A poll's last day changed: `{poll_id, old, new}`.
    PollDeadlineChanged,
    /// A CS member decided on a motion: `{motion_id, kind, approve, reason}`.
    CsMotionVote,
    /// A CS member proposed a motion: `{motion_id, kind, reason}`.
    CsMotionOpened,
    /// Its author or a CS member closed it: `{note}`.
    Closed,
    /// Its author or a CS member reopened it.
    Reopened,
    /// A CS member handed it to the Syndic: `{request}`; for a handoff
    /// made outside the application, also `{outside, on}`.
    HandedToSyndic,
    /// A CS member recorded, with its date, that the Syndic took a handoff
    /// made outside the application into account: `{recorded_by_cs,
    /// outside, on}`. (The Syndic's own steps are recorded in `advance`.)
    SyndicAcknowledged,
    /// The same, for the work reported done.
    SyndicDone,
    /// Its author or a CS member showed it to the Syndic: `{message}`.
    MadeVisibleToSyndic,
    /// Its author or a CS member enabled the read-only link.
    PermalinkEnabled,
    /// Its author or a CS member revoked the read-only link.
    PermalinkRevoked,
}

impl SubjectEvent {
    fn kind(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Edited => "edited",
            Self::Validated => "validated",
            Self::Withdrawn => "withdrawn",
            Self::CommentHidden => "comment_hidden",
            Self::DecidedOutside => "decided_outside",
            Self::DoneOutside => "done_outside",
            Self::ContactAttached => "contact_attached",
            Self::ContactDetached => "contact_detached",
            Self::SyndicResponseRecorded => "syndic_response_recorded",
            Self::ParticipantAdded => "participant_added",
            Self::TagAdded => "tag_added",
            Self::TagRemoved => "tag_removed",
            Self::PollOpened => "poll_opened",
            Self::PollQuestionEdited => "poll_question_edited",
            Self::PollDeadlineChanged => "poll_deadline_changed",
            Self::CsMotionVote => "cs_motion_vote",
            Self::CsMotionOpened => "cs_motion_opened",
            Self::Closed => "closed",
            Self::Reopened => "reopened",
            Self::HandedToSyndic => "handed_to_syndic",
            Self::SyndicAcknowledged => "syndic_acknowledged",
            Self::SyndicDone => "syndic_done",
            Self::MadeVisibleToSyndic => "made_visible_to_syndic",
            Self::PermalinkEnabled => "permalink_enabled",
            Self::PermalinkRevoked => "permalink_revoked",
        }
    }
}

/// Records `event` on `subject`, done by the member `actor`.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn record_subject_event(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    actor: MembershipId,
    event: SubjectEvent,
    data: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into subject_events (community_id, subject_id, actor_kind, actor_membership_id, kind, data)
         values ($1, $2, 'member', $3, $4, $5)",
        community as CommunityId,
        subject as SubjectId,
        actor as MembershipId,
        event.kind(),
        data
    )
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;
    use strum::IntoEnumIterator;

    #[sqlx::test]
    async fn every_event_kind_is_accepted_by_the_database(db: PgPool) {
        let definition: String = sqlx::query_scalar(
            "select pg_get_constraintdef(oid) from pg_constraint where conname = 'subject_events_kind'",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        for event in SubjectEvent::iter() {
            assert!(
                definition.contains(&format!("'{}'", event.kind())),
                "{event:?} is missing from subject_events_kind"
            );
        }
    }
}
