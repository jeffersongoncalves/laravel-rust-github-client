![Laravel Rust GitHub Client](banners/laravel-rust-github-client.png)

# Laravel Rust GitHub Client

[![Release](https://img.shields.io/github/v/release/jeffersongoncalves/laravel-rust-github-client?style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-github-client/releases)
[![Tests](https://img.shields.io/github/actions/workflow/status/jeffersongoncalves/laravel-rust-github-client/tests.yml?branch=main&label=tests&style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-github-client/actions/workflows/tests.yml)
[![License](https://img.shields.io/github/license/jeffersongoncalves/laravel-rust-github-client?style=flat-square)](LICENSE.md)

Small GitHub client for [Laravel for Rust](https://laravel.com/rust). It covers:

- a three-state "does this repo exist?" check;
- repo metadata and the default branch;
- branch lists (paginated) and `N.x` version branches (one GraphQL call);
- checking whether a raw file exists, and fetching JSON manifests.

Network failures come back as "unknown" rather than "gone", and rate limits come back as an error carrying the retry delay. Built on the framework's HTTP client — `laravel::http::client::fake()` works in your tests.

Rust port of [jeffersongoncalves/laravel-github-client](https://github.com/jeffersongoncalves/laravel-github-client).

> Laravel for Rust is in beta (0.x). This crate follows it and may break with it until 1.0.

## Installation

```toml
[dependencies]
laravel-rust-github-client = { git = "https://github.com/jeffersongoncalves/laravel-rust-github-client" }
```

```rust
Application::configure()
    .with_providers(|providers| {
        providers.add(laravel_rust_github_client::GitHubClientServiceProvider);
    })
```

## Configuration

| Env | Default | Meaning |
|---|---|---|
| `GITHUB_TOKEN` | — | Raises the 60 requests/hour anonymous limit |
| `GITHUB_USER_AGENT` | `laravel-github-client` | |

## Usage

```rust
use laravel::container::Inject;
use laravel_rust_github_client::{GitHubClient, GitHubError, RepoStatus};

async fn sync(gh: Inject<GitHubClient>) -> Result<(), GitHubError> {
    match gh.repo_status("acme/app").await? {
        RepoStatus::Gone => { /* definitive 404: safe to prune */ }
        RepoStatus::Exists => {}
        RepoStatus::Unknown => { /* network/5xx: never prune on doubt */ }
    }

    gh.fetch_repo("acme/app").await?;                       // Option<Value>
    gh.fetch_default_branch("acme/app").await?;             // Option<String>
    gh.fetch_branches("acme/app", 10).await?;               // up to 10 pages of 100
    gh.fetch_version_branches("acme/app").await?;           // ["1.x", "2.x"]
    gh.fetch_manifest("acme/app", "main", "composer.json").await?;
    gh.file_exists("acme/app", "main", "art/banner.png").await?;
    gh.subdirectory_has_readme("acme/app", "packages/core").await?;
    Ok(())
}
```

Errors:

- `GitHubError::InvalidSlug`: the slug isn't `owner/repo`.
- `GitHubError::RateLimit { retry_after }`: GitHub refused with a 403 or 429 plus `Retry-After` or `X-RateLimit-Remaining: 0`, or GraphQL reported `RATE_LIMITED`. The delay is at least 60 seconds.

## Testing

```bash
cargo test
```

## License

The MIT License (MIT). See [LICENSE](LICENSE.md).
