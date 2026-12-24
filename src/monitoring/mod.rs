//! Monitoring (0039): knowing when something goes wrong.
//!
//! - The sweeper and the nightly backup record a heartbeat.
//! - [`check`] lists what is wrong right now; `admin check` runs it for the
//!   server's heartbeat timer, which pings an external service only while
//!   all is well, so a stopped server, a stuck sweeper or failing emails
//!   (which would silence the alerts too) get reported from outside.
//! - [`send_alert_if_due`] emails the operator about dead, retrying or
//!   stalled jobs, grouped, at most once an hour.
//! - [`status`] sums it all up for `admin status`.

mod alerts;
mod status;

pub use alerts::{AlertChannel, send_alert_if_due};
pub use status::{Status, status};

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Minutes after which the sweeper, which runs every minute, is late.
const SWEEPER_LATE_AFTER_MINUTES: i64 = 5;
/// Attempts after which a job still pending is failing repeatedly.
const REPEATED_FAILURE_ATTEMPTS: i32 = 3;
/// Minutes after which a ready job nobody took means a stalled queue.
const STALLED_AFTER_MINUTES: i64 = 30;

/// What records a heartbeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Heartbeat {
    /// A sweep, every minute.
    Sweep,
    /// A successful backup, every night (recorded by `ops/backup.sh`).
    Backup,
}

impl Heartbeat {
    fn as_str(self) -> &'static str {
        match self {
            Self::Sweep => "sweep",
            Self::Backup => "backup",
        }
    }
}

/// Records that `heartbeat` happened at `at`.
///
/// # Errors
///
/// Returns the database error.
pub async fn record_heartbeat(
    conn: &mut PgConnection,
    heartbeat: Heartbeat,
    at: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into ops_heartbeats (name, beat_at) values ($1, $2)
         on conflict (name) do update set beat_at = excluded.beat_at",
        heartbeat.as_str(),
        at
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Whether backups run: one succeeded in the last eight days. Backups are
/// optional (`ops/backup.sh` does nothing without a bucket), and the
/// privacy notice mentions them only when they run.
///
/// # Errors
///
/// Returns the database error.
pub async fn backups_running(db: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select exists (select 1 from ops_heartbeats
                          where name = 'backup' and beat_at > now() - interval '8 days')
           as "running!""#
    )
    .fetch_one(db)
    .await
}

/// Something wrong right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Problem {
    /// The sweeper has not run for five minutes, or never.
    SweeperLate,
    /// Jobs died in the last hour: emails are likely failing.
    JobsDying {
        /// How many.
        count: i64,
    },
    /// Jobs still pending after three attempts or more.
    JobsRetrying {
        /// How many.
        count: i64,
    },
    /// The oldest ready job has waited this long, untaken.
    QueueStalled {
        /// For how many minutes.
        minutes: i64,
    },
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SweeperLate => write!(
                f,
                "the sweeper has not run for {SWEEPER_LATE_AFTER_MINUTES} minutes"
            ),
            Self::JobsDying { count } => write!(f, "{count} jobs died in the last hour"),
            Self::JobsRetrying { count } => write!(
                f,
                "{count} jobs pending after {REPEATED_FAILURE_ATTEMPTS} attempts or more"
            ),
            Self::QueueStalled { minutes } => {
                write!(f, "the oldest ready job has waited {minutes} minutes")
            }
        }
    }
}

/// What is wrong at `now`, if anything: the sweeper is late, or jobs die,
/// keep failing or wait untaken.
///
/// # Errors
///
/// Returns the database error.
pub async fn check(db: &PgPool, now: OffsetDateTime) -> Result<Vec<Problem>, sqlx::Error> {
    let row = sqlx::query!(
        r#"select
             coalesce((select beat_at from ops_heartbeats where name = 'sweep')
                      < $1::timestamptz - make_interval(mins => $2), true) as "sweeper_late!",
             (select count(*) from jobs
              where status = 'dead' and finished_at > $1::timestamptz - interval '1 hour') as "dying!",
             (select count(*) from jobs
              where status = 'pending' and attempts >= $3) as "retrying!",
             (select floor(extract(epoch from $1::timestamptz - min(run_at)) / 60)::bigint
              from jobs where status = 'pending'
                and run_at <= $1::timestamptz - make_interval(mins => $4)) as stalled_minutes"#,
        now,
        SWEEPER_LATE_AFTER_MINUTES as i32,
        REPEATED_FAILURE_ATTEMPTS,
        STALLED_AFTER_MINUTES as i32
    )
    .fetch_one(db)
    .await?;
    let problems = [
        row.sweeper_late.then_some(Problem::SweeperLate),
        (row.dying > 0).then_some(Problem::JobsDying { count: row.dying }),
        (row.retrying > 0).then_some(Problem::JobsRetrying {
            count: row.retrying,
        }),
        row.stalled_minutes
            .map(|minutes| Problem::QueueStalled { minutes }),
    ];
    Ok(problems.into_iter().flatten().collect())
}

/// `text`, as an error message may hold it, without email addresses or
/// tokens, and at most 300 characters: what may go in an alert or on
/// screen.
pub(crate) fn redact(text: &str) -> String {
    let redacted: Vec<String> = text
        .split_whitespace()
        .map(|word| {
            let core = word.trim_end_matches([',', '.', ';', ':', ')', ']', '"', '\'']);
            let tail = &word[core.len()..];
            let is_token = core.chars().count() >= 20
                && core
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if core.contains('@') {
                format!("[adresse]{tail}")
            } else if is_token {
                format!("[jeton]{tail}")
            } else {
                word.to_owned()
            }
        })
        .collect();
    let joined = redacted.join(" ");
    if joined.chars().count() > 300 {
        format!("{}…", joined.chars().take(300).collect::<String>())
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn addresses_and_tokens_are_redacted() {
        assert_eq!(
            redact(
                "550 rejected for alice@example.test, token abcdefghijklmnopqrstuvwxyz0123456789."
            ),
            "550 rejected for [adresse], token [jeton]."
        );
    }

    #[test]
    fn ordinary_words_and_short_codes_stay() {
        assert_eq!(
            redact("connection refused (os error 111)"),
            "connection refused (os error 111)"
        );
    }

    #[test]
    fn long_messages_are_cut() {
        let long = "mot ".repeat(200);
        assert_eq!(redact(&long).chars().count(), 301);
    }
}
