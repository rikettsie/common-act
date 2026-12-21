//! Voting from email 06 (0027): each person called to vote gets a
//! personal link to `/vote/{token}`, valid until the deadline. Opening it
//! (GET) only shows the choice, so a mail scanner that opens links changes
//! nothing; pressing Oui, Non or Abstention (POST) votes for the household
//! and uses the link for good. Opening it does not sign in.
//!
//! The database holds at most one used link per person and poll: once a
//! person voted from an email, any other link of theirs for that poll
//! reads as already used.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use sqlx::PgConnection;

use crate::app::AppState;
use crate::domain::enums::{MembershipStatus, PollStatus, VoteChoice};
use crate::domain::ids::{CommunityId, MembershipId, PollId};
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::lots::list::display_name;
use crate::polls::view::choice_label;
use crate::routing::CurrentCommunity;
use crate::security::token::{SecretToken, TokenHash};
use crate::settings::identity::paragraphs;

/// Where the vote links point; the token follows.
pub(crate) const VOTE_LINK_PATH: &str = "/vote/";

/// What a vote link can do now.
enum LinkState {
    /// Ready: the poll and the household, as the page shows them.
    Ready(Box<Ballot>),
    /// Already used, on that date.
    Used(String),
    /// The poll is over.
    Closed,
    /// Unknown, replaced by a newer one, or its person left.
    Invalid,
}

/// A usable link's poll and household.
struct Ballot {
    poll: PollId,
    membership: MembershipId,
    household: MembershipId,
    title: String,
    proposal: Vec<String>,
    last_day: String,
    weight: i32,
    /// The household's current vote and who cast it, if any.
    current: Option<(VoteChoice, String)>,
}

#[derive(Template)]
#[template(path = "polls/vote_link.html")]
struct VoteLinkPage<'a> {
    layout: Layout,
    ballot: &'a Ballot,
}

impl VoteLinkPage<'_> {
    fn current_vote(&self) -> Option<(&'static str, &str)> {
        self.ballot
            .current
            .as_ref()
            .map(|(choice, by)| (choice_label(*choice), by.as_str()))
    }
}

#[derive(Template)]
#[template(path = "polls/vote_link_done.html")]
struct DonePage<'a> {
    layout: Layout,
    choice: &'static str,
    title: &'a str,
    last_day: &'a str,
}

#[derive(Template)]
#[template(path = "polls/vote_link_message.html")]
struct MessagePage<'a> {
    layout: Layout,
    heading: &'a str,
    message: String,
}

