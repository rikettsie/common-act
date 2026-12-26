//! Entry point of the Common Act binary. Run `common-act --help` for the
//! list of commands; without a command, the web server starts.

use std::sync::Arc;

use anyhow::Context;
use clap::{Parser, Subcommand};
use common_act::admin::community::{CreationOutcome, FirstCsMember, NewCommunity};
use common_act::admin::data_controller::DataController;
use common_act::admin::subdomain::Location;
use common_act::admin::{self, ErasureOutcome, GrantOutcome, PersonName, RevokeOutcome};
use common_act::app;
use common_act::config::Config;
use common_act::jobs::runner::AppJobRunner;
use common_act::jobs::sweeper::run_sweeper;
use common_act::jobs::worker::{WorkerSettings, run_worker};
use common_act::links::Links;
use common_act::mail::Mailer;
use common_act::mail::smtp::SmtpMailer;
use common_act::mail::templates::{Footer, FooterKind, test_email};
use common_act::monitoring::{self, AlertChannel};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Common Act: help co-owners decide together and see their decisions through.
#[derive(Debug, Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the web server, job workers and sweeper (the default).
    Serve,
    /// Apply pending database migrations, then exit.
    Migrate,
    /// Exit with status 0 if the local server is healthy.
    Healthcheck,
    /// Send a test email directly (no queue), to check SMTP settings and deliverability.
    SendTestEmail {
        /// Recipient address.
        address: String,
    },
    /// Platform administration (alpha phase).
    #[command(subcommand)]
    Admin(AdminCommand),
}

#[derive(Debug, Subcommand)]
enum AdminCommand {
    /// Make someone a platform administrator (creates the account if needed).
    Grant {
        /// Their email address.
        email: String,
        /// First name, required if the account does not exist yet.
        #[arg(long, requires = "last_name")]
        first_name: Option<String>,
        /// Last name, required if the account does not exist yet.
        #[arg(long, requires = "first_name")]
        last_name: Option<String>,
    },
    /// Remove someone from the platform administrators.
    Revoke {
        /// Their email address.
        email: String,
    },
    /// Open a community with its first CS member. Shows a preview unless --yes is given.
    CreateCommunity(Box<CreateCommunityArgs>),
    /// Show the job queue, recent dead jobs, the last sweep and backup.
    Status,
    /// Exit with an error if something is wrong (sweeper late, jobs dying,
    /// retrying or stalled): run by the server's heartbeat timer.
    Check,
    /// Record a successful backup (run by ops/backup.sh).
    BackupDone,
    /// Erase someone's account on a request received by email (GDPR): their
    /// data is anonymized, their votes stay. Shows a preview unless --yes.
    Anonymize {
        /// Their email address.
        email: String,
        /// Email address of the platform administrator doing it.
        #[arg(long = "as")]
        acting_admin: String,
        /// Erase it (without this flag, only a preview is shown).
        #[arg(long)]
        yes: bool,
    },
    /// Set the platform's publisher, shown on the legal notice and the home
    /// page. Shows a preview unless --yes.
    SetPublisher(Box<SetPublisherArgs>),
    /// Pause a community: it sends no email but login links, and can be read
    /// but not changed. Shows a preview unless --yes.
    SuspendCommunity {
        /// The community's subdomain.
        #[arg(long)]
        community: String,
        /// Email address of the platform administrator doing it.
        #[arg(long = "as")]
        acting_admin: String,
        /// Pause it (without this flag, only a preview is shown).
        #[arg(long)]
        yes: bool,
    },
    /// Resume a paused community, giving its open polls the days of the
    /// pause back. Shows a preview unless --yes.
    ResumeCommunity {
        /// The community's subdomain.
        #[arg(long)]
        community: String,
        /// Email address of the platform administrator doing it.
        #[arg(long = "as")]
        acting_admin: String,
        /// Resume it (without this flag, only a preview is shown).
        #[arg(long)]
        yes: bool,
    },
    /// Name the person who answers for a community's personal data (GDPR),
    /// shown in invitations and on the privacy notice.
    SetDataController {
        /// The community's subdomain.
        #[arg(long)]
        community: String,
        /// How they are named, e.g. "Paul Président, président du conseil syndical".
        #[arg(long)]
        name: String,
        /// Where people send their requests about their data.
        #[arg(long)]
        email: String,
        /// Email address of the platform administrator doing it.
        #[arg(long = "as")]
        acting_admin: String,
    },
}

