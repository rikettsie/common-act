//! Entry point of the common act binary.
//!
//! Commands:
//! - `serve` (default): run the web server.
//! - `migrate`: apply pending database migrations, then exit.
//! - `healthcheck`: exit with status 0 if the local server is healthy.

use anyhow::{Context, bail};
use common_act::app;
use common_act::config::Config;

const USAGE: &str = "usage: common-act [serve | migrate | healthcheck]";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let command = std::env::args().nth(1);
    let config = Config::from_env().context("invalid configuration")?;

    match command.as_deref() {
        None | Some("serve") => serve(config).await,
        Some("migrate") => migrate(config).await,
        Some("healthcheck") => {
            common_act::healthcheck::check(config.bind_addr).context("health check failed")
        }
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
    let state = app::AppState {
        db,
        base_domain: config.base_domain.clone(),
    };
    app::serve(listener, app::router(state), shutdown)
        .await
        .context("server error")?;
    tracing::info!("server stopped");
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
