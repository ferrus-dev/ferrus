//! Connect a GitHub account, the way GitHub has for programs without a server of their own: the user
//! enters a code in a browser, and the program asks GitHub until that is done. Then GitHub says where Copilot
//! answers the account.

use crate::nano::{config::bearer, providers::client::transport::USER_AGENT};
use anyhow::{Context, Result, bail, ensure};
use ferrus::bridge::{Secret, SignIn};
use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde::{Deserialize, de::DeserializeOwned};
use std::time::{Duration, Instant};

const GITHUB: &str = "https://github.com";
const GRAPHQL: &str = "https://api.github.com/graphql";
/// The OAuth app of Ferrus on GitHub, which belongs to the organization `ferrus-dev`. Everybody signs in with
/// it, and it is no secret. A build of somebody else can have its own from the variable.
const CLIENT_ID: &str = match option_env!("FERRUS_GITHUB_CLIENT_ID") {
    Some(id) => id,
    None => "Ov23liRRTugpzToLnJX4",
};
/// Another app for one process. An empty one turns the sign-in off.
const CLIENT_ID_ENV: &str = "FERRUS_GITHUB_CLIENT_ID";
/// Who has the account. Copilot itself has no scope.
const SCOPE: &str = "read:user";
const PATIENCE: Duration = Duration::from_secs(20);

/// A sign-in that waits for the user.
pub(in crate::hq::bridge) struct Pending {
    github: String,
    client: reqwest::Client,
    client_id: String,
    device_code: String,
    interval: Duration,
    ends: Instant,
}

pub(in crate::hq::bridge) async fn start() -> Result<(SignIn, Pending)> {
    let client_id = std::env::var(CLIENT_ID_ENV).unwrap_or_else(|_| CLIENT_ID.to_owned());
    let client_id = client_id.trim();
    ensure!(
        !client_id.is_empty(),
        "This build of Ferrus is not registered with GitHub, so it cannot sign in. Use a token of your account instead."
    );
    start_at(GITHUB, client_id).await
}

async fn start_at(github: &str, client_id: &str) -> Result<(SignIn, Pending)> {
    #[derive(Deserialize)]
    struct Device {
        device_code: String,
        user_code: String,
        verification_uri: String,
        expires_in: u64,
        interval: u64,
    }

    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(PATIENCE)
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let form = [("client_id", client_id), ("scope", SCOPE)];
    let device: Device = post(&client, &format!("{github}/login/device/code"), &form).await?;
    // The frontend opens this address.
    ensure!(
        device.verification_uri.starts_with(github),
        "GitHub answered with an address that is not its own"
    );
    let sign_in = SignIn {
        url: device.verification_uri,
        code: device.user_code,
    };
    let pending = Pending {
        github: github.to_owned(),
        client,
        client_id: client_id.to_owned(),
        device_code: device.device_code,
        interval: Duration::from_secs(device.interval.clamp(1, 60)),
        ends: Instant::now() + Duration::from_secs(device.expires_in.min(3600)),
    };
    Ok((sign_in, pending))
}

impl Pending {
    /// Wait until the user has entered the code.
    pub(in crate::hq::bridge) async fn finish(mut self) -> Result<Secret> {
        #[derive(Deserialize)]
        struct Answer {
            access_token: Option<String>,
            error: Option<String>,
            interval: Option<u64>,
        }

        let url = format!("{}/login/oauth/access_token", self.github);
        let form = [
            ("client_id", self.client_id.as_str()),
            ("device_code", self.device_code.as_str()),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ];
        loop {
            tokio::time::sleep(self.interval).await;
            ensure!(
                Instant::now() < self.ends,
                "The code has expired. Start again."
            );
            let answer: Answer = match post(&self.client, &url, &form).await {
                Ok(answer) => answer,
                // The network may be back before the code expires.
                Err(error) if error.is::<Unreachable>() => continue,
                Err(error) => return Err(error),
            };
            if let Some(token) = answer.access_token {
                return Ok(Secret(token));
            }

            match answer.error.as_deref() {
                Some("authorization_pending") => {}
                Some("slow_down") => {
                    let slower = self.interval + Duration::from_secs(5);
                    let asked = answer
                        .interval
                        .map(|asked| Duration::from_secs(asked.min(60)));
                    self.interval = asked.unwrap_or(slower).max(self.interval);
                }
                Some("access_denied") => bail!("You did not allow it on GitHub"),
                Some("expired_token") => bail!("The code has expired. Start again."),
                Some("device_flow_disabled") => {
                    bail!("The OAuth app of Ferrus on GitHub does not allow the device flow")
                }
                _ => bail!("GitHub did not finish the sign-in"),
            }
        }
    }
}