#[derive(Debug, clap::Args)]
struct SetPublisherArgs {
    /// A person's name, or an association's.
    #[arg(long)]
    name: String,
    /// Its address, or an association's registered office.
    #[arg(long)]
    address: Option<String>,
    /// An association's RNA number (W followed by 9 digits).
    #[arg(long)]
    rna: Option<String>,
    /// The director of publication: a person.
    #[arg(long)]
    director: String,
    /// The contact address shown on the site.
    #[arg(long)]
    email: String,
    /// The host, as the legal notice must name it: name, address and phone.
    #[arg(long)]
    host: String,
    /// A technical provider, as the privacy notices name it, e.g.
    /// "Scaleway, en France : l'envoi des e-mails"; repeat for each.
    #[arg(long = "processor")]
    processors: Vec<String>,
    /// Email address of the platform administrator doing it.
    #[arg(long = "as")]
    acting_admin: String,
    /// Save it (without this flag, only a preview is shown).
    #[arg(long)]
    yes: bool,
}

#[derive(Debug, clap::Args)]
struct CreateCommunityArgs {
    /// Display name, e.g. "Résidence Les Tilleuls".
    #[arg(long)]
    name: String,
    /// Street address, e.g. "12 rue des Tilleuls".
    #[arg(long)]
    address: String,
    /// City.
    #[arg(long)]
    city: String,
    /// Postcode.
    #[arg(long)]
    postcode: String,
    /// Subdomain to use instead of the suggested one.
    #[arg(long)]
    subdomain: Option<String>,
    /// Email address of the first CS member.
    #[arg(long)]
    cs_email: String,
    /// First name of the first CS member.
    #[arg(long)]
    cs_first_name: String,
    /// Last name of the first CS member.
    #[arg(long)]
    cs_last_name: String,
    /// Date (YYYY-MM-DD) of the general assembly that designated them.
    #[arg(long, value_parser = parse_date)]
    cs_ag_date: time::Date,
    /// Email address of the platform administrator doing it.
    #[arg(long = "as")]
    acting_admin: String,
    /// Create it (without this flag, only a preview is shown).
    #[arg(long)]
    yes: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = Config::from_env().context("invalid configuration")?;

    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(config).await,
        Command::Migrate => migrate(config).await,
        Command::Healthcheck => {
            common_act::healthcheck::check(config.bind_addr).context("health check failed")
        }
        Command::SendTestEmail { address } => send_test_email(config, &address).await,
        Command::Admin(command) => admin(config, command).await,
    }
}

