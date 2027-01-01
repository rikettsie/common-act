//! Who sees which subject, the list of subjects and a subject's page.
//!
//! A subject still `pending` (or `withdrawn` before opening) is seen only
//! by its author and the CS. Once opened, a public subject is seen by every
//! owner and co-member, a private one (0021) by its author, its
//! participants and the CS. The Syndic sees no subject yet (0033), and
//! never a private one.

use askama::Template;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::cs_member::has_cs_mandate;
use crate::auth::session::CurrentUser;
use crate::contacts::subject::{ContactsSection, contacts_section};
use crate::domain::enums::{
    CommentThread, DecisionOutcome, MembershipRole, PollStatus, SubjectStatus, SubjectVisibility,
};
use crate::domain::ids::{CommentId, CommunityId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::household::page::Household;
use crate::layout::{Layout, Section};
use crate::lots::list::display_name;
use crate::polls::view::{PollSection, poll_section};
use crate::routing::CurrentCommunity;
use crate::subjects::comments::{CommentView, SyndicResponseForm, comments_of};
use crate::subjects::edit::editable;
use crate::subjects::ending::{EndingSection, ending_section};
use crate::subjects::outside::{
    OutsideDecisionView, may_complete, may_decide_outside, outside_decision_of,
};
use crate::subjects::participants::{ParticipantSection, participant_section};
use crate::subjects::permalink::{PermalinkSection, permalink_section};
use crate::subjects::rich_text::{Block, blocks};
use crate::subjects::syndic_access::{SyndicSection, render_syndic_page, syndic_section};
use crate::subjects::tags::{TagSection, tag_section};
use crate::subjects::timeline::{HistoryEntry, Step, history_of, milestones_of, progress};

/// A subject still pending after this many days is flagged as overdue.
pub(crate) const OVERDUE_AFTER_DAYS: i32 = 7;

/// The person looking at subjects.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Viewer {
    pub(crate) membership_id: MembershipId,
    pub(crate) is_cs: bool,
}

impl PageExtras {
    /// Whether a form was refused, so the page answers 422.
    pub(crate) fn has_error(&self) -> bool {
        [
            self.comment_error.is_some(),
            self.hide_error.is_some(),
            self.syndic_error.is_some(),
            self.participant_error.is_some(),
            self.tag_error.is_some(),
            self.certification_error.is_some(),
            self.closing_error.is_some(),
            self.abandon_error.is_some(),
            self.abandon_vote_error.is_some(),
            self.handoff_error.is_some(),
            self.show_error.is_some(),
            self.thread_error.is_some(),
        ]
        .contains(&true)
    }

    /// Why hiding `comment` was refused, if it was.
    pub(crate) fn hide_error_for(&self, comment: &CommentId) -> Option<&str> {
        self.hide_error
            .as_ref()
            .filter(|(id, _)| id == comment)
            .map(|(_, error)| error.as_str())
    }
}

impl Viewer {
    /// The viewer behind `user`; `None` for the Syndic, who sees no
    /// subject in this version.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn of(
        conn: &mut PgConnection,
        community: CommunityId,
        user: &CurrentUser,
    ) -> Result<Option<Self>, AppError> {
        if user.role == MembershipRole::Syndic {
            return Ok(None);
        }
        let is_cs = has_cs_mandate(&mut *conn, community, user.membership_id)
            .await
            .map_err(AppError::internal)?;
        Ok(Some(Self {
            membership_id: user.membership_id,
            is_cs,
        }))
    }
}

/// A status as members read it, with the badge style it takes.
pub(crate) struct Badge {
    pub(crate) label: &'static str,
    pub(crate) style: &'static str,
}

