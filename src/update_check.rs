//! Look for newer releases: in the crates.io sparse index, with a bounded request and a local cache, and for the
//! desktop application also among the files of the release.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use semver::Version;
use serde::{Deserialize, Serialize};

const CRATE_NAME: &str = "ferrus";
const CACHE_TTL_HOURS: i64 = 24;
const REQUEST_TIMEOUT_SECS: u64 = 2;
/// The window asks every few hours, and each time it is opened.
#[cfg(feature = "bridge")]
const DESKTOP_TTL_HOURS: i64 = 1;
#[cfg(feature = "bridge")]
const DESKTOP_TIMEOUT_SECS: u64 = 10;

#[derive(Debug, Deserialize)]
struct IndexEntry {
    vers: String,
    #[serde(default)]
    yanked: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct UpdateCache {
    checked_at: DateTime<Utc>,
    latest_version: String,
}

pub async fn notification_message() -> Option<String> {
    let current = Version::parse(env!("CARGO_PKG_VERSION")).ok()?;
    let latest = match latest_version(ChronoDuration::hours(CACHE_TTL_HOURS)).await {
        Ok(latest) => latest,
        Err(err) => {
            tracing::debug!(error = ?err, "failed to check for ferrus updates");
            load_cache().await.ok().flatten()?.latest_version
        }
    };
    build_message(&current, &latest)
}

/// The release that the desktop application on this computer can be updated to. A `fresh` look does without what the
/// last one has found.
#[cfg(feature = "bridge")]
pub async fn desktop_update(fresh: bool) -> Result<Option<ferrus::bridge::Update>> {
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let max_age = match fresh {
        true => ChronoDuration::zero(),
        false => ChronoDuration::hours(DESKTOP_TTL_HOURS),
    };
    let version = latest_version(max_age).await?;
    if Version::parse(&version)? <= current {
        return Ok(None);
    }

    // The crate is published before the application is built for each system, which takes a while.
    let Some(url) = desktop_checksum_url(&version) else {
        return Ok(None);
    };
    let timeout = Duration::from_secs(DESKTOP_TIMEOUT_SECS);
    let is_there = fetch(url, timeout).await?.is_some();
    Ok(is_there.then_some(ferrus::bridge::Update { version }))
}

/// The checksum of the application in a release, by the names that the install scripts use. `None` where there is
/// no application.
#[cfg(feature = "bridge")]
fn desktop_checksum_url(version: &str) -> Option<String> {
    let archive = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "aarch64-apple-darwin.tar.gz"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "x86_64-unknown-linux-gnu.tar.gz"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "aarch64-unknown-linux-gnu.tar.gz"
    } else if cfg!(all(windows, target_arch = "x86_64")) {
        "x86_64-pc-windows-msvc.zip"
    } else {
        return None;
    };
    Some(format!(
        "https://github.com/ferrus-dev/ferrus/releases/download/v{version}/ferrus-desktop-{archive}.sha256"
    ))
}

/// The newest release. What an earlier check found will do until it is older than `max_age`.
async fn latest_version(max_age: ChronoDuration) -> Result<String> {
    let cached = load_cache().await.ok().flatten();
    if let Some(cache) = cached.filter(|cache| !cache_is_stale(cache, max_age)) {
        return Ok(cache.latest_version);
    }

    let latest_version = fetch_latest_version().await?;
    let _ = save_cache(&UpdateCache {
        checked_at: Utc::now(),
        latest_version: latest_version.clone(),
    })
    .await;
    Ok(latest_version)
}

async fn fetch_latest_version() -> Result<String> {
    let timeout = Duration::from_secs(REQUEST_TIMEOUT_SECS);
    let body = fetch(sparse_index_url(CRATE_NAME), timeout)
        .await?
        .context("the crate is not in the crates.io index")?;
    newest_non_yanked_version(&body).context("no non-yanked version found in crates.io index")
}

/// The text at an address, or `None` when there is nothing.
async fn fetch(url: String, timeout: Duration) -> Result<Option<String>> {
    let user_agent = format!("ferrus/{}", env!("CARGO_PKG_VERSION"));
    tokio::task::spawn_blocking(move || {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .user_agent(user_agent)
            .build();
        let agent: ureq::Agent = config.into();
        let mut response = match agent.get(&url).call() {
            Ok(response) => response,
            Err(ureq::Error::StatusCode(404)) => return Ok(None),
            Err(error) => return Err(error).with_context(|| format!("failed to fetch {url}")),
        };
        let text = response
            .body_mut()
            .read_to_string()
            .with_context(|| format!("failed to read {url}"))?;
        Ok(Some(text))
    })
    .await
    .context("update check task failed to join")?
}

fn newest_non_yanked_version(body: &str) -> Result<String> {
    let mut newest: Option<Version> = None;

    for line in body.lines().filter(|line| !line.trim().is_empty()) {
        let entry: IndexEntry =
            serde_json::from_str(line).context("failed to parse crates.io index entry")?;
        if entry.yanked {
            continue;
        }

        let version = Version::parse(&entry.vers)
            .with_context(|| format!("failed to parse crates.io version '{}'", entry.vers))?;

        match newest.as_ref() {
            Some(current) if &version <= current => {}
            _ => newest = Some(version),
        }
    }

    newest
        .map(|version| version.to_string())
        .context("no versions found")
}

