//! Small GitHub client for Laravel for Rust: tri-state repo existence, repo metadata, default
//! branch, branches (paginated), `N.x` version branches (GraphQL), raw file existence and JSON
//! manifests. Network failures read as "unknown", rate limits surface as an error.

use std::fmt;

use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::client::{PendingRequest, Response};
use serde_json::{Value, json};

/// Package config, read from `GITHUB_*` env vars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubClientConfig {
    /// `GITHUB_TOKEN`.
    pub token: Option<String>,
    /// `GITHUB_USER_AGENT`, default `laravel-github-client`.
    pub user_agent: String,
}

impl Default for GitHubClientConfig {
    fn default() -> Self {
        Self {
            token: None,
            user_agent: "laravel-github-client".into(),
        }
    }
}

/// Why a call couldn't answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitHubError {
    /// Not `owner/repo`.
    InvalidSlug(String),
    /// Rate limited; retry after this many seconds (at least 60).
    RateLimit { retry_after: u64 },
}

impl fmt::Display for GitHubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSlug(slug) => write!(
                f,
                "Invalid GitHub repository slug: [{slug}]. Expected the form 'owner/repo'."
            ),
            Self::RateLimit { retry_after } => {
                write!(f, "GitHub API rate limit hit; retry in {retry_after}s")
            }
        }
    }
}

impl std::error::Error for GitHubError {}

pub type Result<T> = std::result::Result<T, GitHubError>;

/// Tri-state repo probe: only `Gone` (a definitive 404) is safe to prune on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoStatus {
    Exists,
    Gone,
    Unknown,
}

/// GitHub client.
#[derive(Debug, Clone, Default)]
pub struct GitHubClient {
    config: GitHubClientConfig,
}

impl GitHubClient {
    #[must_use]
    pub fn new(config: GitHubClientConfig) -> Self {
        Self { config }
    }

    fn base(&self) -> PendingRequest {
        let request = PendingRequest::new().header("User-Agent", &self.config.user_agent);
        match self.config.token.as_deref().filter(|t| !t.is_empty()) {
            Some(token) => request.token(token),
            None => request,
        }
    }

    fn api(&self) -> PendingRequest {
        self.base().header("Accept", "application/vnd.github+json")
    }

    /// Send; `Ok(None)` on network failure, `Err` on a rate limit.
    async fn send(request: PendingRequest) -> Result<Option<Response>> {
        let Ok(response) = request.send().await else {
            return Ok(None);
        };
        throw_if_rate_limited(&response)?;
        Ok(Some(response))
    }

    async fn api_get(&self, url: &str) -> Result<Option<Response>> {
        Self::send(self.api().get(url)).await
    }

    pub async fn repo_status(&self, slug: &str) -> Result<RepoStatus> {
        valid_slug(slug)?;
        Ok(
            match self
                .api_get(&format!("https://api.github.com/repos/{slug}"))
                .await?
            {
                Some(r) if r.status().as_u16() == 404 => RepoStatus::Gone,
                Some(r) if r.status().is_success() => RepoStatus::Exists,
                _ => RepoStatus::Unknown,
            },
        )
    }

    /// Repo metadata, or `None` when it can't be fetched.
    pub async fn fetch_repo(&self, slug: &str) -> Result<Option<Value>> {
        valid_slug(slug)?;
        let response = self
            .api_get(&format!("https://api.github.com/repos/{slug}"))
            .await?;
        Ok(response
            .filter(|r| r.status().is_success())
            .and_then(|r| r.json::<Value>().ok())
            .filter(Value::is_object))
    }

    pub async fn fetch_default_branch(&self, slug: &str) -> Result<Option<String>> {
        Ok(self.fetch_repo(slug).await?.and_then(|repo| {
            repo["default_branch"]
                .as_str()
                .filter(|b| !b.is_empty())
                .map(str::to_owned)
        }))
    }

    pub async fn subdirectory_has_readme(&self, slug: &str, directory: &str) -> Result<bool> {
        valid_slug(slug)?;
        let url = format!(
            "https://api.github.com/repos/{slug}/readme/{}",
            encode_path(directory)
        );
        Ok(self
            .api_get(&url)
            .await?
            .is_some_and(|r| r.status().is_success()))
    }

    /// A JSON file from raw.githubusercontent.com (e.g. `composer.json`).
    pub async fn fetch_manifest(
        &self,
        slug: &str,
        branch: &str,
        file: &str,
    ) -> Result<Option<Value>> {
        valid_slug(slug)?;
        let response = Self::send(self.base().get(raw_url(slug, branch, file))).await?;
        Ok(response
            .filter(|r| r.status().is_success())
            .and_then(|r| r.json::<Value>().ok())
            .filter(|v| v.is_object() || v.is_array()))
    }

