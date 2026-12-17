//! Configuration loading for `lookoutctl` (#126).
//!
//! Precedence (highest to lowest):
//! 1. CLI flags (`--url`, `--token`, `--output`, `--timeout`)
//! 2. Environment variables (`LOOKOUT_URL`, `LOOKOUT_TOKEN_FILE`, `LOOKOUT_TOKEN`)
//! 3. Config file (`$XDG_CONFIG_HOME/lookoutctl/config.toml` or `~/.config/lookoutctl/config.toml`)
//! 4. Defaults (`output = table`, `timeout = 30s`)

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputFormat {
    #[default]
    Table,
    Json,
}

impl OutputFormat {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "table" => Ok(Self::Table),
            "json" => Ok(Self::Json),
            other => Err(format!(
                "invalid output format '{other}': expected 'table' or 'json'"
            )),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    pub url: Option<String>,
    pub token: Option<String>,
    pub output: Option<String>,
    pub timeout_secs: Option<u64>,
}

/// Redacted token wrapper so credentials never reach debug logs.
#[derive(Clone)]
pub struct Token(String);

impl Token {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedConfig {
    pub base_url: Url,
    pub token: Option<Token>,
    pub output: OutputFormat,
    pub timeout: Duration,
    /// Non-fatal warnings emitted while loading config (for example loose file permissions).
    pub warnings: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Overrides {
    pub config_path: Option<PathBuf>,
    pub url: Option<String>,
    pub token: Option<String>,
    pub output: Option<OutputFormat>,
    pub timeout_secs: Option<u64>,
}

/// Environment lookup abstraction so unit tests do not mutate global process env.
pub trait EnvSource {
    fn var(&self, name: &str) -> Option<String>;
}

pub struct ProcessEnv;

impl EnvSource for ProcessEnv {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

pub fn default_config_path(env: &impl EnvSource) -> Option<PathBuf> {
    if let Some(xdg) = env.var("XDG_CONFIG_HOME").filter(|s| !s.trim().is_empty()) {
        return Some(PathBuf::from(xdg).join("lookoutctl").join("config.toml"));
    }
    env.var("HOME")
        .filter(|s| !s.trim().is_empty())
        .map(|home| {
            PathBuf::from(home)
                .join(".config")
                .join("lookoutctl")
                .join("config.toml")
        })
}

pub fn resolve(overrides: &Overrides, env: &impl EnvSource) -> Result<ResolvedConfig, String> {
    let mut warnings = Vec::new();
    let explicit_config = overrides.config_path.is_some();
    let config_path = overrides
        .config_path
        .clone()
        .or_else(|| default_config_path(env));

    let file_cfg = match &config_path {
        Some(path) if path.exists() => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("could not read config file {}: {e}", path.display()))?;
            let parsed: FileConfig = toml::from_str(&text)
                .map_err(|e| format!("invalid TOML in {}: {e}", path.display()))?;
            if parsed
                .token
                .as_deref()
                .is_some_and(|t| !t.trim().is_empty())
                && let Some(warn) = check_token_file_mode(path)
            {
                warnings.push(warn);
            }
            parsed
        }
        Some(path) if explicit_config => {
            return Err(format!("config file not found: {}", path.display()));
        }
        _ => FileConfig::default(),
    };

    let raw_url = overrides
        .url
        .clone()
        .or_else(|| env.var("LOOKOUT_URL").filter(|s| !s.trim().is_empty()))
        .or_else(|| file_cfg.url.filter(|s| !s.trim().is_empty()))
        .ok_or_else(|| {
            "Lookout URL is not set: pass --url, set LOOKOUT_URL, or add `url = \"...\"` to ~/.config/lookoutctl/config.toml".to_owned()
        })?;

    let base_url = parse_base_url(&raw_url)?;

    let env_token = match env
        .var("LOOKOUT_TOKEN_FILE")
        .filter(|s| !s.trim().is_empty())
    {
        Some(path) => {
            let text = std::fs::read_to_string(path.trim())
                .map_err(|e| format!("could not read LOOKOUT_TOKEN_FILE ({}): {e}", path.trim()))?;
            let trimmed = text.trim().to_owned();
            if trimmed.is_empty() {
                return Err(format!("LOOKOUT_TOKEN_FILE ({}) is empty", path.trim()));
            }
            Some(trimmed)
        }
        None => env
            .var("LOOKOUT_TOKEN")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
    };