pub(crate) fn status_badge(status: SubjectStatus, outcome: Option<DecisionOutcome>) -> Badge {
    let (label, style) = match status {
        SubjectStatus::Pending => ("En attente de validation", "wait"),
        SubjectStatus::Open => ("Ouvert", "open"),
        SubjectStatus::Decided => match outcome {
            Some(DecisionOutcome::Rejected) => ("Décidé : rejeté", "wait"),
            Some(DecisionOutcome::Adopted) | None => ("Décidé : adopté", "done"),
        },
        SubjectStatus::HandedToSyndic => ("Transmis au Syndic", "poll"),
        SubjectStatus::Acknowledged => ("Pris en compte par le Syndic", "poll"),
        SubjectStatus::Done => ("Réalisé", "done"),
        SubjectStatus::Closed => ("Clos", "wait"),
        SubjectStatus::Abandoned => ("Abandonné", "wait"),
        SubjectStatus::Withdrawn => ("Retiré par son auteur", "wait"),
    };
    Badge { label, style }
}

/// The badge of a subject, as members read it: a decision carried out
/// without the Syndic (0053) reads « Réalisé », although its stored status
/// stays `decided` (`done` follows the Syndic's path, and shows the subject
/// to them).
pub(crate) fn decision_badge(
    status: SubjectStatus,
    outcome: Option<DecisionOutcome>,
    done_outside: bool,
) -> Badge {
    if done_outside && status == SubjectStatus::Decided {
        Badge {
            label: "Réalisé",
            style: "done",
        }
    } else {
        status_badge(status, outcome)
    }
}

/// A subject as its page shows it.
pub(crate) struct ShownSubject {
    pub(crate) id: SubjectId,
    pub(crate) title: String,
    pub(crate) description: Vec<Block>,
    pub(crate) author: String,
    pub(crate) author_id: MembershipId,
    pub(crate) created_on: String,
    pub(crate) status: SubjectStatus,
    pub(crate) overdue: bool,
    /// Adopted or rejected, once decided.
    pub(crate) outcome: Option<DecisionOutcome>,
    /// When it closed, was decided, abandoned or withdrawn, as « 12/01/2027 ».
    pub(crate) closed_on: Option<String>,
    /// The note left when closing it.
    pub(crate) closing_note: Option<String>,
    /// Why the CS abandoned it.
    pub(crate) abandon_reason: Option<String>,
    /// Whether the Syndic sees it: handed or shown to them.
    pub(crate) syndic_visible: bool,
    /// When its author last corrected it.
    pub(crate) edited_on: Option<String>,
    pub(crate) visibility: SubjectVisibility,
    /// The read-only link's token, while enabled (0037).
    pub(crate) permalink: Option<uuid::Uuid>,
    /// A decision taken outside the application was carried out without
    /// the Syndic: nothing is left to hand over.
    pub(crate) done_outside: bool,
}

impl ShownSubject {
    pub(crate) fn is_private(&self) -> bool {
        self.visibility == SubjectVisibility::Private
    }
}

