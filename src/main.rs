//! Entry point of the common act binary.
//!
//! Commands:
//! - `serve` (default): run the web server.
//! - `migrate`: apply pending database migrations, then exit.
//! - `healthcheck`: exit with status 0 if the local server is healthy.
//! - `send-test-email <address>`: send a test email directly (no queue), to
//!   check the SMTP settings and deliverability.

use std::sync::Arc;

use anyhow::{Context, bail};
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

const USAGE: &str = "usage: common-act [serve | migrate | healthcheck | send-test-email <address>]";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    let config = Config::from_env().context("invalid configuration")?;

    match command.as_deref() {
        None | Some("serve") => serve(config).await,
        Some("migrate") => migrate(config).await,
        Some("healthcheck") => {
            common_act::healthcheck::check(config.bind_addr).context("health check failed")
        }
        Some("send-test-email") => send_test_email(config, args.next()).await,
        Some(other) => bail!("unknown command {other:?}\n{USAGE}"),
    }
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

async fn send_test_email(config: Config, address: Option<String>) -> anyhow::Result<()> {
    let Some(address) = address else {
        bail!("send-test-email needs a recipient address\n{USAGE}");
    };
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
