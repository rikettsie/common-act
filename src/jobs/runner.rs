//! The application's job runner: dispatches each job to its handler.

use std::sync::Arc;

use sqlx::PgPool;

use lettre::message::Mailbox;

use crate::auth::login_link::send_login_link;
use crate::feedback::send_feedback;
use crate::household::email::send_co_member_invitation;
use crate::invitations::email::send_invitation;
use crate::jobs::job::Job;
use crate::jobs::{ClaimedJob, JobError, JobRunner};
use crate::links::Links;
use crate::lots::notify::send_tantiemes_changed;
use crate::lots::owner_details::send_address_replaced;
use crate::mail::Mailer;
use crate::polls::notify::{send_poll_closed, send_poll_opened, send_poll_reminder};
use crate::polls::results::{
    send_certification_reminder, send_poll_certified, send_poll_not_certified,
};
use crate::subjects::digest::send_digest;
use crate::subjects::notify::{
    send_subject_abandoned, send_subject_opened, send_subject_pending, send_subject_reminder,
};
use crate::subjects::syndic_notify::{
    send_handoff, send_shown_to_syndic, send_syndic_acknowledged, send_syndic_done,
};

/// Runs the application's jobs, with what their handlers need.
pub struct AppJobRunner<M: Mailer> {
    db: PgPool,
    mailer: Arc<M>,
    links: Links,
    /// Who gets the feedback messages (0045), if anyone.
    feedback_to: Option<Mailbox>,
}

impl<M: Mailer> AppJobRunner<M> {
    /// A runner sending email through `mailer`.
    pub fn new(db: PgPool, mailer: Arc<M>, links: Links) -> Self {
        Self {
            db,
            mailer,
            links,
            feedback_to: None,
        }
    }

    /// The same runner, sending feedback messages to `feedback_to`.
    #[must_use]
    pub fn with_feedback_to(mut self, feedback_to: Option<Mailbox>) -> Self {
        self.feedback_to = feedback_to;
        self
    }
}

impl<M: Mailer> JobRunner for AppJobRunner<M> {
    async fn run(&self, job: ClaimedJob) -> Result<(), JobError> {
        let job = Job::from_claimed(&job)?;
        if let Some(community) = job.paused_with_community() {
            let paused = crate::admin::pause::is_paused(&self.db, community)
                .await
                .map_err(|_| JobError::Retryable("cannot read the community's pause".to_owned()))?;
            if paused {
                // Dropped, not kept: weeks-old reminders must not go out on resuming.
                tracing::info!(kind = job.kind(), "email dropped: the community is paused");
                return Ok(());
            }
        }
        match job {
            Job::LoginLinkEmail(payload) => {
                send_login_link(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::TantiemesChangedEmail(payload) => {
                send_tantiemes_changed(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::InvitationEmail(payload) => {
                send_invitation(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::CoMemberInvitationEmail(payload) => {
                send_co_member_invitation(&self.db, self.mailer.as_ref(), &self.links, payload)
                    .await
            }
            Job::CommentDigestEmail(payload) => {
                send_digest(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::SubjectPendingEmail(payload) => {
                send_subject_pending(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::SubjectOpenedEmail(payload) => {
                send_subject_opened(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::SubjectAbandonedEmail(payload) => {
                send_subject_abandoned(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::HandoffEmail(payload) => {
                send_handoff(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::SubjectShownToSyndicEmail(payload) => {
                send_shown_to_syndic(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::SyndicAcknowledgedEmail(payload) => {
                send_syndic_acknowledged(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::SyndicDoneEmail(payload) => {
                send_syndic_done(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::SubjectReminderEmail(payload) => {
                send_subject_reminder(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::PollOpenedEmail(payload) => {
                send_poll_opened(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::PollReminderEmail(payload) => {
                send_poll_reminder(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::PollClosedEmail(payload) => {
                send_poll_closed(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::CertificationReminderEmail(payload) => {
                send_certification_reminder(&self.db, self.mailer.as_ref(), &self.links, payload)
                    .await
            }
            Job::PollCertifiedEmail(payload) => {
                send_poll_certified(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::PollNotCertifiedEmail(payload) => {
                send_poll_not_certified(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::AddressReplacedEmail(payload) => {
                send_address_replaced(&self.db, self.mailer.as_ref(), &self.links, payload).await
            }
            Job::FeedbackEmail(payload) => {
                send_feedback(
                    &self.db,
                    self.mailer.as_ref(),
                    self.feedback_to.as_ref(),
                    payload,
                )
                .await
            }
        }
    }
}