async fn admin(config: Config, command: AdminCommand) -> anyhow::Result<()> {
    let db = common_act::database::connect(&config)
        .await
        .context("cannot connect to the database")?;
    match command {
        AdminCommand::Grant {
            email,
            first_name,
            last_name,
        } => {
            let name = first_name
                .zip(last_name)
                .map(|(first_name, last_name)| PersonName {
                    first_name,
                    last_name,
                });
            let outcome = admin::grant(&db, &parse_email(&email)?, name.as_ref()).await?;
            match outcome {
                GrantOutcome::Granted => println!("{email} is now a platform administrator"),
                GrantOutcome::AlreadyAdmin => {
                    println!("{email} already was a platform administrator");
                }
            }
        }
        AdminCommand::Revoke { email } => match admin::revoke(&db, &parse_email(&email)?).await? {
            RevokeOutcome::Revoked => println!("{email} is no longer a platform administrator"),
            RevokeOutcome::WasNotAdmin => println!("{email} was not a platform administrator"),
        },
        AdminCommand::CreateCommunity(args) => create_community(&db, &config, *args).await?,
        AdminCommand::Status => {
            println!(
                "{}",
                monitoring::status(&db, time::OffsetDateTime::now_utc()).await?
            );
        }
        AdminCommand::Check => {
            let problems = monitoring::check(&db, time::OffsetDateTime::now_utc()).await?;
            if !problems.is_empty() {
                let listed: Vec<String> = problems.iter().map(ToString::to_string).collect();
                anyhow::bail!("{}", listed.join("; "));
            }
            println!("all well");
        }
        AdminCommand::BackupDone => {
            let mut conn = db.acquire().await?;
            monitoring::record_heartbeat(
                &mut conn,
                monitoring::Heartbeat::Backup,
                time::OffsetDateTime::now_utc(),
            )
            .await?;
            println!("backup recorded");
        }
        AdminCommand::Anonymize {
            email,
            acting_admin,
            yes,
        } => {
            let address = parse_email(&email)?;
            if yes {
                match admin::erase_account(&db, &address, &parse_email(&acting_admin)?).await? {
                    ErasureOutcome::Erased { memberships } => {
                        println!("account of {email} erased ({memberships} memberships retired)");
                    }
                    ErasureOutcome::NoSuchAccount => println!("no account uses {email}"),
                }
            } else {
                match admin::erasure_preview(&db, &address).await? {
                    Some(count) => println!(
                        "would erase the account of {email} and retire {count} memberships; \
                         run again with --yes to do it"
                    ),
                    None => println!("no account uses {email}"),
                }
            }
        }
        AdminCommand::SetPublisher(args) => {
            let publisher = admin::publisher::Publisher {
                name: args.name,
                address: args.address,
                rna: args.rna,
                director: args.director,
                email: parse_email(&args.email)?,
                host: args.host,
                processors: args.processors,
            };
            if args.yes {
                admin::publisher::set_publisher(&db, &publisher, &parse_email(&args.acting_admin)?)
                    .await?;
                println!("publisher set to {}", publisher.name);
            } else {
                let current = admin::publisher::current_publisher(&db).await?;
                match current {
                    Some(current) => println!("current publisher:\n{current}\n"),
                    None => println!("current publisher: none yet\n"),
                }
                println!("new publisher:\n{publisher}\n");
                println!("run again with --yes to save it");
            }
        }
        AdminCommand::SuspendCommunity {
            community,
            acting_admin,
            yes,
        } => {
            let state = admin::pause::pause_state(&db, &community).await?;
            if yes {
                admin::pause::suspend_community(&db, &community, &parse_email(&acting_admin)?)
                    .await?;
                println!("{community} ({}) is paused", state.name);
            } else {
                match state.paused_since {
                    Some(since) => println!(
                        "{community} ({}) is already paused since {}",
                        state.name,
                        utc_minute(since)
                    ),
                    None => println!(
                        "{community} ({}) is active. Paused, it sends no email but login links, \
                         its polls do not close, and its pages can be read but not changed.\n\
                         run again with --yes to pause it",
                        state.name
                    ),
                }
            }
        }
        AdminCommand::ResumeCommunity {
            community,
            acting_admin,
            yes,
        } => {
            let state = admin::pause::pause_state(&db, &community).await?;
            if yes {
                let outcome =
                    admin::pause::resume_community(&db, &community, &parse_email(&acting_admin)?)
                        .await?;
                println!(
                    "{community} ({}) is active again; {} open polls got {} more days",
                    state.name, outcome.polls_extended, outcome.days_given_back
                );
            } else {
                match state.paused_since {
                    Some(since) => println!(
                        "{community} ({}) is paused since {}. Resumed, its open polls get \
                         the days of the pause back.\nrun again with --yes to resume it",
                        state.name,
                        utc_minute(since)
                    ),
                    None => println!("{community} ({}) is not paused", state.name),
                }
            }
        }
        AdminCommand::SetDataController {
            community,
            name,
            email,
            acting_admin,
        } => {
            let controller = DataController {
                name,
                email: parse_email(&email)?,
            };
            admin::data_controller::set_data_controller(
                &db,
                &community,
                &controller,
                &parse_email(&acting_admin)?,
            )
            .await?;
            println!("data controller of {community} set to {}", controller.name);
        }
    }
    Ok(())
}

