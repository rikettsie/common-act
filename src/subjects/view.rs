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
use crate::domain::enums::{
    CommentThread, DecisionOutcome, MembershipRole, PollStatus, SubjectStatus, SubjectVisibility,
};
use crate::domain::ids::{CommentId, CommunityId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::household::page::Household;
use crate::layout::{Layout, Section};
use crate::lots::list::display_name;
use crate::polls::config::{may_edit, may_open};
use crate::polls::view::{PollView, latest_poll};
use crate::routing::CurrentCommunity;
use crate::settings::identity::paragraphs;
use crate::subjects::comments::{CommentView, SyndicResponseForm, comments_of};
use crate::subjects::edit::editable;
use crate::subjects::ending::{
    Abandonment, is_busy, may_close, may_propose_abandonment, may_reopen, pending_abandonment,
};
use crate::subjects::handoff::{Handoff, handoff_of, may_hand_over, syndic_contacts};
use crate::subjects::participants::{
    ParticipantChoice, already_in, choices, names_of, open_to_new_participants,
};
use crate::subjects::syndic_access::{may_show_to_syndic, may_write_to_syndic, render_syndic_page};
use crate::subjects::tags::{MAX_TAGS_PER_SUBJECT, TagView, may_tag, suggestions, tags_of};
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

/// A subject as its page shows it.
pub(crate) struct ShownSubject {
    pub(crate) id: SubjectId,
    pub(crate) title: String,
    pub(crate) paragraphs: Vec<String>,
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
                  s.syndic_visible_at is not null as "syndic_visible!"
           from subjects s
           join memberships m on m.id = s.author_membership_id
           join users u on u.id = m.user_id
           where s.id = $1 and s.community_id = $2
             and (s.opened_at is not null or s.author_membership_id = $3 or $4)
             and (s.visibility = 'public' or s.author_membership_id = $3 or $4
                  or exists (select 1 from subject_participants p
                             where p.subject_id = s.id and p.membership_id = $3))"#,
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
        paragraphs: paragraphs(&row.description),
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
    comments: Vec<CommentView>,
    extras: PageExtras,
    /// The viewer, to offer them their own comments' actions.
    viewer_id: MembershipId,
    /// CS members may hide other members' comments.
    viewer_is_cs: bool,
    /// For a private subject: its participants, by name.
    participants: Vec<String>,
    /// Who may still be added, when the viewer may add people.
    participant_choices: Vec<ParticipantChoice>,
    tags: Vec<TagView>,
    can_tag: bool,
    /// Tags the viewer may pick, those already on the subject left out.
    tag_suggestions: Vec<String>,
    progress: Vec<Step>,
    history: Vec<HistoryEntry>,
    poll: Option<PollView>,
    can_open_poll: bool,
    can_edit_poll: bool,
    can_close: bool,
    can_reopen: bool,
    can_propose_abandonment: bool,
    abandonment: Option<Abandonment>,
    handoff: Option<Handoff>,
    can_hand_over: bool,
    has_syndic_contact: bool,
    syndic_thread: Vec<CommentView>,
    can_write_to_syndic: bool,
    can_show_to_syndic: bool,
}

impl SubjectPage {
    fn may_add_a_tag(&self) -> bool {
        self.can_tag && self.tags.len() < MAX_TAGS_PER_SUBJECT
    }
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
    let syndic_thread = comments_of(&mut conn, id, CommentThread::Syndic).await?;
    let can_write_to_syndic = may_write_to_syndic(viewer, &subject);
    let can_show_to_syndic = may_show_to_syndic(viewer, &subject);
    let can_edit = subject.author_id == viewer.membership_id && editable(subject.status);
    let (participants, participant_choices) = if subject.is_private() {
        let may_add = (subject.author_id == viewer.membership_id || viewer.is_cs)
            && open_to_new_participants(subject.status);
        let offered = if may_add {
            let excluded = already_in(&mut conn, id).await?;
            choices(&mut conn, community.id, &excluded).await?
        } else {
            Vec::new()
        };
        (names_of(&mut conn, id).await?, offered)
    } else {
        (Vec::new(), Vec::new())
    };
    let (outcome, milestones) = milestones_of(&mut conn, id).await?;
    let progress = progress(subject.status, subject.visibility, outcome, &milestones);
    let history = history_of(&mut conn, id).await?;
    let household = Household::of(&mut conn, &user)
        .await?
        .map(|household| household.owner);
    let cs_member = viewer.is_cs.then_some(viewer.membership_id);
    let poll = latest_poll(&mut conn, community.id, id, household, cs_member).await?;
    let can_open_poll = may_open(
        viewer,
        &subject,
        poll.as_ref().is_some_and(PollView::is_running),
    );
    let can_edit_poll = poll
        .as_ref()
        .is_some_and(|poll| may_edit(viewer, &subject, poll.status));
    let busy = is_busy(&mut conn, id).await?;
    let can_close = !busy && may_close(viewer, &subject);
    let can_reopen = may_reopen(viewer, &subject);
    let can_propose_abandonment = !busy && may_propose_abandonment(viewer, &subject);
    let abandonment = pending_abandonment(&mut conn, id, cs_member).await?;
    let handoff = handoff_of(&mut conn, id).await?;
    let can_hand_over = may_hand_over(viewer, &subject);
    let has_syndic_contact = (can_hand_over || can_show_to_syndic)
        && !syndic_contacts(&mut conn, community.id).await?.is_empty();
    let tags = tags_of(&mut conn, id).await?;
    let can_tag = may_tag(viewer, &subject);
    let tag_suggestions = if can_tag {
        suggestions(&mut conn, community.id, viewer)
            .await?
            .into_iter()
            .filter(|name| !tags.iter().any(|tag| &tag.name == name))
            .collect()
    } else {
        Vec::new()
    };
    let status = if extras.comment_error.is_some()
        || extras.hide_error.is_some()
        || extras.syndic_error.is_some()
        || extras.participant_error.is_some()
        || extras.tag_error.is_some()
        || extras.certification_error.is_some()
        || extras.closing_error.is_some()
        || extras.abandon_error.is_some()
        || extras.abandon_vote_error.is_some()
        || extras.handoff_error.is_some()
        || extras.show_error.is_some()
        || extras.thread_error.is_some()
    {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    let page = SubjectPage {
        layout: Layout::member(&community, &user, viewer.is_cs, Section::Subjects),
        badge: status_badge(subject.status, subject.outcome),
        subject,
        can_validate,
        can_withdraw,
        can_edit,
        comments,
        extras,
        viewer_id: viewer.membership_id,
        viewer_is_cs: viewer.is_cs,
        participants,
        participant_choices,
        tags,
        can_tag,
        tag_suggestions,
        progress,
        history,
        poll,
        can_open_poll,
        can_close,
        can_reopen,
        can_propose_abandonment,
        abandonment,
        handoff,
        can_hand_over,
        has_syndic_contact,
        syndic_thread,
        can_write_to_syndic,
        can_show_to_syndic,
        can_edit_poll,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}
