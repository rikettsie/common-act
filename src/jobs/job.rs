//! The application's job kinds. Each kind has a typed payload holding
//! identifiers only (never personal data: see `tech.md`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgExecutor;

use crate::domain::ids::{CommunityId, UserId};
use crate::jobs::{ClaimedJob, JobError, JobId, enqueue};

/// A job the application knows how to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// Send email 03: a login link for one person in one community.
    LoginLinkEmail(LoginLinkEmail),
}

/// Payload of [`Job::LoginLinkEmail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginLinkEmail {
    /// Who asked to sign in.
    pub user_id: UserId,
    /// Where they want to sign in.
    pub community_id: CommunityId,
}

const LOGIN_LINK_EMAIL: &str = "email.login_link";

impl Job {
    /// The value stored in `jobs.kind`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::LoginLinkEmail(_) => LOGIN_LINK_EMAIL,
        }
    }

    fn payload(&self) -> Result<Value, serde_json::Error> {
        match self {
            Self::LoginLinkEmail(payload) => serde_json::to_value(payload),
        }
    }

    /// Reads a claimed job back into a [`Job`].
    ///
    /// # Errors
    ///
    /// Returns [`JobError::Permanent`] for an unknown kind or a malformed
    /// payload: retrying would never help.
    pub fn from_claimed(job: &ClaimedJob) -> Result<Self, JobError> {
        let malformed = |_| JobError::Permanent(format!("malformed payload for {}", job.kind));
        match job.kind.as_str() {
            LOGIN_LINK_EMAIL => serde_json::from_value(job.payload.clone())
                .map(Self::LoginLinkEmail)
                .map_err(malformed),
            other => Err(JobError::Permanent(format!("unknown job kind {other:?}"))),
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
    fn unknown_kind_is_a_permanent_failure() {
        let claimed = ClaimedJob {
            id: JobId(1),
            kind: "nothing.known".to_owned(),
            payload: serde_json::json!({}),
            attempt: 1,
        };
        assert!(matches!(
            Job::from_claimed(&claimed),
            Err(JobError::Permanent(_))
        ));
    }
}
