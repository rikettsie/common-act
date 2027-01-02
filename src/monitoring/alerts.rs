//! The operator's alert: dead, retrying or stalled jobs, grouped in one
//! email at most once an hour. It contains job kinds, counts, dates and
//! redacted errors, never personal data.

use std::fmt::Write as _;
use std::sync::Arc;

use lettre::message::Mailbox;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

use super::{REPEATED_FAILURE_ATTEMPTS, STALLED_AFTER_MINUTES, redact};
use crate::mail::{Mailer, OutgoingEmail};

/// Where alerts go, and how.
pub struct AlertChannel<M: Mailer> {
    /// Sends them: the application's SMTP server, or `ALERT_SMTP_URL`.
    pub mailer: Arc<M>,
    /// The operator (`ALERT_TO`).
    pub to: Mailbox,
}

/// Days an alert is kept, as a record of what was said.
const KEEP_ALERTS_DAYS: i32 = 180;

/// Jobs of one kind that died since the last alert.
struct DeadKind {
    kind: String,
    count: i64,
    last_on: String,
    last_error: Option<String>,
}

/// What an alert says.
struct Alert {
    summary: String,
    text: String,
}

fn plural(count: i64, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The alert due at `now`, if any: none within an hour of the last one, or
/// when nothing is wrong.
async fn due_alert(
    conn: &mut PgConnection,
    now: OffsetDateTime,
) -> Result<Option<Alert>, sqlx::Error> {
    let last_sent = sqlx::query_scalar!("select max(sent_at) from operator_alerts")
        .fetch_one(&mut *conn)
        .await?;
    if last_sent.is_some_and(|sent| now - sent < time::Duration::hours(1)) {
        return Ok(None);
    }
    let since = last_sent.map_or(now - time::Duration::days(1), |sent| {
        sent.max(now - time::Duration::days(1))
    });
    let dead = sqlx::query!(
        r#"select kind, count(*) as "count!",
                  to_char(max(finished_at) at time zone 'Europe/Paris', 'DD/MM/YYYY à HH24:MI') as "last_on!",
                  (array_agg(last_error order by finished_at desc))[1] as last_error
           from jobs
           where status = 'dead' and finished_at > $1 and finished_at <= $2
           group by kind order by kind"#,
        since,
        now
    )
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|row| DeadKind {
        kind: row.kind,
        count: row.count,
        last_on: row.last_on,
        last_error: row.last_error.as_deref().map(redact),
    })
    .collect::<Vec<_>>();
    let retrying = sqlx::query!(
        r#"select kind, count(*) as "count!" from jobs
           where status = 'pending' and attempts >= $1
           group by kind order by kind"#,
        REPEATED_FAILURE_ATTEMPTS
    )
    .fetch_all(&mut *conn)
    .await?;
    let stalled = sqlx::query_scalar!(
        r#"select floor(extract(epoch from $1::timestamptz - min(run_at)) / 60)::bigint
           from jobs where status = 'pending'
             and run_at <= $1::timestamptz - make_interval(mins => $2)"#,
        now,
        STALLED_AFTER_MINUTES as i32
    )
    .fetch_one(&mut *conn)
    .await?;
    if dead.is_empty() && retrying.is_empty() && stalled.is_none() {
        return Ok(None);
    }

    let dead_total: i64 = dead.iter().map(|kind| kind.count).sum();
    let retrying_total: i64 = retrying.iter().map(|kind| kind.count).sum();
    let mut parts = Vec::new();
    if dead_total > 0 {
        parts.push(plural(dead_total, "tâche morte", "tâches mortes"));
    }
    if retrying_total > 0 {
        parts.push(plural(
            retrying_total,
            "tâche en échec répété",
            "tâches en échec répété",
        ));
    }
    if let Some(minutes) = stalled {
        parts.push(format!("file bloquée depuis {minutes} minutes"));
    }
    let summary = parts.join(", ");

    let mut text = format!("Bonjour,\n\nEn bref : {summary}.\n");
    if !dead.is_empty() {
        text.push_str("\nTâches mortes, abandonnées après leurs tentatives :\n");
        for kind in &dead {
            let _ = write!(
                text,
                "- {} : {}, la dernière le {}",
                kind.kind, kind.count, kind.last_on
            );
            if let Some(error) = &kind.last_error {
                let _ = write!(text, ". Dernière erreur : {error}");
            }
            text.push('\n');
        }
    }
    if !retrying.is_empty() {
        let _ = writeln!(
            text,
            "\nTâches encore en attente après {REPEATED_FAILURE_ATTEMPTS} tentatives ou plus :"
        );
        for row in &retrying {
            let _ = writeln!(text, "- {} : {}", row.kind, row.count);
        }
    }
    if let Some(minutes) = stalled {
        let _ = writeln!(
            text,
            "\nFile bloquée : la tâche prête la plus ancienne attend depuis {minutes} minutes."
        );
    }
    text.push_str(
        "\nPour le détail : just admin-prod status, et journalctl sur le serveur.\n\
         Prochaine alerte au plus tôt dans une heure.\n",
    );
    Ok(Some(Alert { summary, text }))
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Emails `to` the alert due at `now`, if any, and records it. Returns
/// whether one was sent; a sending failure is logged, and the alert tried
/// again at the next sweep.
///
/// # Errors
///
/// Returns the database error.
pub async fn send_alert_if_due(
    db: &PgPool,
    mailer: &impl Mailer,
    to: &Mailbox,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let mut conn = db.acquire().await?;
    let Some(alert) = due_alert(&mut conn, now).await? else {
        return Ok(false);
    };
    let email = OutgoingEmail {
        to: to.clone(),
        from_name: "Common Act – surveillance".to_owned(),
        reply_to: Vec::new(),
        cc: Vec::new(),
        subject: format!("Common Act – alerte : {}", alert.summary),
        html: format!("<pre>{}</pre>", escape_html(&alert.text)),
        text: alert.text,
    };
    if let Err(error) = mailer.send(&email).await {
        tracing::error!(%error, "operator alert not sent");
        return Ok(false);
    }
    sqlx::query!(
        "insert into operator_alerts (sent_at, summary) values ($1, $2)",
        now,
        alert.summary
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "delete from operator_alerts where sent_at < $1::timestamptz - make_interval(days => $2)",
        now,
        KEEP_ALERTS_DAYS
    )
    .execute(&mut *conn)
    .await?;
    tracing::warn!(summary = %alert.summary, "operator alerted");
    Ok(true)
}
