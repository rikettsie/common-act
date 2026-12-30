//! The decision register (0034), a core feature (decisions.md): every
//! certified poll result, latest first, with the Syndic's follow-up of the
//! adopted ones. Filtered by outcome, tag and period, since the last
//! general assembly by default, to prepare the next one; printable, and
//! exported as CSV with the same filters. Never a voter's name.

use askama::Template;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::{MembershipRole, PollOutcome};
use crate::domain::ids::{CommunityId, SubjectId};
use crate::error::AppError;
use crate::layout::{Layout, Section};
use crate::links::percent_encode;
use crate::polls::close::outcome_label;
use crate::polls::notify::percent;
use crate::routing::CurrentCommunity;
use crate::settings::identity::paragraphs;
use crate::subjects::rich_text::{Block, blocks, plain_paragraphs};
use crate::subjects::view::Viewer;

/// The register and its CSV export.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/decisions", get(register_page))
        .route("/decisions.csv", get(register_csv))
        .route(
            "/decisions/new",
            get(crate::subjects::outside::new_form).post(crate::subjects::outside::create),
        )
}

/// The filters, as the URL carries them.
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct RegisterQuery {
    outcome: Option<String>,
    tag: Option<String>,
    period: Option<String>,
}

/// Which outcomes to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutcomeFilter {
    All,
    Adopted,
    Rejected,
}

impl OutcomeFilter {
    fn from_param(param: Option<&str>) -> Option<Self> {
        match param {
            None | Some("" | "all") => Some(Self::All),
            Some("adopted") => Some(Self::Adopted),
            Some("rejected") => Some(Self::Rejected),
            Some(_) => None,
        }
    }

    fn param(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Adopted => "adopted",
            Self::Rejected => "rejected",
        }
    }
}

/// Which certification dates to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Period {
    /// Since the day of the last general assembly recorded.
    SinceAssembly(time::Date),
    Year(i32),
    All,
}

impl Period {
    /// The period the URL names; since the last assembly by default, or
    /// all when no assembly is recorded; `None` for an unknown name.
    fn from_param(param: Option<&str>, last_assembly: Option<time::Date>) -> Option<Self> {
        match param {
            None | Some("" | "since_ag") => Some(match last_assembly {
                Some(date) => Self::SinceAssembly(date),
                None => Self::All,
            }),
            Some("all") => Some(Self::All),
            Some(year) => year
                .parse::<i32>()
                .ok()
                .filter(|year| (2000..=2100).contains(year))
                .map(Self::Year),
        }
    }

    fn param(self) -> String {
        match self {
            Self::SinceAssembly(_) => "since_ag".to_owned(),
            Self::Year(year) => year.to_string(),
            Self::All => "all".to_owned(),
        }
    }

    /// The first day shown, and the first day no longer shown.
    fn bounds(self) -> (Option<time::Date>, Option<time::Date>) {
        let first_of = |year| time::Date::from_calendar_date(year, time::Month::January, 1).ok();
        match self {
            Self::SinceAssembly(date) => (Some(date), None),
            Self::Year(year) => (first_of(year), first_of(year.saturating_add(1))),
            Self::All => (None, None),
        }
    }
}

/// The register's filters, checked.
struct Filters {
    outcome: OutcomeFilter,
    tag: Option<String>,
    period: Period,
}

impl Filters {
    /// The query string that keeps these filters, for links and the export.
    fn query(&self) -> String {
        let mut query = format!(
            "outcome={}&period={}",
            self.outcome.param(),
            self.period.param()
        );
        if let Some(tag) = &self.tag {
            query.push_str("&tag=");
            query.push_str(&percent_encode(tag));
        }
        query
    }
}

/// A decision, as the register shows it: a result voted in the
/// application and certified by the CS, or a decision taken outside it
/// (0053), shown with its source and no voting figures.
pub(crate) struct Decision {
    subject: SubjectId,
    title: String,
    /// The proposal as plain paragraphs, for the CSV.
    proposal: Vec<String>,
    /// The proposal as displayed: a decision taken outside the application
    /// shows its subject's formatted description (0054).
    proposal_blocks: Vec<Block>,
    /// When it was certified, or taken outside the application.
    decided_on: String,
    outcome: PollOutcome,
    /// The vote, for a result certified in the application.
    votes: Option<Votes>,
    /// Where a decision taken outside the application comes from.
    source: Option<String>,
    tags: Vec<String>,
    handed_on: Option<String>,
    acknowledged_on: Option<String>,
    done_on: Option<String>,
    /// Carried out without the Syndic (0053).
    done_outside: bool,
}