/// The subject `id` of `community`, if `viewer` may see it.
///
/// # Errors
///
/// Returns [`AppError::NotFound`] when it does not exist or is hidden from
/// the viewer, or the database error.
pub(crate) async fn visible_subject(
    conn: &mut PgConnection,
    community: CommunityId,
    viewer: Viewer,
    id: SubjectId,
) -> Result<ShownSubject, AppError> {
    let row = sqlx::query!(
        r#"select s.title, s.description, s.status as "status: SubjectStatus",
                  s.author_membership_id as "author_id: MembershipId",
                  u.first_name, u.last_name,
                  to_char(s.created_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as "created_on!",
                  ((s.status = 'pending'
                   and s.created_at < now() - make_interval(days => $5))
                   or exists (select 1 from cs_motions cm
                              where cm.subject_id = s.id and cm.status = 'pending'
                                and cm.deadline < now())) as "overdue!",
                  (select to_char(max(e.created_at) at time zone 'Europe/Paris', 'DD/MM/YYYY')
                   from subject_events e where e.subject_id = s.id and e.kind = 'edited') as edited_on,
                  s.visibility as "visibility: SubjectVisibility",
                  s.decision_outcome as "outcome: DecisionOutcome",
                  to_char(s.closed_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as closed_on,
                  s.closing_note, s.abandon_reason,
                  s.syndic_visible_at is not null as "syndic_visible!",
                  s.permalink_token,
                  exists (select 1 from outside_decision_completions oc
                          where oc.subject_id = s.id) as "done_outside!"
           from subjects s
           join memberships m on m.id = s.author_membership_id
           join users u on u.id = m.user_id
           where s.id = $1 and s.community_id = $2
             and can_see_subject(s.id, $3, $4)"#,
        id as SubjectId,
        community as CommunityId,
        viewer.membership_id as MembershipId,
        viewer.is_cs,
        OVERDUE_AFTER_DAYS
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    Ok(ShownSubject {
        id,
        title: row.title,
        description: blocks(&row.description),
        author: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
        author_id: row.author_id,
        created_on: row.created_on,
        status: row.status,
        overdue: row.overdue,
        edited_on: row.edited_on,
        visibility: row.visibility,
        outcome: row.outcome,
        closed_on: row.closed_on,
        closing_note: row.closing_note,
        abandon_reason: row.abandon_reason,
        syndic_visible: row.syndic_visible,
        permalink: row.permalink_token,
        done_outside: row.done_outside,
    })
}

#[derive(Template)]
#[template(path = "subjects/page.html")]
struct SubjectPage {
    layout: Layout,
    subject: ShownSubject,
    badge: Badge,
    can_validate: bool,
    can_withdraw: bool,
    can_edit: bool,
    extras: PageExtras,
    /// The viewer, to offer them their own comments' actions.
    viewer_id: MembershipId,
    /// CS members may hide other members' comments.
    viewer_is_cs: bool,
    progress: Vec<Step>,
    history: Vec<HistoryEntry>,
    tag_section: TagSection,
    participant_section: ParticipantSection,
    poll_section: PollSection,
    ending_section: EndingSection,
    syndic_section: SyndicSection,
    permalink_section: PermalinkSection,
    /// The members' discussion.
    comments: Vec<CommentView>,
    /// A decision taken outside the application, recorded on it (0053).
    outside: Option<OutsideDecisionView>,
    /// A CS member may record such a decision on it.
    can_record_outside: bool,
    /// A CS member may say when such a decision was carried out.
    can_complete_outside: bool,
    /// The contacts involved (0056).
    contacts_section: ContactsSection,
}

/// What the viewer may do on a pending subject: a CS member validates it,
/// unless they proposed it and are not alone on the CS; its author may
/// withdraw it.
async fn pending_actions(
    conn: &mut PgConnection,
    community: CommunityId,
    viewer: Viewer,
    subject: &ShownSubject,
) -> Result<(bool, bool), AppError> {
    if subject.status != SubjectStatus::Pending {
        return Ok((false, false));
    }
    let is_author = subject.author_id == viewer.membership_id;
    let can_validate = viewer.is_cs && (!is_author || cs_size(conn, community).await? == 1);
    Ok((can_validate, is_author))
}

/// How many members hold a current CS mandate.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn cs_size(
    conn: &mut PgConnection,
    community: CommunityId,
) -> Result<i64, AppError> {
    sqlx::query_scalar!(
        r#"select count(*) as "count!" from cs_mandates
           where community_id = $1 and ended_on is null"#,
        community as CommunityId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

/// What the subject page shows besides the subject: a comment being
/// written, and why it was refused.
#[derive(Debug, Default)]
pub(crate) struct PageExtras {
    pub(crate) comment_draft: String,
    pub(crate) comment_error: Option<String>,
    /// A refused hiding: which comment, and why.
    pub(crate) hide_error: Option<(CommentId, String)>,
    /// A refused Syndic response, as typed, and why.
    pub(crate) syndic_draft: SyndicResponseForm,
    pub(crate) syndic_error: Option<String>,
    /// Why adding participants was refused.
    pub(crate) participant_error: Option<String>,
    /// A refused tag, as typed, and why.
    pub(crate) tag_draft: String,
    pub(crate) tag_error: Option<String>,
    /// A refused certification decision: the reason as typed, and why.
    pub(crate) certification_draft: String,
    pub(crate) certification_error: Option<String>,
    /// A refused closing: the note as typed, and why.
    pub(crate) closing_draft: String,
    pub(crate) closing_error: Option<String>,
    /// A refused abandonment proposal: the reason as typed, and why.
    pub(crate) abandon_draft: String,
    pub(crate) abandon_error: Option<String>,
    /// A refused opposition to an abandonment: the reason, and why.
    pub(crate) abandon_vote_draft: String,
    pub(crate) abandon_vote_error: Option<String>,
    /// A refused handoff: the request as typed, and why.
    pub(crate) handoff_draft: String,
    pub(crate) handoff_error: Option<String>,
    /// A refused showing to the Syndic: the message as typed, and why.
    pub(crate) show_draft: String,
    pub(crate) show_error: Option<String>,
    /// A refused message to the Syndic: as typed, and why.
    pub(crate) thread_draft: String,
    pub(crate) thread_error: Option<String>,
}

/// `GET /subjects/{subject_id}`.
pub(crate) async fn subject_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(id): Path<SubjectId>,
) -> Result<Response, AppError> {
    if user.role == MembershipRole::Syndic {
        return render_syndic_page(&state, &community, &user, id, String::new(), None).await;
    }
    render_subject_page(&state, community, user, id, PageExtras::default()).await
}

/// The subject page, with `extras` (a refused comment, for instance).
///
/// # Errors
///
/// Returns [`AppError::NotFound`] when the viewer may not see the subject,
/// or the database error.
pub(crate) async fn render_subject_page(
    state: &AppState,
    community: CurrentCommunity,
    user: CurrentUser,
    id: SubjectId,
    extras: PageExtras,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let Some(viewer) = Viewer::of(&mut conn, community.id, &user).await? else {
        return Err(AppError::NotFound);
    };
    let subject = visible_subject(&mut conn, community.id, viewer, id).await?;
    let (can_validate, can_withdraw) =
        pending_actions(&mut conn, community.id, viewer, &subject).await?;
    let comments = comments_of(&mut conn, id, CommentThread::Members).await?;
    let can_edit = subject.author_id == viewer.membership_id && editable(subject.status);
    let (outcome, milestones) = milestones_of(&mut conn, id).await?;
    let progress = progress(subject.status, subject.visibility, outcome, &milestones);
    let history = history_of(&mut conn, id).await?;
    let household = Household::of(&mut conn, &user)
        .await?
        .map(|household| household.owner);
    let cs_member = viewer.is_cs.then_some(viewer.membership_id);
    let poll_section = poll_section(
        &mut conn,
        community.id,
        viewer,
        &subject,
        household,
        cs_member,
    )
    .await?;
    let ending_section = ending_section(&mut conn, viewer, &subject, cs_member).await?;
    let syndic_section = syndic_section(&mut conn, community.id, viewer, &subject).await?;
    let tag_section = tag_section(&mut conn, community.id, viewer, &subject).await?;
    let participant_section =
        participant_section(&mut conn, community.id, viewer, &subject).await?;
    let permalink_section = permalink_section(viewer, &subject, &state.links, &community);
    let outside = outside_decision_of(&mut conn, id).await?;
    let contacts_section = contacts_section(&mut conn, community.id, viewer, id).await?;
    let can_record_outside =
        viewer.is_cs && may_decide_outside(&mut conn, community.id, id).await?;
    let can_complete_outside = viewer.is_cs
        && outside
            .as_ref()
            .is_some_and(|decision| decision.done_on.is_none())
        && may_complete(&mut conn, community.id, id).await?;
    let status = if extras.has_error() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    let page = SubjectPage {
        layout: Layout::member(&community, &user, viewer.is_cs, Section::Subjects),
        badge: decision_badge(subject.status, subject.outcome, subject.done_outside),
        subject,
        can_validate,
        can_withdraw,
        can_edit,
        extras,
        viewer_id: viewer.membership_id,
        viewer_is_cs: viewer.is_cs,
        progress,
        history,
        tag_section,
        participant_section,
        poll_section,
        ending_section,
        syndic_section,
        permalink_section,
        comments,
        outside,
        can_record_outside,
        can_complete_outside,
        contacts_section,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}
