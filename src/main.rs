//! Entry point of the common act server.

use anyhow::Context;
use common_act::app;
use common_act::config::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::from_env().context("invalid configuration")?;
    common_act::telemetry::init(config.log_format).context("cannot initialize logging")?;

    let db = common_act::database::connect(&config)
        .await
        .context("cannot connect to the database")?;

    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("cannot listen on {}", config.bind_addr))?;
    tracing::info!(addr = %config.bind_addr, version = app::APP_VERSION, "server started");

    let shutdown = common_act::shutdown::on_termination_signal();
    app::serve(listener, app::router(app::AppState { db }), shutdown)
        .await
        .context("server error")?;
    tracing::info!("server stopped");
    Ok(())
}
