use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use lookout::alert::Alerting;
use lookout::alert::dispatch::Dispatcher;
use lookout::config::{self, Config, ProcessEnv};
use lookout::{api, config_reference, db, fetch, healthcheck, logging, worker};

#[derive(Parser)]
#[command(
    name = "lookout",
    version,
    about = "Watch websites and record when they change"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the HTTP API. Applies pending migrations first.
    Serve,
    /// Run the scheduler and check watches. Never migrates.
    Worker,
    /// Apply pending database migrations and exit. Safe to run repeatedly.
    Migrate,
    /// GET a URL and exit 0 on a 2xx response, 1 otherwise.
    Healthcheck {
        #[arg(long, default_value = healthcheck::DEFAULT_URL)]
        url: String,
        /// Seconds before giving up.
        #[arg(long, default_value_t = 5)]
        timeout: u64,
    },
    /// Show configuration information.
    Config {
        /// Print the Markdown reference of every environment variable.
        #[arg(long, required = true)]
        print_reference: bool,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    if let Command::Healthcheck { url, timeout } = &cli.command {
        return match healthcheck::check(url, Duration::from_secs(*timeout)).await {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => {
                eprintln!("unhealthy: non-2xx response from {url}");
                ExitCode::FAILURE
            }
            Err(e) => {
                eprintln!("unhealthy: {e}");
                ExitCode::FAILURE
            }
        };
    }

    if let Command::Config { .. } = &cli.command {
        print!("{}", config_reference::markdown());
        return ExitCode::SUCCESS;
    }

    match config::log_format(&ProcessEnv) {
        Ok(format) => logging::init(format),
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    }

    match run(cli.command).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "fatal");
            ExitCode::FAILURE
        }
    }
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

async fn run(command: Command) -> Result<(), BoxError> {
    let config = Config::from_env()?;
    match command {
        Command::Serve => serve(config).await,
        Command::Worker => run_worker(config).await,
        Command::Migrate => {
            let pool = connect(&config, 2).await?;
            db::migrate(&pool).await?;
            tracing::info!("migrations applied");
            Ok(())
        }
        Command::Healthcheck { .. } | Command::Config { .. } => {
            unreachable!("handled before config is loaded")
        }
    }
}

async fn connect(config: &Config, max: u32) -> Result<sqlx::PgPool, BoxError> {
    // The sqlx error never includes the URL, so it is safe to log.
    db::connect(&config.database_url, max)
        .await
        .map_err(|e| format!("could not connect to the database: {e}").into())
}

async fn serve(config: Config) -> Result<(), BoxError> {
    let pool = connect(&config, 10).await?;
    db::migrate(&pool).await?;
    reencrypt_after_rotation(&config, &pool).await?;
    // Previews make one attempt: a person is waiting for the answer.
    let preview_fetcher = fetch::Fetcher::new(
        &config::FetchConfig {
            attempts: 1,
            ..config.fetch.clone()
        },
        config.ssrf.clone(),
    )?;
    let state = api::AppState {
        pool,
        max_page_size: config.api_max_page_size,
        previewer: api::preview::Previewer::new(preview_fetcher, config.analysis.clone()),
        alerting: Alerting::from_config(&config)?,
        data: config.data.clone(),
    };
    let app = api::router(state, config.cors_origins.clone());
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    tracing::info!(bind = %config.bind, version = env!("CARGO_PKG_VERSION"), "api listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn run_worker(config: Config) -> Result<(), BoxError> {
    let pool = connect(&config, config.worker.concurrency as u32 + 2).await?;
    let fetcher = fetch::Fetcher::new(&config.fetch, config.ssrf.clone())?;
    let dispatcher = Dispatcher::new(
        pool.clone(),
        Alerting::from_config(&config)?,
        config.alerts.clone(),
    );
    // One shutdown signal stops both loops; each finishes its work in flight.
    let (stop, stopped) = tokio::sync::watch::channel(());
    let wait = |mut rx: tokio::sync::watch::Receiver<()>| async move {
        let _ = rx.changed().await;
    };
    let pruner =
        worker::Worker::run_pruner(pool.clone(), config.data.clone(), wait(stopped.clone()));
    let checks = worker::Worker::new(
        pool,
        fetcher,
        config.worker.clone(),
        worker::check::Context {
            analysis: config.analysis.clone(),
            data: config.data.clone(),
            keys: config.secret_keys.clone(),
        },
    )
    .run(wait(stopped.clone()));
    let alerts = dispatcher.run(wait(stopped));
    let signal = async move {
        shutdown_signal().await;
        let _ = stop.send(());
    };
    tokio::join!(checks, alerts, pruner, signal);
    Ok(())
}

/// While `LOOKOUT_SECRET_KEY_PREVIOUS` is set, re-encrypt channel secrets
/// with the current key on start, so the previous key can then be removed.
async fn reencrypt_after_rotation(config: &Config, pool: &sqlx::PgPool) -> Result<(), BoxError> {
    let Some(keys) = config.secret_keys.as_ref().filter(|k| k.previous.is_some()) else {
        return Ok(());
    };
    let n = db::channels::reencrypt_secrets(pool, keys).await?;
    tracing::info!(
        channels = n,
        "channel secrets re-encrypted with LOOKOUT_SECRET_KEY; LOOKOUT_SECRET_KEY_PREVIOUS can now be removed"
    );
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutdown signal received");
}