/// Where Copilot answers the account of this token. GitHub has an address for each plan, and the network of a
/// company may let only that one through.
pub(super) async fn copilot_endpoint(token: &Secret) -> Result<String> {
    copilot_endpoint_at(GRAPHQL, token).await
}

async fn copilot_endpoint_at(graphql: &str, token: &Secret) -> Result<String> {
    const QUERY: &str = "query { viewer { copilotEndpoints { api } } }";
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(PATIENCE / 2)
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let request = client
        .post(graphql)
        .header(AUTHORIZATION, bearer(&token.0)?)
        .header("content-type", "application/json")
        .body(serde_json::json!({ "query": QUERY }).to_string());
    let answer = request.send().await.map_err(|_| Unreachable)?;
    let status = answer.status();
    ensure!(status.is_success(), "GitHub answered {status}");
    let body = answer.bytes().await.map_err(|_| Unreachable)?;
    let body: serde_json::Value =
        serde_json::from_slice(&body).context("GitHub answered something else")?;
    let endpoint = body.pointer("/data/viewer/copilotEndpoints/api");
    let endpoint = endpoint.and_then(|endpoint| endpoint.as_str());
    let endpoint = endpoint.context("GitHub names no address")?;
    // The token goes there.
    ensure!(
        is_copilot(endpoint),
        "GitHub named an address that is not of Copilot"
    );
    Ok(endpoint.trim_end_matches('/').to_owned())
}

fn is_copilot(endpoint: &str) -> bool {
    let host = endpoint.strip_prefix("https://");
    let host = host.map(|host| host.trim_end_matches('/'));
    host.is_some_and(|host| {
        let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-.".contains(&byte);
        host.ends_with(".githubcopilot.com") && host.bytes().all(is_plain)
    })
}

#[derive(Debug, thiserror::Error)]
#[error("No answer from GitHub")]
struct Unreachable;

/// GitHub answers with 200 even when it refuses, so the caller reads the reason.
async fn post<T: DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
    form: &[(&str, &str)],
) -> Result<T> {
    let body = form
        .iter()
        .map(|(name, value)| format!("{name}={}", encoded(value)))
        .collect::<Vec<_>>()
        .join("&");
    let request = client
        .post(url)
        .header(ACCEPT, "application/json")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body);
    let answer = request.send().await.map_err(|_| Unreachable)?;
    let status = answer.status();
    ensure!(
        status.is_success(),
        match status.as_u16() {
            404 => "GitHub does not know the OAuth app of Ferrus".to_owned(),
            _ => format!("GitHub answered {status}"),
        }
    );
    let body = answer.bytes().await.map_err(|_| Unreachable)?;
    // The reason could quote the token.
    serde_json::from_slice(&body).map_err(|_| anyhow::anyhow!("GitHub answered something else"))
}

