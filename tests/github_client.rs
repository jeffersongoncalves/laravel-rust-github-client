use laravel::Application;
use laravel::config::Env;
use laravel::http::client;
use laravel_rust_github_client::{GitHubClient, GitHubClientConfig, GitHubError, RepoStatus};
use serde_json::json;

fn gh() -> GitHubClient {
    GitHubClient::new(GitHubClientConfig {
        token: Some("tok".into()),
        ..GitHubClientConfig::default()
    })
}

fn app() -> Application {
    Application::configure()
        .replace_env(Env::default())
        .create()
}

#[tokio::test]
async fn repo_status_and_metadata() {
    app()
        .scope(async || {
            let http = client::fake()
                .with(
                    "https://api.github.com/repos/acme/gone",
                    client::response().status(404),
                )
                .with(
                    "https://api.github.com/repos/acme/flaky",
                    client::response().status(502),
                )
                .with(
                    "https://api.github.com/repos/acme/app",
                    json!({ "default_branch": "main" }),
                );
            let gh = gh();

            assert_eq!(gh.repo_status("acme/app").await, Ok(RepoStatus::Exists));
            assert_eq!(gh.repo_status("acme/gone").await, Ok(RepoStatus::Gone));
            assert_eq!(gh.repo_status("acme/flaky").await, Ok(RepoStatus::Unknown));
            assert_eq!(
                gh.fetch_default_branch("acme/app").await,
                Ok(Some("main".into()))
            );
            assert!(matches!(
                gh.repo_status("not a slug").await,
                Err(GitHubError::InvalidSlug(_))
            ));

            let sent = http.sent();
            assert_eq!(sent[0].header("authorization"), Some("Bearer tok"));
            assert_eq!(sent[0].header("user-agent"), Some("laravel-github-client"));
        })
        .await;
}

#[tokio::test]
async fn branches_paginate_and_version_branches_filter() {
    app()
        .scope(async || {
            let _http = client::fake()
                .with(
                    "*/branches?per_page=100&page=1",
                    client::response()
                        .header("link", r#"<https://x?page=2>; rel="next""#)
                        .json(json!([{ "name": "main" }, { "name": "1.x" }])),
                )
                .with("*/branches?per_page=100&page=2", json!([{ "name": "2.x" }]))
                .with(
                    "https://api.github.com/graphql",
                    json!({ "data": { "repository": { "refs": { "nodes": [
                        { "name": "1.x" }, { "name": "2.x" }, { "name": "fix.xyz" }
                    ] } } } }),
                );
            let gh = gh();
            assert_eq!(
                gh.fetch_branches("acme/app", 10).await.unwrap(),
                ["main", "1.x", "2.x"]
            );
            assert_eq!(
                gh.fetch_version_branches("acme/app").await.unwrap(),
                ["1.x", "2.x"]
            );
        })
        .await;
}

#[tokio::test]
async fn raw_files_and_rate_limits() {
    app()
        .scope(async || {
            let http = client::fake()
                .with(
                    "https://raw.githubusercontent.com/acme/app/main/composer.json",
                    json!({ "name": "acme/app" }),
                )
                .with(
                    "https://raw.githubusercontent.com/acme/app/main/missing.txt",
                    client::response().status(404),
                )
                .with(
                    "https://api.github.com/repos/acme/limited",
                    client::response().status(403).header("retry-after", "120"),
                );
            let gh = gh();
            assert_eq!(
                gh.fetch_manifest("acme/app", "main", "composer.json")
                    .await
                    .unwrap()
                    .unwrap()["name"],
                "acme/app"
            );
            assert_eq!(
                gh.file_exists("acme/app", "main", "missing.txt").await,
                Ok(false)
            );
            assert_eq!(
                gh.repo_status("acme/limited").await,
                Err(GitHubError::RateLimit { retry_after: 120 })
            );
            assert_eq!(http.sent()[1].method().as_str(), "HEAD");
        })
        .await;
}