/// The state of the link whose hash is `hash`, its token row locked until
/// the transaction ends, so two presses cannot both vote.
async fn link_state(
    conn: &mut PgConnection,
    community: CommunityId,
    hash: &TokenHash,
) -> Result<LinkState, AppError> {
    let Some(row) = sqlx::query!(
        r#"select t.membership_id as "membership!: MembershipId", t.revoked_at is not null as "revoked!",
                  to_char(t.used_at at time zone 'Europe/Paris', 'DD/MM/YYYY à HH24:MI') as used_on,
                  (select to_char(min(u.used_at) at time zone 'Europe/Paris', 'DD/MM/YYYY à HH24:MI')
                   from tokens u
                   where u.purpose = 'vote' and u.poll_id = t.poll_id
                     and u.membership_id = t.membership_id and u.used_at is not null) as other_used_on,
                  p.id as "poll: PollId", p.status as "poll_status: PollStatus",
                  p.deadline > now() as "before_deadline!", p.question, s.title,
                  to_char((p.deadline at time zone 'Europe/Paris') - interval '1 day',
                          'DD/MM/YYYY') as "last_day!",
                  m.status as "member_status: MembershipStatus",
                  coalesce(m.owner_membership_id, m.id) as "household!: MembershipId",
                  e.weight as "weight?"
           from tokens t
           join polls p on p.id = t.poll_id
           join subjects s on s.id = p.subject_id
           join memberships m on m.id = t.membership_id
           left join poll_electors e
                  on e.poll_id = p.id
                 and e.owner_membership_id = coalesce(m.owner_membership_id, m.id)
           where t.token_hash = $1 and t.purpose = 'vote' and t.community_id = $2
           for update of t"#,
        hash.as_bytes(),
        community as CommunityId
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?
    else {
        return Ok(LinkState::Invalid);
    };
    if let Some(date) = row.used_on.or(row.other_used_on) {
        return Ok(LinkState::Used(date));
    }
    let Some(weight) = row.weight else {
        return Ok(LinkState::Invalid);
    };
    if row.revoked || row.member_status != MembershipStatus::Active {
        return Ok(LinkState::Invalid);
    }
    if row.poll_status != PollStatus::Open || !row.before_deadline {
        return Ok(LinkState::Closed);
    }
    let current = sqlx::query!(
        r#"select v.choice as "choice: VoteChoice", u.first_name, u.last_name
           from poll_votes v
           join memberships m on m.id = v.cast_by_membership_id
           join users u on u.id = m.user_id
           where v.poll_id = $1 and v.owner_membership_id = $2"#,
        row.poll as PollId,
        row.household as MembershipId
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?
    .map(|vote| {
        (
            vote.choice,
            display_name(vote.first_name.as_deref(), vote.last_name.as_deref()),
        )
    });
    Ok(LinkState::Ready(Box::new(Ballot {
        poll: row.poll,
        membership: row.membership,
        household: row.household,
        title: row.title,
        proposal: paragraphs(&row.question),
        last_day: row.last_day,
        weight,
        current,
    })))
}

fn render(template: &impl Template) -> Result<Response, AppError> {
    Ok((
        StatusCode::OK,
        Html(template.render().map_err(AppError::internal)?),
    )
        .into_response())
}

/// The page for a link that cannot vote (any more).
fn message(community: &CurrentCommunity, state: &LinkState) -> Result<Response, AppError> {
    let (heading, message) = match state {
        LinkState::Used(date) => (
            "Ce lien a déjà servi",
            format!(
                "Un vote a été enregistré depuis ce lien le {date}. Un lien de vote ne sert qu'une fois ; pour changer le vote de votre foyer avant l'échéance, connectez-vous et ouvrez le sujet."
            ),
        ),
        LinkState::Closed => (
            "Le vote est terminé",
            "L'échéance de ce scrutin est passée : il n'est plus possible de voter. Le résultat sera visible sur la page du sujet une fois certifié par le conseil syndical.".to_owned(),
        ),
        LinkState::Invalid | LinkState::Ready(_) => (
            "Ce lien n'est plus valable",
            "Il a pu être remplacé par un lien plus récent, envoyé dans un autre e-mail. Pour voter, connectez-vous et ouvrez le sujet.".to_owned(),
        ),
    };
    render(&MessagePage {
        layout: Layout::visitor(community, Section::Other),
        heading,
        message,
    })
}

/// `GET /vote/{token}`: shows the choice; never votes.
pub(crate) async fn vote_link_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    Path(token): Path<String>,
) -> Result<Response, AppError> {
    let Some(secret) = SecretToken::parse(&token) else {
        return message(&community, &LinkState::Invalid);
    };
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let link = link_state(&mut tx, community.id, &secret.hash()).await?;
    drop(tx);
    match &link {
        LinkState::Ready(ballot) => render(&VoteLinkPage {
            layout: Layout::visitor(&community, Section::Other),
            ballot,
        }),
        LinkState::Used(_) | LinkState::Closed | LinkState::Invalid => message(&community, &link),
    }
}

/// The pressed button.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct ChoiceForm {
    choice: String,
}

/// `POST /vote/{token}`: votes for the household and uses the link.
pub(crate) async fn vote_from_link(
    State(state): State<AppState>,
    community: CurrentCommunity,
    Path(token): Path<String>,
    Form(form): Form<ChoiceForm>,
) -> Result<Response, AppError> {
    let choice = match form.choice.as_str() {
        "yes" => VoteChoice::Yes,
        "no" => VoteChoice::No,
        "abstain" => VoteChoice::Abstain,
        _ => {
            return Ok((StatusCode::UNPROCESSABLE_ENTITY, "Choix de vote inconnu.").into_response());
        }
    };
    let Some(secret) = SecretToken::parse(&token) else {
        return message(&community, &LinkState::Invalid);
    };
    let hash = secret.hash();
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let link = link_state(&mut tx, community.id, &hash).await?;
    let LinkState::Ready(ballot) = link else {
        drop(tx);
        return message(&community, &link);
    };
    sqlx::query!(
        "insert into poll_votes
             (poll_id, owner_membership_id, community_id, choice, channel, cast_by_membership_id)
         values ($1, $2, $3, $4, 'email', $5)
         on conflict (poll_id, owner_membership_id) do update
             set choice = excluded.choice, channel = excluded.channel,
                 cast_by_membership_id = excluded.cast_by_membership_id, cast_at = now()",
        ballot.poll as PollId,
        ballot.household as MembershipId,
        community.id as CommunityId,
        choice as VoteChoice,
        ballot.membership as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    sqlx::query!(
        "update tokens set used_at = now() where token_hash = $1",
        hash.as_bytes()
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!("vote cast from an email link");
    render(&DonePage {
        layout: Layout::visitor(&community, Section::Other),
        choice: choice_label(choice),
        title: &ballot.title,
        last_day: &ballot.last_day,
    })
}