/// The figures of a vote held in the application.
struct Votes {
    yes: i64,
    no: i64,
    abstain: i64,
    voters: i32,
    electors: i32,
    turnout_percent: i64,
}

impl Decision {
    fn outcome_label(&self) -> &'static str {
        outcome_label(self.outcome)
    }

    fn adopted(&self) -> bool {
        self.outcome == PollOutcome::Adopted
    }

    /// « Décision adoptée », for a decision taken outside the application.
    fn outside_outcome(&self) -> &'static str {
        if self.adopted() {
            "Décision adoptée"
        } else {
            "Décision rejetée"
        }
    }
}

/// Members only: the Syndic sees the subjects handed or shown to them, not
/// the register.
async fn member_only(
    conn: &mut PgConnection,
    community: CommunityId,
    user: &CurrentUser,
) -> Result<(), AppError> {
    if user.role == MembershipRole::Syndic {
        return Err(AppError::NotFound);
    }
    Viewer::of(conn, community, user)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(())
}

async fn last_assembly(
    conn: &mut PgConnection,
    community: CommunityId,
) -> Result<Option<time::Date>, AppError> {
    sqlx::query_scalar!(
        "select max(ag_date) from cs_mandates where community_id = $1",
        community as CommunityId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

fn filters_of(query: &RegisterQuery, last_assembly: Option<time::Date>) -> Option<Filters> {
    Some(Filters {
        outcome: OutcomeFilter::from_param(query.outcome.as_deref())?,
        tag: query
            .tag
            .as_deref()
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned),
        period: Period::from_param(query.period.as_deref(), last_assembly)?,
    })
}

async fn decisions(
    conn: &mut PgConnection,
    community: CommunityId,
    filters: &Filters,
) -> Result<Vec<Decision>, AppError> {
    let (from, until) = filters.period.bounds();
    let rows = sqlx::query!(
        r#"with decided as (
               select s.id, s.title, p.question as proposal, p.outcome,
                      p.yes_weight, p.no_weight, p.abstain_weight, p.total_weight,
                      p.households_voted, p.households_total,
                      p.certified_at as decided_at, null::text as source, null::date as done_on
               from subjects s
               join lateral (
                   select * from polls
                   where subject_id = s.id and status = 'certified'
                   order by certified_at desc limit 1
               ) p on true
               where s.community_id = $1
               union all
               select s.id, s.title, s.description, s.decision_outcome::text::poll_outcome,
                      null, null, null, null, null, null,
                      o.decided_on::timestamp at time zone 'Europe/Paris', o.source, oc.done_on
               from subjects s join outside_decisions o on o.subject_id = s.id
               left join outside_decision_completions oc on oc.subject_id = s.id
               where s.community_id = $1
           )
           select d.id as "subject!: SubjectId", d.title as "title!", d.proposal as "proposal!",
                  d.outcome as "outcome!: PollOutcome",
                  d.yes_weight as "yes?", d.no_weight as "no?", d.abstain_weight as "abstain?",
                  d.total_weight as "total?", d.households_voted as "voters?",
                  d.households_total as "electors?", d.source as "source?",
                  to_char(d.decided_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as "decided_on!",
                  array(select t.name::text from subject_tags st join tags t on t.id = st.tag_id
                        where st.subject_id = d.id order by t.name) as "tags!",
                  to_char(h.handed_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as handed_on,
                  to_char(h.acknowledged_at at time zone 'Europe/Paris', 'DD/MM/YYYY')
                      as acknowledged_on,
                  coalesce(to_char(h.done_at at time zone 'Europe/Paris', 'DD/MM/YYYY'),
                           to_char(d.done_on, 'DD/MM/YYYY')) as done_on,
                  d.done_on is not null as "done_outside!"
           from decided d
           left join syndic_handoffs h on h.subject_id = d.id
           where ($2 = 'all'
                  or ($2 = 'adopted' and d.outcome = 'adopted')
                  or ($2 = 'rejected' and d.outcome in ('rejected', 'rejected_no_votes')))
             and ($3::text is null
                  or exists (select 1 from subject_tags st join tags t on t.id = st.tag_id
                             where st.subject_id = d.id and t.name = $3::text::citext))
             and ($4::date is null
                  or d.decided_at >= ($4::date)::timestamp at time zone 'Europe/Paris')
             and ($5::date is null
                  or d.decided_at < ($5::date)::timestamp at time zone 'Europe/Paris')
           order by d.decided_at desc, d.id desc"#,
        community as CommunityId,
        filters.outcome.param(),
        filters.tag.as_deref(),
        from,
        until
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let votes = match (row.yes, row.no, row.abstain, row.voters, row.electors) {
                (Some(yes), Some(no), Some(abstain), Some(voters), Some(electors)) => Some(Votes {
                    yes,
                    no,
                    abstain,
                    voters,
                    electors,
                    turnout_percent: percent(
                        yes.saturating_add(no).saturating_add(abstain),
                        row.total.unwrap_or(0),
                    ),
                }),
                _ => None,
            };
            Decision {
                subject: row.subject,
                title: row.title,
                proposal: if row.source.is_some() {
                    plain_paragraphs(&row.proposal)
                } else {
                    paragraphs(&row.proposal)
                },
                proposal_blocks: blocks(&row.proposal),
                decided_on: row.decided_on,
                outcome: row.outcome,
                votes,
                source: row.source,
                tags: row.tags,
                handed_on: row.handed_on,
                acknowledged_on: row.acknowledged_on,
                done_on: row.done_on,
                done_outside: row.done_outside,
            }
        })
        .collect())
}

