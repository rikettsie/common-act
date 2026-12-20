//! The application's job runner: dispatches each job to its handler.

use std::sync::Arc;

use sqlx::PgPool;

use crate::auth::login_link::send_login_link;
use crate::jobs::job::Job;
use crate::jobs::{ClaimedJob, JobError, JobRunner};
use crate::links::Links;
use crate::mail::Mailer;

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
        }
    }
}