fn build_message(current: &Version, latest: &str) -> Option<String> {
    let latest = Version::parse(latest).ok()?;
    if latest <= *current {
        return None;
    }

    Some(format!(
        "A newer ferrus version is available: {latest} (current: {current}). Update with `cargo install ferrus` or rerun the install script."
    ))
}

fn sparse_index_url(crate_name: &str) -> String {
    format!(
        "https://index.crates.io/{}",
        sparse_index_path(crate_name.to_ascii_lowercase().as_str())
    )
}

fn sparse_index_path(crate_name: &str) -> String {
    match crate_name.len() {
        1 => format!("1/{crate_name}"),
        2 => format!("2/{crate_name}"),
        3 => format!("3/{}/{}", &crate_name[..1], crate_name),
        _ => format!("{}/{}/{}", &crate_name[..2], &crate_name[2..4], crate_name),
    }
}

async fn load_cache() -> Result<Option<UpdateCache>> {
    let Some(path) = cache_file_path() else {
        return Ok(None);
    };
    if !path.exists() {
        return Ok(None);
    }

    let content = tokio::fs::read_to_string(&path)
        .await
        .with_context(|| format!("failed to read cache file {}", path.display()))?;
    let cache = serde_json::from_str(&content).context("failed to parse update check cache")?;
    Ok(Some(cache))
}

async fn save_cache(cache: &UpdateCache) -> Result<()> {
    let Some(path) = cache_file_path() else {
        return Ok(());
    };
    let Some(parent) = path.parent() else {
        return Ok(());
    };

    tokio::fs::create_dir_all(parent)
        .await
        .with_context(|| format!("failed to create cache directory {}", parent.display()))?;
    let content = serde_json::to_string(cache).context("failed to serialize update cache")?;
    tokio::fs::write(&path, content)
        .await
        .with_context(|| format!("failed to write cache file {}", path.display()))?;
    Ok(())
}

fn cache_is_stale(cache: &UpdateCache, max_age: ChronoDuration) -> bool {
    cache.checked_at + max_age <= Utc::now()
}

fn cache_file_path() -> Option<PathBuf> {
    let mut path = dirs::cache_dir()?;
    path.push("ferrus");
    path.push("update-check.json");
    Some(path)
}

#[cfg(test)]
mod tests {
    //! Sparse-index paths, release selection, and cache expiration.

    use super::{
        UpdateCache, build_message, cache_is_stale, fetch, newest_non_yanked_version,
        sparse_index_path,
    };
    use chrono::{Duration, Utc};
    use semver::Version;

    #[test]
    fn sparse_index_path_matches_cargo_layout() {
        assert_eq!(sparse_index_path("a"), "1/a");
        assert_eq!(sparse_index_path("ab"), "2/ab");
        assert_eq!(sparse_index_path("abc"), "3/a/abc");
        assert_eq!(sparse_index_path("ferrus"), "fe/rr/ferrus");
    }

    #[test]
    fn newest_non_yanked_version_skips_yanked_entries() {
        let body = r#"{"vers":"0.2.4","yanked":false}
{"vers":"0.2.5","yanked":true}
{"vers":"0.2.6","yanked":false}"#;

        assert_eq!(
            newest_non_yanked_version(body).expect("version should parse"),
            "0.2.6"
        );
    }

    #[test]
    fn build_message_returns_none_when_current_is_latest() {
        let current = Version::parse("0.2.5").expect("current version should parse");
        assert!(build_message(&current, "0.2.5").is_none());
        assert!(build_message(&current, "0.2.4").is_none());
    }

    #[test]
    fn build_message_detects_newer_prerelease() {
        let current = Version::parse("0.2.5-alpha.5").expect("current version should parse");
        let message = build_message(&current, "0.2.5-alpha.6")
            .expect("newer prerelease should produce a message");

        assert!(message.contains("0.2.5-alpha.6"));
        assert!(message.contains("0.2.5-alpha.5"));
    }

    #[test]
    fn cache_staleness_uses_ttl_window() {
        let fresh = UpdateCache {
            checked_at: Utc::now() - Duration::hours(1),
            latest_version: "0.2.5".to_string(),
        };
        let stale = UpdateCache {
            checked_at: Utc::now() - Duration::hours(25),
            latest_version: "0.2.5".to_string(),
        };

        assert!(!cache_is_stale(&fresh, Duration::hours(24)));
        assert!(cache_is_stale(&stale, Duration::hours(24)));
        // The window wants to know sooner.
        assert!(cache_is_stale(&fresh, Duration::hours(1)));
    }

    /// A release without the file is no failure: it may come later.
    #[tokio::test]
    async fn a_missing_file_is_told_from_a_server_that_fails() {
        use std::io::{Read, Write};

        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for status in ["200 OK", "404 Not Found", "500 Internal Server Error"] {
                let (mut stream, _) = server.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]);
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                );
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        let ask = || fetch(url.clone(), std::time::Duration::from_secs(10));
        assert_eq!(ask().await.unwrap().as_deref(), Some("ok"));
        assert_eq!(ask().await.unwrap(), None);
        assert!(ask().await.is_err());
    }
}
