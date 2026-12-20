//! Entry point of the common act binary. Run `common-act --help` for the
//! list of commands; without a command, the web server starts.

use std::sync::Arc;

use anyhow::Context;
use clap::{Parser, Subcommand};
use common_act::admin::{self, GrantOutcome, PersonName, RevokeOutcome};
use common_act::app;
use common_act::config::Config;
use common_act::jobs::runner::AppJobRunner;
use common_act::jobs::sweeper::run_sweeper;
use common_act::jobs::worker::{WorkerSettings, run_worker};
use common_act::mail::Mailer;
use common_act::mail::smtp::SmtpMailer;
use common_act::mail::templates::{Footer, FooterKind, test_email};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// common act: help co-owners decide together and see their decisions through.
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
    }
    Ok(())
}

fn parse_email(email: &str) -> anyhow::Result<lettre::Address> {
    email
        .parse()
        .with_context(|| format!("{email:?} is not an email address"))
}

async fn serve(config: Config) -> anyhow::Result<()> {
    common_act::telemetry::init(config.log_format).context("cannot initialize logging")?;

    let db = common_act::database::connect(&config)
        .await
        .context("cannot connect to the database")?;

    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("cannot listen on {}", config.bind_addr))?;
    tracing::info!(addr = %config.bind_addr, version = app::APP_VERSION, "server started");

    let shutdown = common_act::shutdown::on_termination_signal();
    let background = spawn_background_tasks(&db, config.job_workers, &shutdown);

    let state = app::AppState {
        db,
        base_domain: config.base_domain.clone(),
    };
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
    workers: usize,
    shutdown: &CancellationToken,
) -> Vec<JoinHandle<()>> {
    let runner = Arc::new(AppJobRunner);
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
    tasks.push(tokio::spawn(run_sweeper(db.clone(), shutdown.clone())));
    tasks
}

async fn send_test_email(config: Config, address: &str) -> anyhow::Result<()> {
    let to = address
        .parse()
        .with_context(|| format!("{address:?} is not an email address"))?;
    let footer = Footer {
        kind: FooterKind::NoPersonalLinks,
        community_name: "la copropriété".to_owned(),
        privacy_url: format!(
            "https://{}/donnees-personnelles",
            config.base_domain.as_str()
        ),
    };
    let email = test_email(to, &footer).context("cannot render the test email")?;
    let mailer = SmtpMailer::new(&config.smtp_url, config.mail_from_address.clone())
        .context("invalid SMTP settings")?;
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
