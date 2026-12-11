use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use lookout::alert::Alerting;
use lookout::alert::dispatch::Dispatcher;
use lookout::config::{self, Config, ProcessEnv};
use lookout::{api, db, fetch, healthcheck, logging, worker};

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
    /// Set a user's password from stdin, end their sessions and lift any
    /// sign-in lockout. For when an owner is locked out.
    ResetPassword {
        #[arg(long)]
        email: String,
    },
    /// GET a URL and exit 0 on a 2xx response, 1 otherwise.
    Healthcheck {
        #[arg(long, default_value = healthcheck::DEFAULT_URL)]
        url: String,
        /// Seconds before giving up.
        #[arg(long, default_value_t = 5)]
        timeout: u64,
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
        Command::ResetPassword { email } => reset_password(&config, &email).await,
        Command::Healthcheck { .. } => unreachable!("handled before config is loaded"),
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
        auth: config.auth.clone(),
    };
    warn_if_auth_off(&config);
    tokio::task::spawn_blocking(lookout::auth::warm_up);
    let app = api::router(state, config.cors_origins.clone())
        .into_make_service_with_connect_info::<std::net::SocketAddr>();
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    tracing::info!(bind = %config.bind, version = env!("CARGO_PKG_VERSION"), "api listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn reset_password(config: &Config, email: &str) -> Result<(), BoxError> {
    let mut password = String::new();
    std::io::stdin().read_line(&mut password)?;
    let password = password.trim_end_matches(['\n', '\r']);
    lookout::auth::validate_password(password).map_err(|e| format!("password {e}"))?;
    let pool = connect(config, 2).await?;
    let user = db::auth::credentials_by_email(&pool, email)
        .await?
        .ok_or_else(|| format!("no user with email {email}"))?;
    let hash = lookout::auth::hash_password(password).await;
    db::auth::set_password(&pool, user.id, &hash, None).await?;
    db::auth::clear_failures(&pool, &lookout::auth::email_key(email)).await?;
    tracing::info!(user_id = %user.id, "password reset from the command line");
    Ok(())
}

fn warn_if_auth_off(config: &Config) {
    if config.auth.mode == lookout::auth::AuthMode::None {
        tracing::warn!(
            bind = %config.bind,
            allow_insecure = config.allow_insecure,
            "AUTHENTICATION IS OFF (LOOKOUT_AUTH_MODE=none): anyone who can reach this \
             instance can read and change everything. Only run it like this on localhost \
             or a trusted network"
        );
    }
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
    let checks = worker::Worker::new(
        pool,
        fetcher,
        config.worker.clone(),
        config.analysis.clone(),
    )
    .run(wait(stopped.clone()));
    let alerts = dispatcher.run(wait(stopped));
    let signal = async move {
        shutdown_signal().await;
        let _ = stop.send(());
    };
    tokio::join!(checks, alerts, signal);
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
