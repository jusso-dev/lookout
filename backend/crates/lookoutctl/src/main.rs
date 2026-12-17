use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use futures_util::StreamExt;
use lookoutctl::client::ApiClient;
use lookoutctl::config::{self, OutputFormat, Overrides, ProcessEnv};
use lookoutctl::output::{render_json, render_table, truncate};
use reqwest::Method;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

#[derive(Parser)]
#[command(
    name = "lookoutctl",
    version,
    about = "Command-line client for the Lookout REST API"
)]
struct Cli {
    /// Lookout server base URL (overrides LOOKOUT_URL and config.toml).
    #[arg(long, global = true)]
    url: Option<String>,

    /// API bearer token (overrides LOOKOUT_TOKEN / LOOKOUT_TOKEN_FILE and config.toml).
    #[arg(long, global = true)]
    token: Option<String>,

    /// Path to config file (default: ~/.config/lookoutctl/config.toml).
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    /// Output format: table or json.
    #[arg(short = 'o', long, global = true, value_enum)]
    output: Option<CliOutput>,

    /// HTTP request timeout in seconds (default: 30).
    #[arg(long, global = true)]
    timeout: Option<u64>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliOutput {
    Table,
    Json,
}

impl From<CliOutput> for OutputFormat {
    fn from(value: CliOutput) -> Self {
        match value {
            CliOutput::Table => OutputFormat::Table,
            CliOutput::Json => OutputFormat::Json,
        }
    }
}

#[derive(Subcommand)]
enum Command {
    /// Manage monitored watches.
    Watch {
        #[command(subcommand)]
        action: WatchAction,
    },
    /// Inspect detected changes.
    Change {
        #[command(subcommand)]
        action: ChangeAction,
    },
    /// Stream a workspace export (JSON) to stdout or a file.
    Export(ExportArgs),
    /// Import watches, channels and tags from a file or stdin (`-`).
    Import(ImportArgs),
    /// Stream live workspace change events over SSE (/api/v1/events).
    Events(EventsArgs),
}

#[derive(Subcommand)]
enum WatchAction {
    /// List watches in the workspace.
    List(WatchListArgs),
    /// Add a new watch.
    Add(WatchAddArgs),
    /// Show details for a single watch (including its ETag).
    Get { id: Uuid },
    /// Delete a watch.
    #[command(visible_aliases = ["rm", "delete"])]
    Remove { id: Uuid },
    /// Queue an immediate check for a watch.
    Check { id: Uuid },
}

#[derive(Args)]
struct WatchListArgs {
    #[arg(long)]
    tag: Option<Uuid>,
    #[arg(long)]
    enabled: Option<bool>,
    #[arg(long, short = 'q')]
    query: Option<String>,
    #[arg(long)]
    sort: Option<String>,
    #[arg(long)]
    order: Option<String>,
    #[arg(long)]
    limit: Option<u32>,
    #[arg(long)]
    cursor: Option<String>,
    /// Fetch every page until next_cursor is null.
    #[arg(long)]
    all: bool,
}

#[derive(Args)]
struct WatchAddArgs {
    /// URL to monitor (http or https).
    #[arg(value_name = "URL")]
    target_url: String,
    /// Human-readable name (defaults to the host/path).
    #[arg(long)]
    name: Option<String>,
    /// Check interval in seconds (60 to 604800).
    #[arg(long, default_value_t = 3600)]
    interval: i64,
    /// Create the watch disabled.
    #[arg(long)]
    disabled: bool,
    /// Extraction mode: html, text or json.
    #[arg(long)]
    extract_mode: Option<String>,
    /// CSS include selector (repeatable).
    #[arg(long = "include")]
    include_selectors: Vec<String>,
    /// CSS exclude selector (repeatable).
    #[arg(long = "exclude")]
    exclude_selectors: Vec<String>,
    /// CSS ignore selector (repeatable).
    #[arg(long = "ignore")]
    ignore_selectors: Vec<String>,
    /// Optional Idempotency-Key header for safe retries.
    #[arg(long)]
    idempotency_key: Option<String>,
}

#[derive(Subcommand)]
enum ChangeAction {
    /// List detected changes.
    List(ChangeListArgs),
    /// Show full details and unified diff for one change.
    Show { id: Uuid },
}

#[derive(Args)]
struct ChangeListArgs {
    #[arg(long)]
    watch: Option<Uuid>,
    #[arg(long)]
    severity: Option<String>,
    #[arg(long)]
    reviewed: Option<bool>,
    #[arg(long)]
    since: Option<String>,
    #[arg(long)]
    until: Option<String>,
    #[arg(long)]
    sort: Option<String>,
    #[arg(long)]
    order: Option<String>,
    #[arg(long)]
    limit: Option<u32>,
    #[arg(long)]
    cursor: Option<String>,
}

#[derive(Args)]
struct ExportArgs {
    /// Sections to include: watches, channels, tags, settings, history (comma-separated or repeatable).
    #[arg(long, value_delimiter = ',')]
    include: Vec<String>,
    /// Write the export to a file instead of stdout.
    #[arg(long = "file", short = 'f')]
    file: Option<PathBuf>,
}

#[derive(Args)]
struct ImportArgs {
    /// File path to import, or `-` to read from stdin.
    file: String,
    /// Import format: lookout (default) or changedetection.
    #[arg(long, default_value = "lookout")]
    source: String,
    /// Conflict handling: skip (default), rename or overwrite.
    #[arg(long, default_value = "skip")]
    conflict: String,
    /// Validate and preview without writing changes.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Args)]
struct EventsArgs {
    /// Filter events to one watch.
    #[arg(long)]
    watch: Option<Uuid>,
    /// Filter events to one severity (none, low, medium, high, critical).
    #[arg(long)]
    severity: Option<String>,
    /// Resume strictly after this event sequence id.
    #[arg(long)]
    last_event_id: Option<String>,
    /// Stop after receiving this many change events (0 = stream indefinitely).
    #[arg(long, default_value_t = 0)]
    max_events: usize,
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let overrides = Overrides {
        config_path: cli.config,
        url: cli.url,
        token: cli.token,
        output: cli.output.map(OutputFormat::from),
        timeout_secs: cli.timeout,
    };
    let resolved = match config::resolve(&overrides, &ProcessEnv) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::FAILURE;
        }
    };
    for warn in &resolved.warnings {
        eprintln!("{warn}");
    }
    let client = match ApiClient::new(&resolved) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    match run(&client, resolved.output, cli.command).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

async fn run(client: &ApiClient, fmt: OutputFormat, command: Command) -> Result<(), String> {
    match command {
        Command::Watch { action } => run_watch(client, fmt, action).await,
        Command::Change { action } => run_change(client, fmt, action).await,
        Command::Export(args) => run_export(client, args).await,
        Command::Import(args) => run_import(client, fmt, args).await,
        Command::Events(args) => run_events(client, fmt, args).await,
    }
}

async fn run_watch(
    client: &ApiClient,
    fmt: OutputFormat,
    action: WatchAction,
) -> Result<(), String> {
    match action {
        WatchAction::List(args) => {
            let mut base_query: Vec<(&str, String)> = Vec::new();
            if let Some(tag) = args.tag {
                base_query.push(("tag", tag.to_string()));
            }
            if let Some(enabled) = args.enabled {
                base_query.push(("enabled", enabled.to_string()));
            }
            if let Some(q) = args.query {
                base_query.push(("q", q));
            }
            if let Some(sort) = args.sort {
                base_query.push(("sort", sort));
            }
            if let Some(order) = args.order {
                base_query.push(("order", order));
            }
            if let Some(limit) = args.limit {
                base_query.push(("limit", limit.to_string()));
            }

            let mut all_items = Vec::new();
            let mut cursor = args.cursor;
            let mut total;
            let mut last_next_cursor;

            loop {
                let mut query = base_query.clone();
                if let Some(c) = &cursor {
                    query.push(("cursor", c.clone()));
                }
                let (_, _, body) = client
                    .request_json(Method::GET, "/watches", &query, &[], None)
                    .await
                    .map_err(|e| e.to_string())?;
                total = body.get("total").cloned().unwrap_or(Value::Null);
                last_next_cursor = body.get("next_cursor").cloned().unwrap_or(Value::Null);
                if let Some(items) = body.get("items").and_then(Value::as_array) {
                    all_items.extend(items.iter().cloned());
                }
                if !args.all {
                    break;
                }
                match last_next_cursor.as_str() {
                    Some(next) if !next.is_empty() => cursor = Some(next.to_owned()),
                    _ => break,
                }
            }

            match fmt {
                OutputFormat::Json => {
                    let payload = json!({
                        "items": all_items,
                        "total": total,
                        "next_cursor": last_next_cursor,
                    });
                    print!("{}", render_json(&payload)?);
                }
                OutputFormat::Table => {
                    let rows: Vec<Vec<String>> = all_items
                        .iter()
                        .map(|w| {
                            vec![
                                str_field(w, "id"),
                                truncate(&str_field(w, "name"), 30),
                                truncate(&str_field(w, "url"), 45),
                                format!("{}s", int_field(w, "interval_secs")),
                                bool_field(w, "enabled"),
                                int_field(w, "unreviewed_count").to_string(),
                            ]
                        })
                        .collect();
                    print!(
                        "{}",
                        render_table(
                            &["ID", "NAME", "URL", "INTERVAL", "ENABLED", "UNREVIEWED"],
                            &rows
                        )
                    );
                }
            }
            Ok(())
        }
        WatchAction::Add(args) => {
            let mut body = Map::new();
            body.insert("url".into(), Value::String(args.target_url));
            body.insert("interval_secs".into(), json!(args.interval));
            if let Some(name) = args.name {
                body.insert("name".into(), Value::String(name));
            }
            if args.disabled {
                body.insert("enabled".into(), Value::Bool(false));
            }
            if let Some(mode) = args.extract_mode {
                body.insert("extract_mode".into(), Value::String(mode));
            }
            if !args.include_selectors.is_empty() {
                body.insert("include_selectors".into(), json!(args.include_selectors));
            }
            if !args.exclude_selectors.is_empty() {
                body.insert("exclude_selectors".into(), json!(args.exclude_selectors));
            }
            if !args.ignore_selectors.is_empty() {
                body.insert("ignore_selectors".into(), json!(args.ignore_selectors));
            }
            let mut extra = Vec::new();
            if let Some(key) = args.idempotency_key.as_deref() {
                extra.push(("idempotency-key", key));
            }
            let (_, headers, watch) = client
                .request_json(
                    Method::POST,
                    "/watches",
                    &[],
                    &extra,
                    Some(&Value::Object(body)),
                )
                .await
                .map_err(|e| e.to_string())?;
            let etag = headers
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("-");
            match fmt {
                OutputFormat::Json => print!("{}", render_json(&watch)?),
                OutputFormat::Table => {
                    let rows = vec![vec![
                        str_field(&watch, "id"),
                        truncate(&str_field(&watch, "name"), 30),
                        truncate(&str_field(&watch, "url"), 45),
                        bool_field(&watch, "enabled"),
                        etag.to_owned(),
                    ]];
                    print!(
                        "{}",
                        render_table(&["ID", "NAME", "URL", "ENABLED", "ETAG"], &rows)
                    );
                }
            }
            Ok(())
        }
        WatchAction::Get { id } => {
            let (_, headers, watch) = client
                .request_json(Method::GET, &format!("/watches/{id}"), &[], &[], None)
                .await
                .map_err(|e| e.to_string())?;
            let etag = headers
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("-");
            match fmt {
                OutputFormat::Json => print!("{}", render_json(&watch)?),
                OutputFormat::Table => {
                    let rows = vec![
                        vec!["ID".into(), str_field(&watch, "id")],
                        vec!["NAME".into(), str_field(&watch, "name")],
                        vec!["URL".into(), str_field(&watch, "url")],
                        vec!["ENABLED".into(), bool_field(&watch, "enabled")],
                        vec![
                            "INTERVAL".into(),
                            format!("{}s", int_field(&watch, "interval_secs")),
                        ],
                        vec!["ETAG".into(), etag.to_owned()],
                        vec![
                            "LAST_CHECKED".into(),
                            opt_str_field(&watch, "last_checked_at"),
                        ],
                        vec!["NEXT_CHECK".into(), opt_str_field(&watch, "next_check_at")],
                        vec![
                            "UNREVIEWED".into(),
                            int_field(&watch, "unreviewed_count").to_string(),
                        ],
                    ];
                    print!("{}", render_table(&["FIELD", "VALUE"], &rows));
                }
            }
            Ok(())
        }
        WatchAction::Remove { id } => {
            client
                .request_json(Method::DELETE, &format!("/watches/{id}"), &[], &[], None)
                .await
                .map_err(|e| e.to_string())?;
            match fmt {
                OutputFormat::Json => {
                    print!("{}", render_json(&json!({ "id": id, "deleted": true }))?);
                }
                OutputFormat::Table => {
                    println!("Removed watch {id}");
                }
            }
            Ok(())
        }
        WatchAction::Check { id } => {
            client
                .request_json(
                    Method::POST,
                    &format!("/watches/{id}/check"),
                    &[],
                    &[],
                    None,
                )
                .await
                .map_err(|e| e.to_string())?;
            match fmt {
                OutputFormat::Json => {
                    print!("{}", render_json(&json!({ "id": id, "queued": true }))?);
                }
                OutputFormat::Table => {
                    println!("Queued check for watch {id}");
                }
            }
            Ok(())
        }
    }
}

async fn run_change(
    client: &ApiClient,
    fmt: OutputFormat,
    action: ChangeAction,
) -> Result<(), String> {
    match action {
        ChangeAction::List(args) => {
            let mut query: Vec<(&str, String)> = Vec::new();
            if let Some(watch_id) = args.watch {
                query.push(("watch_id", watch_id.to_string()));
            }
            if let Some(severity) = args.severity {
                query.push(("severity", severity));
            }
            if let Some(reviewed) = args.reviewed {
                query.push(("reviewed", reviewed.to_string()));
            }
            if let Some(since) = args.since {
                query.push(("since", since));
            }
            if let Some(until) = args.until {
                query.push(("until", until));
            }
            if let Some(sort) = args.sort {
                query.push(("sort", sort));
            }
            if let Some(order) = args.order {
                query.push(("order", order));
            }
            if let Some(limit) = args.limit {
                query.push(("limit", limit.to_string()));
            }
            if let Some(cursor) = args.cursor {
                query.push(("cursor", cursor));
            }
            let (_, _, body) = client
                .request_json(Method::GET, "/changes", &query, &[], None)
                .await
                .map_err(|e| e.to_string())?;
            match fmt {
                OutputFormat::Json => print!("{}", render_json(&body)?),
                OutputFormat::Table => {
                    let items = body
                        .get("items")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let rows: Vec<Vec<String>> = items
                        .iter()
                        .map(|c| {
                            vec![
                                str_field(c, "id"),
                                truncate(&str_field(c, "watch_name"), 26),
                                str_field(c, "severity"),
                                format!(
                                    "+{}/-{}",
                                    int_field(c, "added_lines"),
                                    int_field(c, "removed_lines")
                                ),
                                if c.get("reviewed_at").is_some_and(|v| !v.is_null()) {
                                    "yes".into()
                                } else {
                                    "no".into()
                                },
                                str_field(c, "created_at"),
                            ]
                        })
                        .collect();
                    print!(
                        "{}",
                        render_table(
                            &["ID", "WATCH", "SEVERITY", "LINES", "REVIEWED", "CREATED_AT"],
                            &rows
                        )
                    );
                }
            }
            Ok(())
        }
        ChangeAction::Show { id } => {
            let (_, _, change) = client
                .request_json(Method::GET, &format!("/changes/{id}"), &[], &[], None)
                .await
                .map_err(|e| e.to_string())?;
            match fmt {
                OutputFormat::Json => print!("{}", render_json(&change)?),
                OutputFormat::Table => {
                    let rows = vec![
                        vec!["ID".into(), str_field(&change, "id")],
                        vec!["WATCH_ID".into(), str_field(&change, "watch_id")],
                        vec!["WATCH_NAME".into(), str_field(&change, "watch_name")],
                        vec!["WATCH_URL".into(), str_field(&change, "watch_url")],
                        vec!["SEVERITY".into(), str_field(&change, "severity")],
                        vec!["CREATED_AT".into(), str_field(&change, "created_at")],
                        vec!["REVIEWED_AT".into(), opt_str_field(&change, "reviewed_at")],
                        vec![
                            "LINES".into(),
                            format!(
                                "+{}/-{}",
                                int_field(&change, "added_lines"),
                                int_field(&change, "removed_lines")
                            ),
                        ],
                    ];
                    print!("{}", render_table(&["FIELD", "VALUE"], &rows));
                    if let Some(diff) = change.get("diff").and_then(Value::as_str)
                        && !diff.is_empty()
                    {
                        println!("\n--- DIFF ---\n{diff}");
                    }
                }
            }
            Ok(())
        }
    }
}

async fn run_export(client: &ApiClient, args: ExportArgs) -> Result<(), String> {
    let mut query = Vec::new();
    if !args.include.is_empty() {
        query.push(("include", args.include.join(",")));
    }
    if let Some(path) = args.file {
        let mut file = tokio::fs::File::create(&path)
            .await
            .map_err(|e| format!("could not create {}: {e}", path.display()))?;
        let bytes = client
            .stream_export(&query, &mut file)
            .await
            .map_err(|e| e.to_string())?;
        eprintln!("Wrote {bytes} bytes to {}", path.display());
    } else {
        let mut stdout = tokio::io::stdout();
        client
            .stream_export(&query, &mut stdout)
            .await
            .map_err(|e| e.to_string())?;
        stdout
            .write_all(b"\n")
            .await
            .map_err(|e| format!("failed to write newline: {e}"))?;
    }
    Ok(())
}

async fn run_import(client: &ApiClient, fmt: OutputFormat, args: ImportArgs) -> Result<(), String> {
    let path = match args.source.as_str() {
        "lookout" => "/import",
        "changedetection" => "/import/changedetection",
        other => {
            return Err(format!(
                "invalid --source '{other}': expected 'lookout' or 'changedetection'"
            ));
        }
    };
    let bytes = if args.file == "-" {
        let mut buf = Vec::new();
        tokio::io::stdin()
            .read_to_end(&mut buf)
            .await
            .map_err(|e| format!("failed to read stdin: {e}"))?;
        buf
    } else {
        tokio::fs::read(&args.file)
            .await
            .map_err(|e| format!("could not read {}: {e}", args.file))?
    };
    let content_type = if args.file.ends_with(".zip") {
        "application/zip"
    } else {
        "application/json"
    };
    let query = vec![
        ("dry_run", args.dry_run.to_string()),
        ("conflict_policy", args.conflict),
    ];
    let (_, report) = client
        .upload_raw(path, &query, content_type, bytes)
        .await
        .map_err(|e| e.to_string())?;
    match fmt {
        OutputFormat::Json => print!("{}", render_json(&report)?),
        OutputFormat::Table => {
            let summary = report.get("summary").unwrap_or(&Value::Null);
            let rows = vec![
                vec!["JOB_ID".into(), str_field(&report, "id")],
                vec!["SOURCE".into(), str_field(&report, "source")],
                vec!["DRY_RUN".into(), bool_field(&report, "dry_run")],
                vec!["CONFLICT".into(), str_field(&report, "conflict_policy")],
                vec!["CREATED".into(), int_field(summary, "created").to_string()],
                vec!["UPDATED".into(), int_field(summary, "updated").to_string()],
                vec!["SKIPPED".into(), int_field(summary, "skipped").to_string()],
                vec!["FAILED".into(), int_field(summary, "failed").to_string()],
            ];
            print!("{}", render_table(&["FIELD", "VALUE"], &rows));
        }
    }
    Ok(())
}

async fn run_events(client: &ApiClient, fmt: OutputFormat, args: EventsArgs) -> Result<(), String> {
    let mut query = Vec::new();
    if let Some(watch_id) = args.watch {
        query.push(("watch_id", watch_id.to_string()));
    }
    if let Some(severity) = args.severity {
        query.push(("severity", severity));
    }
    let resp = client
        .open_events(&query, args.last_event_id.as_deref())
        .await
        .map_err(|e| e.to_string())?;

    let mut stream = resp.bytes_stream();
    let mut buffer = String::new();
    let mut count = 0usize;
    let mut event_id = String::new();
    let mut event_name = String::new();
    let mut data_lines: Vec<String> = Vec::new();

    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("SSE stream error: {e}"))?;
        buffer.push_str(&String::from_utf8_lossy(&bytes));
        while let Some(pos) = buffer.find('\n') {
            let line = buffer[..pos].trim_end_matches('\r').to_owned();
            buffer.drain(..=pos);
            if line.is_empty() {
                if !data_lines.is_empty() {
                    let data = data_lines.join("\n");
                    if event_name.is_empty() || event_name == "change" {
                        emit_event(fmt, &event_id, &data)?;
                        count += 1;
                        if args.max_events > 0 && count >= args.max_events {
                            return Ok(());
                        }
                    }
                    event_id.clear();
                    event_name.clear();
                    data_lines.clear();
                }
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            if let Some(val) = line.strip_prefix("id:") {
                event_id = val.trim().to_owned();
            } else if let Some(val) = line.strip_prefix("event:") {
                event_name = val.trim().to_owned();
            } else if let Some(val) = line.strip_prefix("data:") {
                data_lines.push(val.trim_start().to_owned());
            }
        }
    }
    Ok(())
}

fn emit_event(fmt: OutputFormat, seq: &str, data: &str) -> Result<(), String> {
    let value: Value =
        serde_json::from_str(data).unwrap_or_else(|_| Value::String(data.to_owned()));
    match fmt {
        OutputFormat::Json => {
            let line = serde_json::to_string(&json!({ "seq": seq, "change": value }))
                .map_err(|e| format!("failed to serialise event: {e}"))?;
            println!("{line}");
        }
        OutputFormat::Table => {
            println!(
                "#{seq}  {}  {}  {}  +{}/-{}",
                str_field(&value, "created_at"),
                str_field(&value, "severity"),
                truncate(&str_field(&value, "watch_name"), 30),
                int_field(&value, "added_lines"),
                int_field(&value, "removed_lines"),
            );
        }
    }
    Ok(())
}

fn str_field(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("-").to_owned()
}

fn opt_str_field(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("-").to_owned()
}

fn bool_field(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_bool)
        .map(|b| b.to_string())
        .unwrap_or_else(|| "-".into())
}

fn int_field(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(Value::as_i64).unwrap_or(0)
}
