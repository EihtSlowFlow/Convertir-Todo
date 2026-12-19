use std::process::ExitCode;

use text_converter::server::{ServerConfig, serve};
use tracing::error;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = match ServerConfig::from_env() {
        Ok(cfg) => cfg,
        Err(err) => {
            error!("configuration error: {err}");
            return ExitCode::FAILURE;
        }
    };

    if let Err(err) = serve(config).await {
        error!("fatal server error: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

