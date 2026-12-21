//! The job queue: transactional enqueue, retries, abandonment, timeouts,
//! concurrency, sweeper and clean shutdown, against a real database.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common_act::domain::enums::JobStatus;
use common_act::jobs::sweeper::{SWEEPER_LOCK_KEY, SweepOutcome, SweepReport, sweep_once};
use common_act::jobs::worker::{WorkerSettings, process_next, run_worker};
use common_act::jobs::{ClaimedJob, JobError, JobId, JobRunner, enqueue};
use serde_json::json;
use sqlx::PgPool;
use tokio_util::sync::CancellationToken;

/// Records every job it runs; its behaviour depends on the job's kind.
#[derive(Default)]
struct FakeRunner {
    executed: Mutex<Vec<JobId>>,
}

impl FakeRunner {
    fn executed(&self) -> Vec<JobId> {
        self.executed.lock().unwrap().clone()
    }
}

impl JobRunner for FakeRunner {
    async fn run(&self, job: ClaimedJob) -> Result<(), JobError> {
        self.executed.lock().unwrap().push(job.id);
        match job.kind.as_str() {
            "test.ok" => Ok(()),
            "test.retry" => Err(JobError::Retryable("temporary failure".to_owned())),
            "test.permanent" => Err(JobError::Permanent("will never work".to_owned())),
            "test.slow" => {
                tokio::time::sleep(Duration::from_millis(300)).await;
                Ok(())
            }
            "test.panic" => panic!("handler bug"),
            other => Err(JobError::Permanent(format!("unexpected kind {other}"))),
        }
    }
}

const FAST: WorkerSettings = WorkerSettings {
    poll_interval: Duration::from_millis(10),
    job_timeout: Duration::from_secs(5),
};

async fn add(db: &PgPool, kind: &str) -> JobId {
    enqueue(db, kind, &json!({}), None).await.unwrap().unwrap()
}

async fn process(db: &PgPool, runner: &Arc<FakeRunner>) -> bool {
    process_next(db, runner, "test-worker", &FAST)
        .await
        .unwrap()
}

struct Row {
    status: JobStatus,
    attempts: i32,
    last_error: Option<String>,
    seconds_until_run: f64,
}

async fn row(db: &PgPool, id: JobId) -> Row {
    let (status, attempts, last_error, seconds_until_run): (JobStatus, i32, Option<String>, f64) =
        sqlx::query_as(
            "select status, attempts, last_error,
                    extract(epoch from run_at - now())::float8
             from jobs where id = $1",
        )
        .bind(id)
        .fetch_one(db)
        .await
        .unwrap();
    Row {
        status,
        attempts,
        last_error,
        seconds_until_run,
    }
}

#[sqlx::test]
async fn job_from_a_rolled_back_transaction_never_runs(db: PgPool) {
    let mut tx = db.begin().await.unwrap();
    enqueue(&mut *tx, "test.ok", &json!({}), None)
        .await
        .unwrap();
    tx.rollback().await.unwrap();

    let runner = Arc::new(FakeRunner::default());
    assert!(!process(&db, &runner).await);
    assert!(runner.executed().is_empty());
}

#[sqlx::test]
async fn committed_job_runs_once_and_is_done(db: PgPool) {
    let id = add(&db, "test.ok").await;
    let runner = Arc::new(FakeRunner::default());

    assert!(process(&db, &runner).await);
    assert!(!process(&db, &runner).await);
    assert_eq!(runner.executed(), vec![id]);
    assert_eq!(row(&db, id).await.status, JobStatus::Done);
}

#[sqlx::test]
async fn same_dedup_key_enqueues_only_once(db: PgPool) {
    let first = enqueue(&db, "test.ok", &json!({}), Some("poll:1:reminder"))
        .await
        .unwrap();
    let second = enqueue(&db, "test.ok", &json!({}), Some("poll:1:reminder"))
        .await
        .unwrap();
    assert!(first.is_some());
    assert_eq!(second, None);
}

