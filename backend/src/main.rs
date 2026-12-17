use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use lookout::alert::Alerting;
use lookout::alert::dispatch::Dispatcher;
use lookout::config::{self, Config, ProcessEnv};
use lookout::{ai, api, config_reference, db, fetch, healthcheck, logging, metrics, worker};
use tokio::sync::watch;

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
    /// Operator administration commands (e.g. `lookout admin reset-password`).
    Admin {
        #[command(subcommand)]
        command: AdminCommand,
    },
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

#[derive(Subcommand)]
enum AdminCommand {
    /// Set a user's password from stdin, end their sessions and lift any
    /// sign-in lockout. For when SMTP is not configured or an owner is locked out.
    ResetPassword {
        #[arg(long)]
        email: String,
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
        Command::ResetPassword { email }
        | Command::Admin {
            command: AdminCommand::ResetPassword { email },
        } => reset_password(&config, &email).await,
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

async fn serve(mut config: Config) -> Result<(), BoxError> {
    config.data.storage.init()?;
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
        ai: api::ai::AiInfo::from_full_config(&config)?,
        data: config.data.clone(),
        auth: config.auth.clone(),
    };
    warn_if_auth_off(&config);
    tokio::task::spawn_blocking(lookout::auth::warm_up);
    let metrics_pool = state.pool.clone();
    let app = api::router_with_limits(state, config.cors_origins.clone(), &config.api);
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    tracing::info!(
        bind = %config.bind,
        version = env!("CARGO_PKG_VERSION"),
        rate_limit_per_min = config.api.rate_limit_per_min,
        max_request_bytes = config.api.max_request_bytes,
        trusted_proxies = config.api.trusted_proxies.len(),
        "api listening"
    );
    let (stop, stopped) = watch::channel(false);
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(wait(stopped.clone()));
    let metrics = metrics::serve(&config.metrics, metrics_pool, wait(stopped.clone()));
    // Stop accepting on SIGTERM, then give open requests the grace period.
    let grace = config.shutdown_grace;
    let deadline = async move {
        wait(stopped).await;
        tokio::time::sleep(grace).await;
        tracing::warn!("requests still open after the grace period; exiting");
    };
    let signal = async move {
        shutdown_signal().await;
        let _ = stop.send(true);
        std::future::pending::<()>().await
    };
    let server = async { server.await.map_err(BoxError::from) };
    let metrics = async { metrics.await.map_err(BoxError::from) };
    tokio::select! {
        result = async { tokio::try_join!(server, metrics) } => { result?; }
        () = deadline => {}
        () = signal => {}
    }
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
    let ws = db::auth::user_primary_workspace(&pool, user.id).await?;
    db::auth::set_password(
        &pool,
        user.id,
        &hash,
        None,
        None,
        Some(db::auth::AuditWrite {
            actor: db::audit::Actor::system(ws, None, None),
            action: "auth.password_reset_cli",
            target_type: "user",
            target_id: Some(user.id),
            details: serde_json::json!({ "source": "cli" }),
        }),
    )
    .await?;
    db::auth::unlock(&pool, &lookout::auth::email_key(email)).await?;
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

/// Resolves once `rx` has seen `true` (or the sender is gone).
async fn wait(mut rx: watch::Receiver<bool>) {
    let _ = rx.wait_for(|stop| *stop).await;
}

async fn run_worker(mut config: Config) -> Result<(), BoxError> {
    config.data.storage.init()?;
    let body_storage = config.data.storage.body_storage();
    let screenshots = config.data.visual.screenshot_store(&config.data.storage)?;
    let browser = config.data.visual.browser_client()?;
    let pool = connect(&config, config.worker.concurrency as u32 + 2).await?;
    let fetcher = fetch::Fetcher::new(&config.fetch, config.ssrf.clone())?;
    let dispatcher = Dispatcher::new(
        pool.clone(),
        Alerting::from_config(&config)?,
        config.alerts.clone(),
    );
    // One shutdown signal stops every loop; each finishes its work in flight
    // (checks within LOOKOUT_SHUTDOWN_GRACE_SECS).
    let (stop, stopped) = watch::channel(false);
    let metrics = metrics::serve(&config.metrics, pool.clone(), wait(stopped.clone()));
    let runner = if config.ai.enabled() {
        let analyser = ai::from_config(&config.ai, &config.fetch.user_agent)?;
        Some(ai::runner::Runner::new(
            pool.clone(),
            analyser,
            config.ai.clone(),
            config.worker.tick,
        ))
    } else {
        // Nothing would ever pick these up.
        db::ai::cancel_pending(&pool, false).await?;
        None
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
            storage: body_storage,
            browser,
            screenshots,
        },
    )
    .run(wait(stopped.clone()));
    // AI runs on its own task so a slow provider (or a large diff being
    // redacted) never delays checks or alerts, and a panic there stays there.
    let analysis = runner.map(|r| tokio::spawn(r.run(wait(stopped.clone()))));
    let analysis = async move {
        if let Some(task) = analysis
            && let Err(e) = task.await
        {
            tracing::error!(error = %e, "AI analysis task failed");
        }
    };
    let alerts = dispatcher.run(wait(stopped));
    let signal = async move {
        shutdown_signal().await;
        let _ = stop.send(true);
    };
    let (_, _, _, _, _, metrics) = tokio::join!(checks, alerts, analysis, pruner, signal, metrics);
    metrics?;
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
        secrets = n,
        "channel secrets and watch request headers re-encrypted with LOOKOUT_SECRET_KEY; LOOKOUT_SECRET_KEY_PREVIOUS can now be removed"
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