    let token = overrides
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or(env_token)
        .or_else(|| {
            file_cfg
                .token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .map(Token::new);

    let output = match overrides.output {
        Some(fmt) => fmt,
        None => match file_cfg.output.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(raw) => OutputFormat::parse(raw)?,
            None => OutputFormat::Table,
        },
    };

    let timeout_secs = overrides
        .timeout_secs
        .or(file_cfg.timeout_secs)
        .unwrap_or(30)
        .max(1);

    Ok(ResolvedConfig {
        base_url,
        token,
        output,
        timeout: Duration::from_secs(timeout_secs),
        warnings,
    })
}

fn parse_base_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let url = Url::parse(trimmed).map_err(|e| format!("invalid Lookout URL '{raw}': {e}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(format!(
            "invalid Lookout URL '{raw}': must be http:// or https://"
        ));
    }
    Ok(url)
}

#[cfg(unix)]
fn check_token_file_mode(path: &Path) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path).ok()?.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        Some(format!(
            "warning: config file {} has permissions {:04o}; files containing tokens should be mode 0600 (run: chmod 600 {})",
            path.display(),
            mode,
            path.display()
        ))
    } else {
        None
    }
}

#[cfg(not(unix))]
fn check_token_file_mode(_path: &Path) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct MapEnv(HashMap<String, String>);

    impl EnvSource for MapEnv {
        fn var(&self, name: &str) -> Option<String> {
            self.0.get(name).cloned()
        }
    }

    #[test]
    fn resolves_precedence_and_token_file() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        std::fs::write(
            &cfg_path,
            "url = \"https://from-file.example\"\ntoken = \"lk_file\"\noutput = \"json\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cfg_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let tok_file = dir.path().join("tok");
        std::fs::write(&tok_file, "lk_env_file\n").unwrap();

        let env = MapEnv(HashMap::from([
            ("LOOKOUT_URL".into(), "https://from-env.example/".into()),
            ("LOOKOUT_TOKEN".into(), "lk_env_direct".into()),
            (
                "LOOKOUT_TOKEN_FILE".into(),
                tok_file.to_string_lossy().into_owned(),
            ),
        ]));

        let resolved = resolve(
            &Overrides {
                config_path: Some(cfg_path.clone()),
                ..Default::default()
            },
            &env,
        )
        .unwrap();
        assert_eq!(resolved.base_url.as_str(), "https://from-env.example/");
        assert_eq!(resolved.token.unwrap().expose(), "lk_env_file");
        assert_eq!(resolved.output, OutputFormat::Json);
        assert!(resolved.warnings.is_empty());

        // CLI overrides win over env.
        let resolved2 = resolve(
            &Overrides {
                config_path: Some(cfg_path),
                url: Some("https://from-cli.example".into()),
                token: Some("lk_cli".into()),
                output: Some(OutputFormat::Table),
                timeout_secs: Some(60),
            },
            &env,
        )
        .unwrap();
        assert_eq!(resolved2.base_url.as_str(), "https://from-cli.example/");
        assert_eq!(resolved2.token.unwrap().expose(), "lk_cli");
        assert_eq!(resolved2.output, OutputFormat::Table);
        assert_eq!(resolved2.timeout, Duration::from_secs(60));
    }

    #[cfg(unix)]
    #[test]
    fn warns_when_config_with_token_is_not_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        std::fs::write(
            &cfg_path,
            "url = \"https://lookout.example\"\ntoken = \"lk_secret\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&cfg_path, std::fs::Permissions::from_mode(0o644)).unwrap();

        let env = MapEnv(HashMap::new());
        let resolved = resolve(
            &Overrides {
                config_path: Some(cfg_path.clone()),
                ..Default::default()
            },
            &env,
        )
        .unwrap();
        assert_eq!(resolved.warnings.len(), 1);
        assert!(resolved.warnings[0].contains("0600"));

        std::fs::set_permissions(&cfg_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let resolved_safe = resolve(
            &Overrides {
                config_path: Some(cfg_path),
                ..Default::default()
            },
            &env,
        )
        .unwrap();
        assert!(resolved_safe.warnings.is_empty());
    }
}