#[sqlx::test]
async fn retryable_failure_is_tried_again_thirty_seconds_later(db: PgPool) {
    let id = add(&db, "test.retry").await;
    let runner = Arc::new(FakeRunner::default());

    process(&db, &runner).await;
    let job = row(&db, id).await;
    assert_eq!(job.status, JobStatus::Pending);
    assert_eq!(job.attempts, 1);
    assert_eq!(job.last_error.as_deref(), Some("temporary failure"));
    assert!(
        (25.0..=35.0).contains(&job.seconds_until_run),
        "{}",
        job.seconds_until_run
    );
    assert!(!process(&db, &runner).await, "not due yet");
}

#[sqlx::test]
async fn permanent_failure_is_abandoned_at_once(db: PgPool) {
    let id = add(&db, "test.permanent").await;
    process(&db, &Arc::new(FakeRunner::default())).await;
    let job = row(&db, id).await;
    assert_eq!(job.status, JobStatus::Dead);
    assert_eq!(job.attempts, 1);
}

#[sqlx::test]
async fn job_is_abandoned_after_its_last_attempt(db: PgPool) {
    let id = add(&db, "test.retry").await;
    sqlx::query("update jobs set max_attempts = 2 where id = $1")
        .bind(id)
        .execute(&db)
        .await
        .unwrap();
    let runner = Arc::new(FakeRunner::default());

    process(&db, &runner).await;
    sqlx::query("update jobs set run_at = now() where id = $1")
        .bind(id)
        .execute(&db)
        .await
        .unwrap();
    process(&db, &runner).await;

    let job = row(&db, id).await;
    assert_eq!(job.status, JobStatus::Dead);
    assert_eq!(job.attempts, 2);
}

#[sqlx::test]
async fn job_exceeding_its_time_limit_counts_as_a_failure(db: PgPool) {
    let id = add(&db, "test.slow").await;
    let settings = WorkerSettings {
        job_timeout: Duration::from_millis(50),
        ..FAST
    };
    process_next(
        &db,
        &Arc::new(FakeRunner::default()),
        "test-worker",
        &settings,
    )
    .await
    .unwrap();
    let job = row(&db, id).await;
    assert_eq!(job.status, JobStatus::Pending);
    assert!(job.last_error.unwrap().contains("timed out"));
}

#[sqlx::test]
async fn panicking_job_counts_as_a_failure(db: PgPool) {
    let id = add(&db, "test.panic").await;
    process(&db, &Arc::new(FakeRunner::default())).await;
    let job = row(&db, id).await;
    assert_eq!(job.status, JobStatus::Pending);
    assert_eq!(job.last_error.as_deref(), Some("the job panicked"));
}

#[sqlx::test]
async fn two_workers_never_run_the_same_job(db: PgPool) {
    for _ in 0..40 {
        add(&db, "test.ok").await;
    }
    let runner = Arc::new(FakeRunner::default());
    let drain = |name: &'static str| {
        let (db, runner) = (db.clone(), Arc::clone(&runner));
        tokio::spawn(async move { while process_next(&db, &runner, name, &FAST).await.unwrap() {} })
    };
    let (a, b) = (drain("worker-a"), drain("worker-b"));
    a.await.unwrap();
    b.await.unwrap();

    let mut executed = runner.executed();
    assert_eq!(executed.len(), 40);
    executed.sort_by_key(|id| id.to_string());
    executed.dedup();
    assert_eq!(executed.len(), 40, "a job ran twice");
}

async fn stuck_job(db: &PgPool, attempts: i32, claimed_minutes_ago: i32) -> JobId {
    let id = add(db, "test.ok").await;
    sqlx::query(
        "update jobs set status = 'running', attempts = $2, locked_by = 'dead-worker',
             locked_at = now() - $3::int * interval '1 minute'
         where id = $1",
    )
    .bind(id)
    .bind(attempts)
    .bind(claimed_minutes_ago)
    .execute(db)
    .await
    .unwrap();
    id
}

#[sqlx::test]
async fn stuck_job_is_put_back_in_the_queue(db: PgPool) {
    let id = stuck_job(&db, 1, 11).await;
    let outcome = sweep_once(&db).await.unwrap();
    assert_eq!(
        outcome,
        SweepOutcome::Swept(SweepReport {
            recovered: 1,
            ..SweepReport::default()
        })
    );
    assert_eq!(row(&db, id).await.status, JobStatus::Pending);
}