async fn create_community(
    db: &sqlx::PgPool,
    config: &Config,
    args: CreateCommunityArgs,
) -> anyhow::Result<()> {
    let input = NewCommunity {
        name: args.name.clone(),
        street: args.address,
        location: Location {
            city: args.city,
            postcode: args.postcode,
        },
        subdomain: args.subdomain,
        first_cs_member: FirstCsMember {
            email: parse_email(&args.cs_email)?,
            name: PersonName {
                first_name: args.cs_first_name.clone(),
                last_name: args.cs_last_name.clone(),
            },
            ag_date: args.cs_ag_date,
        },
        acting_admin: parse_email(&args.acting_admin)?,
    };
    let today = time::OffsetDateTime::now_utc().date();
    let outcome = admin::community::create_community(db, &input, today, args.yes).await?;
    let plan = match &outcome {
        CreationOutcome::Preview(plan) => plan,
        CreationOutcome::Created(created) => &created.plan,
    };
    let url = format!("https://{}.{}", plan.subdomain, config.base_domain.as_str());
    println!("community:       {}", args.name);
    println!("address:         {}", plan.address);
    println!("subdomain:       {} ({url})", plan.subdomain);
    println!(
        "first CS member: {} {} <{}>, designated by the general assembly of {}",
        args.cs_first_name, args.cs_last_name, args.cs_email, args.cs_ag_date
    );
    match outcome {
        CreationOutcome::Preview(_) => {
            println!("\nPreview only: nothing was written. Run again with --yes to create it.");
        }
        CreationOutcome::Created(created) => {
            println!(
                "\nCreated. Community id: {}, CS membership id: {}",
                created.community, created.cs_membership
            );
        }
    }
    Ok(())
}

fn parse_date(date: &str) -> Result<time::Date, String> {
    time::Date::parse(
        date,
        time::macros::format_description!("[year]-[month]-[day]"),
    )
    .map_err(|_| format!("{date:?} is not a date in the YYYY-MM-DD format"))
}

fn parse_email(email: &str) -> anyhow::Result<lettre::Address> {
    email
        .parse()
        .with_context(|| format!("{email:?} is not an email address"))
}

/// Where the operator's alerts go, if `ALERT_TO` is set: through
/// `ALERT_SMTP_URL`, or the application's SMTP server.
fn alert_channel(config: &Config) -> anyhow::Result<Option<AlertChannel<SmtpMailer>>> {
    let Some(to) = config.alert_to.clone() else {
        tracing::warn!("ALERT_TO is not set: operator alerts are only logged");
        return Ok(None);
    };
    let mailer = SmtpMailer::new(
        config.alert_smtp_url.as_ref().unwrap_or(&config.smtp_url),
        config
            .alert_from
            .clone()
            .unwrap_or_else(|| config.mail_from_address.clone()),
    )
    .context("invalid SMTP settings for alerts")?
    .delivering_to_test_domains(config.deliver_to_test_domains);
    Ok(Some(AlertChannel {
        mailer: Arc::new(mailer),
        to: lettre::message::Mailbox::new(None, to),
    }))
}

