//! The application's job runner: dispatches each job to its handler.

use std::sync::Arc;

use sqlx::PgPool;

use crate::auth::login_link::send_login_link;
use crate::household::email::send_co_member_invitation;
use crate::invitations::email::send_invitation;
use crate::jobs::job::Job;
use crate::jobs::{ClaimedJob, JobError, JobRunner};
use crate::links::Links;
use crate::lots::notify::send_tantiemes_changed;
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
}

impl<M: Mailer> AppJobRunner<M> {
    /// A runner sending email through `mailer`.
    pub fn new(db: PgPool, mailer: Arc<M>, links: Links) -> Self {
        Self { db, mailer, links }
    }
}

impl<M: Mailer> JobRunner for AppJobRunner<M> {
    async fn run(&self, job: ClaimedJob) -> Result<(), JobError> {
        match Job::from_claimed(&job)? {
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
        }
    }
}
