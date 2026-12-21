//! The Syndic's personal link from email 12 (0032): `/syndic/{token}`.
//! Opening it (GET) only shows the decision and the request, so a mail
//! scanner changes nothing; « Accuser réception » or « Signaler comme
//! terminé » (POST) records the step, with an optional comment. It never
//! signs in, and works until the work is reported done.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use sqlx::PgConnection;

use crate::app::AppState;
use crate::domain::enums::MembershipStatus;
use crate::domain::ids::{CommunityId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::routing::CurrentCommunity;
use crate::security::token::SecretToken;
use crate::settings::identity::paragraphs;
use crate::subjects::handoff::{MAX_COMMENT_CHARS, Recorder, SyndicStep, advance, lock_handoff};

/// Where the Syndic's links point; the token follows.
pub(crate) const SYNDIC_LINK_PATH: &str = "/syndic/";

/// A usable link: the decision and where it stands.
struct Dossier {
    subject: SubjectId,
    member: MembershipId,
    title: String,
    request: Vec<String>,
    acknowledged: bool,
}

enum LinkState {
    Ready(Box<Dossier>),
    Finished,
    Invalid,
}

async fn link_state(
    conn: &mut PgConnection,
    community: CommunityId,
    token: &str,
) -> Result<LinkState, AppError> {
    let Some(secret) = SecretToken::parse(token) else {
        return Ok(LinkState::Invalid);
    };
    let hash = secret.hash();
    let Some(row) = sqlx::query!(
        r#"select t.membership_id as "member!: MembershipId",
                  (t.revoked_at is not null or t.expires_at <= now()) as "dead!",
                  m.status as "member_status: MembershipStatus",
                  h.subject_id as "subject: SubjectId", h.request_text,
                  h.acknowledged_at is not null as "acknowledged!",
                  h.done_at is not null as "done!", s.title
           from tokens t
           join syndic_handoffs h on h.id = t.handoff_id
           join subjects s on s.id = h.subject_id
           join memberships m on m.id = t.membership_id
           where t.token_hash = $1 and t.purpose = 'syndic_action' and t.community_id = $2"#,
        hash.as_bytes(),
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    else {
        return Ok(LinkState::Invalid);
    };
    if row.done {
        return Ok(LinkState::Finished);
    }
    if row.dead || row.member_status != MembershipStatus::Active {
        return Ok(LinkState::Invalid);
    }
    Ok(LinkState::Ready(Box::new(Dossier {
        subject: row.subject,
        member: row.member,
        title: row.title,
        request: paragraphs(&row.request_text),
        acknowledged: row.acknowledged,
    })))
}

#[derive(Template)]
#[template(path = "subjects/syndic_link.html")]
struct SyndicLinkPage<'a> {
    layout: Layout,
    community_name: &'a str,
    dossier: &'a Dossier,
    error: Option<&'a str>,
    comment: &'a str,
}

#[derive(Template)]
#[template(path = "subjects/syndic_link_message.html")]
struct MessagePage<'a> {
    layout: Layout,
    heading: &'a str,
    message: &'a str,
}

fn render(status: StatusCode, template: &impl Template) -> Result<Response, AppError> {
    Ok((status, Html(template.render().map_err(AppError::internal)?)).into_response())
}

fn message(community: &CurrentCommunity, state: &LinkState) -> Result<Response, AppError> {
    let (heading, message) = match state {
        LinkState::Finished => (
            "Ce dossier est terminé",
            "Les travaux ont été signalés comme terminés : ce lien ne sert plus. Merci.",
        ),
        LinkState::Invalid | LinkState::Ready(_) => (
            "Ce lien n'est plus valable",
            "Il a pu être remplacé par un lien plus récent. Vous pouvez aussi répondre directement à l'e-mail du conseil syndical.",
        ),
    };
    render(
        StatusCode::OK,
        &MessagePage {
            layout: Layout::visitor(community, Section::Other),
            heading,
            message,
        },
    )
}

/// `GET /syndic/{token}`: shows the decision and the request; never acts.
pub(crate) async fn syndic_link_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    Path(token): Path<String>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let link = link_state(&mut conn, community.id, &token).await?;
    let LinkState::Ready(dossier) = &link else {
        return message(&community, &link);
    };
    render(
        StatusCode::OK,
        &SyndicLinkPage {
            layout: Layout::visitor(&community, Section::Other),
            community_name: &community.name,
            dossier,
            error: None,
            comment: "",
        },
    )
}

/// The step and an optional comment.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct SyndicStepForm {
    action: String,
    #[serde(default)]
    comment: String,
}

/// `POST /syndic/{token}`: records the step.
pub(crate) async fn syndic_link_step(
    State(state): State<AppState>,
    community: CurrentCommunity,
    Path(token): Path<String>,
    Form(form): Form<SyndicStepForm>,
) -> Result<Response, AppError> {
    let Some(step) = SyndicStep::from_form(&form.action) else {
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, "Étape inconnue.").into_response());
    };
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let link = link_state(&mut tx, community.id, &token).await?;
    let LinkState::Ready(dossier) = &link else {
        drop(tx);
        return message(&community, &link);
    };
    let comment = form.comment.trim();
    if comment.chars().count() > MAX_COMMENT_CHARS {
        drop(tx);
        return render(
            StatusCode::UNPROCESSABLE_ENTITY,
            &SyndicLinkPage {
                layout: Layout::visitor(&community, Section::Other),
                community_name: &community.name,
                dossier,
                error: Some("Le commentaire dépasse 10 000 caractères."),
                comment: &form.comment,
            },
        );
    }
    let Some(handoff) = lock_handoff(&mut tx, dossier.subject).await? else {
        return message(&community, &LinkState::Invalid);
    };
    advance(
        &mut tx,
        community.id,
        dossier.subject,
        &handoff,
        step,
        Recorder::Syndic(dossier.member),
        (!comment.is_empty()).then_some(comment),
    )
    .await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("handoff step recorded from a Syndic link");
    let (heading, message) = match step {
        SyndicStep::Acknowledged => (
            "Merci, la prise en charge est notée",
            "Le conseil syndical et l'auteur du sujet en sont informés. Gardez cet e-mail : le même lien servira à signaler les travaux terminés.",
        ),
        SyndicStep::Done => (
            "Merci, les travaux sont notés comme terminés",
            "Tous les copropriétaires en sont informés. Ce lien ne sert plus.",
        ),
    };
    render(
        StatusCode::OK,
        &MessagePage {
            layout: Layout::visitor(&community, Section::Other),
            heading,
            message,
        },
    )
}