async fn serve(config: Config) -> anyhow::Result<()> {
    common_act::telemetry::init(config.log_format).context("cannot initialize logging")?;
    app::set_source_code_url(config.source_code_url.clone());

    let db = common_act::database::connect(&config)
        .await
        .context("cannot connect to the database")?;

    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("cannot listen on {}", config.bind_addr))?;
    tracing::info!(addr = %config.bind_addr, version = app::APP_VERSION, "server started");

    let shutdown = common_act::shutdown::on_termination_signal();
    let mailer = SmtpMailer::new(&config.smtp_url, config.mail_from_address.clone())
        .context("invalid SMTP settings")?
        .delivering_to_test_domains(config.deliver_to_test_domains);
    let runner = Arc::new(
        AppJobRunner::new(db.clone(), Arc::new(mailer), Links::from_config(&config))
            .with_feedback_to(
                config
                    .feedback_to
                    .clone()
                    .or_else(|| config.alert_to.clone())
                    .map(|address| lettre::message::Mailbox::new(None, address)),
            ),
    );
    let storage = common_act::storage::DiskStorage::new(&config.attachments_dir);
    let background = spawn_background_tasks(
        &db,
        runner,
        Arc::new(storage.clone()),
        alert_channel(&config)?,
        config.job_workers,
        &shutdown,
    );

    let state = app::AppState::new(db, config.base_domain.clone())
        .with_storage(storage)
        .with_links(Links::from_config(&config));
    let served = app::serve(listener, app::router(state), shutdown.clone()).await;
    // Whatever stopped the server, background tasks stop with it.
    shutdown.cancel();
    for task in background {
        if let Err(error) = task.await {
            tracing::error!(%error, "background task failed");
        }
    }
    served.context("server error")?;
    tracing::info!("server stopped");
    Ok(())
}

/// Starts the job workers and the sweeper; they stop when `shutdown` is cancelled.
fn spawn_background_tasks(
    db: &sqlx::PgPool,
    runner: Arc<AppJobRunner<SmtpMailer>>,
    storage: Arc<common_act::storage::DiskStorage>,
    alerts: Option<AlertChannel<SmtpMailer>>,
    workers: usize,
    shutdown: &CancellationToken,
) -> Vec<JoinHandle<()>> {
    let mut tasks: Vec<JoinHandle<()>> = (1..=workers)
        .map(|n| {
            tokio::spawn(run_worker(
                db.clone(),
                Arc::clone(&runner),
                format!("worker-{n}-{}", std::process::id()),
                WorkerSettings::default(),
                shutdown.clone(),
            ))
        })
        .collect();
    tasks.push(tokio::spawn(run_sweeper(
        db.clone(),
        storage,
        alerts,
        shutdown.clone(),
    )));
    tasks
}

async fn send_test_email(config: Config, address: &str) -> anyhow::Result<()> {
    let to = address
        .parse()
        .with_context(|| format!("{address:?} is not an email address"))?;
    let footer = Footer {
        kind: FooterKind::Platform,
        community_name: String::new(),
        privacy_url: String::new(),
    };
    let email = test_email(to, &footer).context("cannot render the test email")?;
    let mailer = SmtpMailer::new(&config.smtp_url, config.mail_from_address.clone())
        .context("invalid SMTP settings")?
        .delivering_to_test_domains(config.deliver_to_test_domains);
    mailer
        .send(&email)
        .await
        .context("the test email was not sent")?;
    println!("test email sent");
    Ok(())
}

async fn migrate(config: Config) -> anyhow::Result<()> {
    common_act::telemetry::init(config.log_format).context("cannot initialize logging")?;
    let db = common_act::database::connect(&config)
        .await
        .context("cannot connect to the database")?;
    common_act::database::migrate(&db)
        .await
        .context("migration failed")?;
    tracing::info!("migrations applied");
    Ok(())
}

/// `2026-12-26 17:04 UTC`, for the commands' previews.
fn utc_minute(at: time::OffsetDateTime) -> String {
    let at = at.to_offset(time::UtcOffset::UTC);
    format!("{} {:02}:{:02} UTC", at.date(), at.hour(), at.minute())
}
