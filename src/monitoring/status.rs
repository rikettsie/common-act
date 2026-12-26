//! `admin status`: the job queue, recent dead jobs, the last sweep and the
//! last backup, for the operator on the server.

use std::fmt;

use sqlx::PgPool;
use time::OffsetDateTime;

use super::redact;

/// Jobs of one kind that died in the last seven days.
#[derive(Debug, Clone)]
struct DeadJobs {
    kind: String,
    count: i64,
    last_on: String,
    last_error: Option<String>,
}

/// The state of the platform, as `admin status` prints it.
#[derive(Debug, Clone)]
pub struct Status {
    jobs: Vec<(String, i64)>,
    oldest_ready_minutes: Option<i64>,
    dead: Vec<DeadJobs>,
    sweep_minutes_ago: Option<i64>,
    last_backup: Option<(String, i64)>,
    paused: Vec<String>,
}

/// The state of the platform at `now`.
///
/// # Errors
///
/// Returns the database error.
pub async fn status(db: &PgPool, now: OffsetDateTime) -> Result<Status, sqlx::Error> {
    let jobs = sqlx::query!(
        r#"select s::text as "status!", count(j.id) as "count!"
           from unnest(enum_range(null::job_status)) s
           left join jobs j on j.status = s
           group by s order by s"#
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|row| (row.status, row.count))
    .collect();
    let oldest_ready_minutes = sqlx::query_scalar!(
        r#"select floor(extract(epoch from $1::timestamptz - min(run_at)) / 60)::bigint
           from jobs where status = 'pending' and run_at <= $1::timestamptz"#,
        now
    )
    .fetch_one(db)
    .await?;
    let dead = sqlx::query!(
        r#"select kind, count(*) as "count!",
                  to_char(max(finished_at) at time zone 'UTC', 'YYYY-MM-DD HH24:MI') as "last_on!",
                  (array_agg(last_error order by finished_at desc))[1] as last_error
           from jobs
           where status = 'dead' and finished_at > $1::timestamptz - interval '7 days'
           group by kind order by kind"#,
        now
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|row| DeadJobs {
        kind: row.kind,
        count: row.count,
        last_on: row.last_on,
        last_error: row.last_error.as_deref().map(redact),
    })
    .collect();
    let beats = sqlx::query!(
        r#"select name, beat_at,
                  to_char(beat_at at time zone 'UTC', 'YYYY-MM-DD HH24:MI') as "on!",
                  floor(extract(epoch from $1::timestamptz - beat_at) / 60)::bigint as "minutes!"
           from ops_heartbeats"#,
        now
    )
    .fetch_all(db)
    .await?;
    let paused = sqlx::query_scalar!(
        "select subdomain from communities where suspended_at is not null order by subdomain"
    )
    .fetch_all(db)
    .await?;
    let beat = |name: &str| beats.iter().find(|beat| beat.name == name);
    Ok(Status {
        jobs,
        oldest_ready_minutes,
        dead,
        sweep_minutes_ago: beat("sweep").map(|beat| beat.minutes),
        last_backup: beat("backup").map(|beat| (beat.on.clone(), beat.minutes / 60)),
        paused,
    })
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let jobs: Vec<String> = self
            .jobs
            .iter()
            .map(|(status, count)| format!("{status}: {count}"))
            .collect();
        writeln!(f, "jobs: {}", jobs.join(", "))?;
        match self.oldest_ready_minutes {
            Some(minutes) => writeln!(f, "oldest ready job: waiting for {minutes} min")?,
            None => writeln!(f, "oldest ready job: none")?,
        }
        if self.dead.is_empty() {
            writeln!(f, "dead jobs in the last 7 days: none")?;
        } else {
            writeln!(f, "dead jobs in the last 7 days:")?;
            for dead in &self.dead {
                write!(
                    f,
                    "  {}: {}, last on {} UTC",
                    dead.kind, dead.count, dead.last_on
                )?;
                if let Some(error) = &dead.last_error {
                    write!(f, " ({error})")?;
                }
                writeln!(f)?;
            }
        }
        match self.sweep_minutes_ago {
            Some(minutes) => writeln!(f, "last sweep: {minutes} min ago")?,
            None => writeln!(f, "last sweep: never")?,
        }
        match &self.last_backup {
            Some((on, hours)) => writeln!(f, "last backup: {on} UTC ({hours} h ago)")?,
            None => writeln!(f, "last backup: never")?,
        }
        if self.paused.is_empty() {
            write!(f, "paused communities: none")
        } else {
            write!(f, "paused communities: {}", self.paused.join(", "))
        }
    }
}
