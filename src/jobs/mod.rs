//! Background jobs: a queue stored in PostgreSQL (`jobs` table), processed by
//! tokio workers inside the server, plus a sweeper for time-based work.
//!
//! Jobs run **at least once**: a worker claims a job, runs it outside any
//! transaction, then records the outcome. A crash in between makes the job
//! run again, so handlers must tolerate being replayed.

pub mod job;
pub mod runner;
pub mod sweeper;
pub mod worker;

use std::future::Future;

use serde_json::Value;
use sqlx::PgExecutor;

/// Identifies a row of `jobs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[sqlx(transparent)]
pub struct JobId(i64);

impl std::fmt::Display for JobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A job claimed by a worker, ready to run.
#[derive(Debug, Clone)]
pub struct ClaimedJob {
    /// The job's identifier.
    pub id: JobId,
    /// What to do, e.g. `email.send`.
    pub kind: String,
    /// Identifiers the handler needs; never personal data.
    pub payload: Value,
    /// This attempt's number, starting at 1.
    pub attempt: i32,
}

/// Why a job failed. Messages are short and written by our code: they are
/// stored in `jobs.last_error`, so they must never contain personal data.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JobError {
    /// Worth trying again later (e.g. the mail server is unreachable).
    #[error("{0}")]
    Retryable(String),
    /// Will never succeed (e.g. an unknown job kind): the job is abandoned.
    #[error("{0}")]
    Permanent(String),
}

/// Runs jobs. The application has one runner; tests use fakes.
pub trait JobRunner: Send + Sync + 'static {
    /// Runs `job`. Called at least once per job, possibly more.
    fn run(&self, job: ClaimedJob) -> impl Future<Output = Result<(), JobError>> + Send;
}

/// Adds a job to the queue. Pass the transaction of the change that causes
/// the job, so the job exists only if that change is committed.
///
/// With a `dedup_key` already used by another job, nothing is added and
/// `None` is returned: replaying the caller never duplicates the job.
///
/// # Errors
///
/// Returns the database error, e.g. for a malformed `kind`.
pub async fn enqueue<'c>(
    executor: impl PgExecutor<'c>,
    kind: &str,
    payload: &Value,
    dedup_key: Option<&str>,
) -> Result<Option<JobId>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"insert into jobs (kind, payload, dedup_key) values ($1, $2, $3)
           on conflict (dedup_key) do nothing
           returning id as "id: JobId""#,
        kind,
        payload,
        dedup_key
    )
    .fetch_optional(executor)
    .await
}