    pub async fn file_exists(&self, slug: &str, branch: &str, file: &str) -> Result<bool> {
        valid_slug(slug)?;
        let response = Self::send(self.base().head(raw_url(slug, branch, file))).await?;
        Ok(response.is_some_and(|r| r.status().is_success()))
    }

    /// All branch names, following `Link: rel="next"` up to `max_pages` of 100.
    pub async fn fetch_branches(&self, slug: &str, max_pages: u32) -> Result<Vec<String>> {
        valid_slug(slug)?;
        let mut names = Vec::new();
        for page in 1..=max_pages {
            let page = page.to_string();
            let request = self
                .api()
                .get(format!("https://api.github.com/repos/{slug}/branches"))
                .query([("per_page", "100"), ("page", page.as_str())]);
            let Some(response) = Self::send(request)
                .await?
                .filter(|r| r.status().is_success())
            else {
                break;
            };
            let branches: Value = response.json().unwrap_or(Value::Null);
            names.extend(
                branches
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b["name"].as_str().map(str::to_owned)),
            );
            if !response
                .header("link")
                .unwrap_or_default()
                .contains(r#"rel="next""#)
            {
                break;
            }
        }
        Ok(names)
    }

    /// `N.x` branches (e.g. `1.x`, `2.x`) in one GraphQL call.
    pub async fn fetch_version_branches(&self, slug: &str) -> Result<Vec<String>> {
        valid_slug(slug)?;
        let (owner, name) = slug.split_once('/').unwrap_or_default();
        let request = self.api().post("https://api.github.com/graphql").json(json!({
            "query": r#"query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { refs(refPrefix: "refs/heads/", first: 100, query: ".x") { nodes { name } } } }"#,
            "variables": { "owner": owner, "name": name },
        }));
        let Some(response) = Self::send(request)
            .await?
            .filter(|r| r.status().is_success())
        else {
            return Ok(Vec::new());
        };
        let body: Value = response.json().unwrap_or(Value::Null);
        let rate_limited = body["errors"]
            .as_array()
            .is_some_and(|errors| errors.iter().any(|e| e["type"] == "RATE_LIMITED"))
            || (response.header("x-ratelimit-remaining") == Some("0")
                && body["data"]["repository"].is_null());
        if rate_limited {
            return Err(GitHubError::RateLimit {
                retry_after: reset_in(&response),
            });
        }
        // ponytail: GraphQL `query` is a substring match, so keep only true `.x` suffixes.
        Ok(body["data"]["repository"]["refs"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n["name"].as_str())
            .filter(|n| n.ends_with(".x"))
            .map(str::to_owned)
            .collect())
    }
}

fn valid_slug(slug: &str) -> Result<()> {
    let ok_part = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    match slug.split_once('/') {
        Some((owner, repo)) if ok_part(owner) && ok_part(repo) => Ok(()),
        _ => Err(GitHubError::InvalidSlug(slug.to_owned())),
    }
}

fn raw_url(slug: &str, branch: &str, file: &str) -> String {
    format!(
        "https://raw.githubusercontent.com/{slug}/{}/{}",
        encode_path(branch),
        encode_path(file)
    )
}

/// `rawurlencode` each path segment.
fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|segment| {
            segment
                .bytes()
                .map(|b| {
                    if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                        (b as char).to_string()
                    } else {
                        format!("%{b:02X}")
                    }
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn reset_in(response: &Response) -> u64 {
    let reset = response
        .header("x-ratelimit-reset")
        .and_then(|r| r.parse::<i64>().ok())
        .unwrap_or(0);
    let wait = reset - laravel::time::Timestamp::now().as_second();
    u64::try_from(wait).unwrap_or(0).max(60)
}

/// 403/429 with `Retry-After` or `X-RateLimit-Remaining: 0` is a rate limit (min 60s).
fn throw_if_rate_limited(response: &Response) -> Result<()> {
    let status = response.status().as_u16();
    if status != 403 && status != 429 {
        return Ok(());
    }
    let retry_after = response.header("retry-after").filter(|v| !v.is_empty());
    if response.header("x-ratelimit-remaining") != Some("0") && retry_after.is_none() {
        return Ok(());
    }
    let retry_after = match retry_after {
        Some(seconds) => seconds.parse::<u64>().unwrap_or(0).max(60),
        None => reset_in(response),
    };
    Err(GitHubError::RateLimit { retry_after })
}

/// Reads `GITHUB_*` env vars and registers a shared [`GitHubClient`].
pub struct GitHubClientServiceProvider;

impl ServiceProvider for GitHubClientServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.set(GitHubClientConfig {
            token: env.get::<String>("GITHUB_TOKEN").filter(|t| !t.is_empty()),
            user_agent: env
                .get("GITHUB_USER_AGENT")
                .unwrap_or_else(|| GitHubClientConfig::default().user_agent),
        });
    }

    fn register(&self, app: &mut Registrar) {
        let config = app.config().section::<GitHubClientConfig>().clone();
        app.instance(GitHubClient::new(config));
    }
}
