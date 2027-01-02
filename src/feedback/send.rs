//! The feedback email to the operator, sent by the job queue.

use lettre::message::Mailbox;
use sqlx::PgPool;

use super::FeedbackKind;
use crate::domain::enums::MembershipRole;
use crate::domain::ids::MembershipId;
use crate::jobs::JobError;
use crate::jobs::job::FeedbackEmail;
use crate::mail::{Mailer, OutgoingEmail};

fn retryable(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(error.to_string())
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Emails the feedback message to `operator`, with a Reply-To to its author
/// while their account exists. Without an operator, nothing is sent: the
/// message stays in the database.
///
/// # Errors
///
/// Returns a [`JobError`] if the database or the mailer fails.
pub async fn send_feedback<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    operator: Option<&Mailbox>,
    job: FeedbackEmail,
) -> Result<(), JobError> {
    let Some(operator) = operator else {
        tracing::warn!("feedback email not sent: neither FEEDBACK_TO nor ALERT_TO is set");
        return Ok(());
    };
    let Some(row) = sqlx::query!(
        r#"select f.kind, f.body, f.from_path,
                  to_char(f.created_at at time zone 'Europe/Paris', 'DD/MM/YYYY à HH24:MI') as "sent_on!",
                  c.name as community_name, c.subdomain,
                  m.role as "role?: MembershipRole",
                  m.id as "membership_id?: MembershipId",
                  u.email as "email?", u.first_name, u.last_name,
                  exists (select 1 from cs_mandates cm
                          where cm.membership_id = f.membership_id
                            and cm.ended_on is null) as "is_cs!"
           from feedback_messages f
           join communities c on c.id = f.community_id
           left join memberships m on m.id = f.membership_id
           left join users u on u.id = m.user_id
           where f.id = $1"#,
        job.feedback_id
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    else {
        tracing::info!("feedback email not sent: message purged");
        return Ok(());
    };
    let kind = FeedbackKind::parse(&row.kind).map_or("Autre", FeedbackKind::label);
    let role = match (row.role, row.is_cs) {
        (None, _) => "compte supprimé",
        (Some(MembershipRole::Syndic), _) => "Syndic",
        (Some(MembershipRole::Owner | MembershipRole::CoMember), true) => {
            "membre du conseil syndical"
        }
        (Some(MembershipRole::Owner), false) => "copropriétaire",
        (Some(MembershipRole::CoMember), false) => "co-membre",
    };
    let author = row
        .email
        .as_deref()
        .and_then(|email| email.parse().ok())
        .map(|address| {
            let name = [row.first_name.as_deref(), row.last_name.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
            Mailbox::new((!name.is_empty()).then_some(name), address)
        });
    let text = format!(
        "{kind}, le {sent_on}\n\
         Copropriété : {community} ({subdomain})\n\
         De : {role}{reply}\n\
         Page : {from}\n\n\
         {body}\n",
        sent_on = row.sent_on,
        community = row.community_name,
        subdomain = row.subdomain,
        reply = if author.is_some() {
            " (répondre à cet e-mail lui répond)"
        } else {
            ""
        },
        from = row.from_path.as_deref().unwrap_or("non précisée"),
        body = row.body,
    );
    let summary: String = row.body.chars().take(60).collect();
    let email = OutgoingEmail {
        to: operator.clone(),
        from_name: "Common Act – retours".to_owned(),
        reply_to: author.into_iter().collect(),
        cc: Vec::new(),
        subject: format!("[Common Act] {kind} : {summary}"),
        html: format!(
            "<pre style=\"white-space: pre-wrap\">{}</pre>",
            escape_html(&text)
        ),
        text,
    };
    mailer.send(&email).await?;
    tracing::info!("feedback email sent");
    Ok(())
}