#[sqlx::test]
async fn stuck_job_without_attempts_left_is_abandoned(db: PgPool) {
    let id = stuck_job(&db, 8, 11).await;
    sweep_once(&db).await.unwrap();
    assert_eq!(row(&db, id).await.status, JobStatus::Dead);
}

#[sqlx::test]
async fn recently_claimed_job_is_left_alone(db: PgPool) {
    let id = stuck_job(&db, 1, 5).await;
    sweep_once(&db).await.unwrap();
    assert_eq!(row(&db, id).await.status, JobStatus::Running);
}

#[sqlx::test]
async fn old_finished_jobs_are_purged(db: PgPool) {
    let insert = |status: &'static str, days_ago: i32| {
        sqlx::query_scalar::<_, JobId>(
            "insert into jobs (kind, payload, status, attempts, finished_at)
             values ('test.ok', '{}', $1::job_status, 1, now() - $2::int * interval '1 day')
             returning id",
        )
        .bind(status)
        .bind(days_ago)
        .fetch_one(&db)
    };
    insert("done", 31).await.unwrap();
    let recent_done = insert("done", 29).await.unwrap();
    insert("dead", 91).await.unwrap();
    let recent_dead = insert("dead", 89).await.unwrap();

    sweep_once(&db).await.unwrap();

    let mut remaining: Vec<JobId> = sqlx::query_scalar("select id from jobs order by id")
        .fetch_all(&db)
        .await
        .unwrap();
    remaining.sort_by_key(|id| id.to_string());
    let mut expected = vec![recent_done, recent_dead];
    expected.sort_by_key(|id| id.to_string());
    assert_eq!(remaining, expected);
}

#[sqlx::test]
async fn sweep_is_skipped_while_another_instance_sweeps(db: PgPool) {
    let mut other_instance = db.begin().await.unwrap();
    sqlx::query("select pg_advisory_xact_lock($1)")
        .bind(SWEEPER_LOCK_KEY)
        .execute(&mut *other_instance)
        .await
        .unwrap();

    assert_eq!(sweep_once(&db).await.unwrap(), SweepOutcome::Skipped);
    other_instance.rollback().await.unwrap();
    assert!(matches!(
        sweep_once(&db).await.unwrap(),
        SweepOutcome::Swept(_)
    ));
}

#[sqlx::test]
async fn worker_finishes_the_job_in_progress_on_shutdown(db: PgPool) {
    let id = add(&db, "test.slow").await;
    let shutdown = CancellationToken::new();
    let worker = tokio::spawn(run_worker(
        db.clone(),
        Arc::new(FakeRunner::default()),
        "test-worker".to_owned(),
        FAST,
        shutdown.clone(),
    ));
    while row(&db, id).await.status != JobStatus::Running {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .expect("worker did not stop")
        .unwrap();
    assert_eq!(row(&db, id).await.status, JobStatus::Done);
}

#[sqlx::test]
async fn a_kind_unknown_to_this_version_is_left_for_a_newer_one(db: PgPool) {
    use common_act::config::Config;
    use common_act::jobs::runner::AppJobRunner;
    use common_act::links::Links;
    use common_act::mail::fake::FakeMailer;

    // As during a deployment: a newer instance queued a kind this one does
    // not know yet. The job must come back later, not die.
    let id = add(&db, "email.from_a_newer_version").await;
    let config = Config::from_lookup(|name| match name {
        "DATABASE_URL" => Some("postgres://unused/none".to_owned()),
        _ => None,
    })
    .unwrap();
    let runner = Arc::new(AppJobRunner::new(
        db.clone(),
        Arc::new(FakeMailer::default()),
        Links::from_config(&config),
    ));
    process_next(&db, &runner, "old-instance", &WorkerSettings::default())
        .await
        .unwrap();
    let job = row(&db, id).await;
    assert_eq!(job.status, JobStatus::Pending);
    assert_eq!(job.attempts, 1);
    assert!(job.seconds_until_run > 0.0, "retried later");
}