/// A period offered in the filter.
struct PeriodChoice {
    param: String,
    label: String,
}

#[derive(Template)]
#[template(path = "decisions/register.html")]
struct RegisterPage {
    layout: Layout,
    decisions: Vec<Decision>,
    outcome: &'static str,
    period: String,
    tag: String,
    periods: Vec<PeriodChoice>,
    tags: Vec<String>,
    export_query: String,
    period_label: String,
    /// CS members may record a decision taken outside the application.
    is_cs: bool,
}

async fn period_choices(
    conn: &mut PgConnection,
    community: CommunityId,
    last_assembly: Option<time::Date>,
) -> Result<Vec<PeriodChoice>, AppError> {
    let years = sqlx::query_scalar!(
        r#"select distinct year as "year!" from (
               select extract(year from p.certified_at at time zone 'Europe/Paris')::int as year
               from polls p where p.community_id = $1 and p.status = 'certified'
               union
               select extract(year from o.decided_on)::int
               from outside_decisions o where o.community_id = $1
           ) years
           where year between 2000 and 2100
           order by 1 desc"#,
        community as CommunityId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    let mut choices = Vec::new();
    if let Some(date) = last_assembly {
        choices.push(PeriodChoice {
            param: "since_ag".to_owned(),
            label: format!("Depuis la dernière AG ({})", french_date(date)),
        });
    }
    choices.extend(years.into_iter().map(|year| PeriodChoice {
        param: year.to_string(),
        label: format!("Année {year}"),
    }));
    choices.push(PeriodChoice {
        param: "all".to_owned(),
        label: "Toutes".to_owned(),
    });
    Ok(choices)
}

fn french_date(date: time::Date) -> String {
    format!(
        "{:02}/{:02}/{}",
        date.day(),
        u8::from(date.month()),
        date.year()
    )
}