fn encoded(value: &str) -> String {
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte);
    let mut encoded = String::new();
    for byte in value.bytes() {
        if is_plain(byte) {
            encoded.push(byte.into());
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    /// A GitHub that gives these answers, one after the other. It returns what it was asked.
    async fn github(answers: Vec<String>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (seen, own) = (asked.clone(), url.clone());
        tokio::spawn(async move {
            for answer in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                loop {
                    let mut chunk = [0; 4096];
                    let read = stream.read(&mut chunk).await.unwrap();
                    request.extend_from_slice(&chunk[..read]);
                    let text = String::from_utf8_lossy(&request).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let length = head.lines().find_map(|line| {
                        let (name, value) = line.split_once(": ")?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.parse().ok())?
                    });
                    if body.len() >= length.unwrap_or(0) {
                        seen.lock().unwrap().push(text);
                        break;
                    }
                }
                let answer = answer.replace("OWN", &own);
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        (url, asked)
    }

    const DEVICE: &str = r#"{"device_code":"fixture&device","user_code":"AB12-CD34","verification_uri":"OWN/login/device","expires_in":900,"interval":1}"#;

    #[tokio::test]
    async fn a_sign_in_waits_until_the_user_has_entered_the_code() {
        let answers = [
            DEVICE,
            r#"{"error":"authorization_pending"}"#,
            r#"{"access_token":"fixture-token","token_type":"bearer","scope":"read:user"}"#,
        ];
        let (url, asked) = github(answers.map(str::to_owned).into()).await;
        let (sign_in, pending) = start_at(&url, "fixture-app").await.unwrap();
        assert_eq!(sign_in.code, "AB12-CD34");
        assert_eq!(sign_in.url, format!("{url}/login/device"));
        assert_eq!(
            pending.finish().await.unwrap(),
            Secret("fixture-token".into())
        );
        let asked = asked.lock().unwrap();
        assert!(asked[0].starts_with("POST /login/device/code "));
        assert!(asked[0].contains("user-agent: Ferrus/"));
        assert!(asked[0].ends_with("client_id=fixture-app&scope=read%3Auser"));
        assert!(asked[2].contains("device_code=fixture%26device&grant_type=urn%3Aietf"));
    }

    #[tokio::test]
    async fn a_refusal_ends_the_sign_in() {
        let answers = [DEVICE, r#"{"error":"access_denied"}"#];
        let (url, _) = github(answers.map(str::to_owned).into()).await;
        let (_, pending) = start_at(&url, "fixture-app").await.unwrap();
        let error = pending.finish().await.unwrap_err().to_string();
        assert_eq!(error, "You did not allow it on GitHub");

        let elsewhere = DEVICE.replace("OWN", "https://example.com");
        let (url, _) = github(vec![elsewhere]).await;
        assert!(start_at(&url, "fixture-app").await.is_err());
    }

    #[tokio::test]
    async fn github_says_where_copilot_answers() {
        let endpoint = async |answer: &str| {
            let (url, asked) = github(vec![answer.to_owned()]).await;
            let token = Secret("fixture-token".into());
            let endpoint = copilot_endpoint_at(&format!("{url}/graphql"), &token).await;
            let asked = asked.lock().unwrap().remove(0);
            (endpoint.map_err(|error| error.to_string()), asked)
        };
        let named = |address: &str| {
            serde_json::json!({ "data": { "viewer": { "copilotEndpoints": { "api": address } } } })
                .to_string()
        };
        let business = "https://api.business.githubcopilot.com";
        let (answer, asked) = endpoint(&named(&format!("{business}/"))).await;
        assert_eq!(answer.as_deref(), Ok(business));
        assert!(asked.starts_with("POST /graphql "));
        assert!(asked.contains("authorization: Bearer fixture-token"));
        assert!(asked.contains("copilotEndpoints"));

        for wrong in [
            "http://api.githubcopilot.com",
            "https://githubcopilot.com.example.com",
            "https://example.com/.githubcopilot.com",
            "https://me@api.githubcopilot.com",
        ] {
            assert!(endpoint(&named(wrong)).await.0.is_err(), "{wrong}");
        }
        let nothing =
            r#"{"data":{"viewer":{"copilotEndpoints":null}},"errors":[{"message":"no"}]}"#;
        assert_eq!(
            endpoint(nothing).await.0.unwrap_err(),
            "GitHub names no address"
        );
    }

    /// Run it after a change to the app on GitHub. Nobody enters the code, so nothing is connected.
    #[tokio::test]
    #[ignore = "asks github.com"]
    async fn github_knows_ferrus() {
        let (sign_in, pending) = start_at(GITHUB, CLIENT_ID).await.unwrap();
        assert_eq!(sign_in.url, "https://github.com/login/device");
        assert!(!sign_in.code.is_empty());
        assert!(pending.ends > Instant::now());
    }
}