/// `GET /decisions`.
pub(crate) async fn register_page(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Query(query): Query<RegisterQuery>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    member_only(&mut conn, community.id, &user).await?;
    let last_assembly = last_assembly(&mut conn, community.id).await?;
    let filters = filters_of(&query, last_assembly).ok_or(AppError::NotFound)?;
    let decisions = decisions(&mut conn, community.id, &filters).await?;
    let periods = period_choices(&mut conn, community.id, last_assembly).await?;
    let tags = sqlx::query_scalar!(
        r#"select distinct t.name::text as "name!"
           from tags t join subject_tags st on st.tag_id = t.id
           where t.community_id = $1
             and (exists (select 1 from polls p
                          where p.subject_id = st.subject_id and p.status = 'certified')
                  or exists (select 1 from outside_decisions o
                             where o.subject_id = st.subject_id))
           order by 1"#,
        community.id as CommunityId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let period_label = match filters.period {
        Period::SinceAssembly(date) => format!("depuis la dernière AG ({})", french_date(date)),
        Period::Year(year) => format!("en {year}"),
        Period::All => "depuis le début".to_owned(),
    };
    let is_cs =
        crate::auth::cs_member::has_cs_mandate(&mut *conn, community.id, user.membership_id)
            .await
            .map_err(AppError::internal)?;
    let page = RegisterPage {
        layout: Layout::member(&community, &user, is_cs, Section::Decisions),
        decisions,
        outcome: filters.outcome.param(),
        period: filters.period.param(),
        tag: filters.tag.clone().unwrap_or_default(),
        periods,
        tags,
        export_query: filters.query(),
        period_label,
        is_cs,
    };
    Ok(Html(page.render().map_err(AppError::internal)?).into_response())
}

/// `GET /decisions.csv`: the decisions the same filters show, for a
/// spreadsheet.
pub(crate) async fn register_csv(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Query(query): Query<RegisterQuery>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    member_only(&mut conn, community.id, &user).await?;
    let last_assembly = last_assembly(&mut conn, community.id).await?;
    let filters = filters_of(&query, last_assembly).ok_or(AppError::NotFound)?;
    let decisions = decisions(&mut conn, community.id, &filters).await?;
    let body = csv_of(&decisions).map_err(AppError::internal)?;
    Ok((
        [
            (CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                CONTENT_DISPOSITION,
                "attachment; filename=\"registre-des-decisions.csv\"",
            ),
        ],
        body,
    )
        .into_response())
}

const CSV_HEADER: [&str; 15] = [
    "Date",
    "Sujet",
    "Proposition",
    "Issue",
    "Oui (tantièmes)",
    "Non (tantièmes)",
    "Abstention (tantièmes)",
    "Participation (% des tantièmes)",
    "Foyers votants",
    "Foyers appelés",
    "Étiquettes",
    "Transmise au Syndic",
    "Prise en compte",
    "Réalisée",
    "Source (décision prise hors application)",
];

/// The decisions as CSV, as spreadsheets in France expect it: `;`, CRLF,
/// and a byte order mark so the accents survive.
fn csv_of(decisions: &[Decision]) -> Result<String, csv::Error> {
    let mut writer = csv::WriterBuilder::new()
        .delimiter(b';')
        .terminator(csv::Terminator::CRLF)
        .from_writer(Vec::new());
    writer.write_record(CSV_HEADER)?;
    for decision in decisions {
        let figure =
            |pick: fn(&Votes) -> String| decision.votes.as_ref().map(pick).unwrap_or_default();
        writer.write_record([
            decision.decided_on.clone(),
            spreadsheet_safe(&decision.title),
            spreadsheet_safe(&decision.proposal.join("\n\n")),
            decision.outcome_label().to_owned(),
            figure(|votes| votes.yes.to_string()),
            figure(|votes| votes.no.to_string()),
            figure(|votes| votes.abstain.to_string()),
            figure(|votes| votes.turnout_percent.to_string()),
            figure(|votes| votes.voters.to_string()),
            figure(|votes| votes.electors.to_string()),
            spreadsheet_safe(&decision.tags.join(", ")),
            decision.handed_on.clone().unwrap_or_default(),
            decision.acknowledged_on.clone().unwrap_or_default(),
            decision.done_on.clone().unwrap_or_default(),
            spreadsheet_safe(decision.source.as_deref().unwrap_or_default()),
        ])?;
    }
    let bytes = writer
        .into_inner()
        .map_err(|error| csv::Error::from(error.into_error()))?;
    Ok(format!("\u{feff}{}", String::from_utf8_lossy(&bytes)))
}

/// `text`, unable to run as a formula in a spreadsheet: one starting with
/// `=`, `+`, `-`, `@`, a tab or a carriage return is prefixed with `'`.
fn spreadsheet_safe(text: &str) -> String {
    if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn the_default_period_is_since_the_last_assembly_when_there_is_one() {
        let assembly = date!(2026 - 03 - 06);
        assert_eq!(
            Period::from_param(None, Some(assembly)),
            Some(Period::SinceAssembly(assembly))
        );
        assert_eq!(Period::from_param(None, None), Some(Period::All));
        assert_eq!(
            Period::from_param(Some("2025"), None),
            Some(Period::Year(2025))
        );
        assert_eq!(Period::from_param(Some("abc"), None), None);
        assert_eq!(Period::from_param(Some("1850"), None), None);
    }

    #[test]
    fn a_year_spans_from_its_first_day_to_the_next_years() {
        assert_eq!(
            Period::Year(2026).bounds(),
            (Some(date!(2026 - 01 - 01)), Some(date!(2027 - 01 - 01)))
        );
    }

    #[test]
    fn no_cell_starts_a_formula() {
        assert_eq!(spreadsheet_safe("=SUM(A1)"), "'=SUM(A1)");
        assert_eq!(spreadsheet_safe("-2"), "'-2");
        assert_eq!(spreadsheet_safe("Interphone"), "Interphone");
    }
}
