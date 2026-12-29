//! Fetch what a skill URL serves, within a size limit and only from the public internet.
//!
//! The address that was checked is the address connected to, and every redirect is checked again,
//! so a URL cannot be used to reach a service on this machine or its network.

use anyhow::{Context, Result, bail, ensure};
use reqwest::{Url, header::LOCATION};
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

const MAX_DOWNLOAD: usize = 5 * 1024 * 1024;
const REDIRECTS: usize = 5;
const TIMEOUT: Duration = Duration::from_secs(30);

pub(super) async fn get(url: &str) -> Result<Vec<u8>> {
    let mut url = parse(url)?;
    for _ in 0..=REDIRECTS {
        let host = url.host_str().context("The URL names no host")?.to_owned();
        let port = url.port_or_known_default().unwrap_or(443);
        let addresses: Vec<SocketAddr> =
            tokio::net::lookup_host((host.trim_matches(['[', ']']), port))
                .await
                .with_context(|| format!("{host} does not resolve"))?
                .collect();
        ensure!(
            !addresses.is_empty() && addresses.iter().all(|address| is_public(address.ip())),
            "{host} is not on the public internet"
        );

        let mut response = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(&host, &addresses)
            .build()?
            .get(url.clone())
            .send()
            .await
            .map_err(|error| error.without_url())
            .with_context(|| format!("No answer from {host}"))?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .with_context(|| format!("{host} redirects nowhere"))?;
            url = parse(url.join(location)?.as_str())?;
            continue;
        }

        ensure!(
            response.status().is_success(),
            "{host} answered {}",
            response.status()
        );
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                body.len() + chunk.len() <= MAX_DOWNLOAD,
                "The skill is larger than {} MB",
                MAX_DOWNLOAD / 1024 / 1024
            );
            body.extend_from_slice(&chunk);
        }
        return Ok(body);
    }

    bail!("The URL redirects more than {REDIRECTS} times")
}

pub(super) fn parse(url: &str) -> Result<Url> {
    let url = Url::parse(url.trim()).context("This is not a URL")?;
    ensure!(url.scheme() == "https", "Only https URLs are allowed");
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "The URL must not carry credentials"
    );
    Ok(url)
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_documentation()
                || ip.is_multicast()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (18..20).contains(&b)))
        }
        IpAddr::V6(ip) => {
            if let Some(ip) = ip.to_ipv4_mapped() {
                return is_public(IpAddr::V4(ip));
            }

            // Global unicast without the documentation and translation ranges.
            let [first, second, ..] = ip.segments();
            (0x2000..0x4000).contains(&first)
                && first != 0x2002
                && !(first == 0x2001 && (second == 0x0db8 || second == 0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_urls_without_credentials_are_fetched() {
        assert!(parse(" https://example.com/skill.zip ").is_ok());
        for url in [
            "http://example.com/skill.zip",
            "file:///etc/passwd",
            "https://user:pass@example.com/skill.zip",
            "skill.zip",
        ] {
            assert!(parse(url).is_err(), "{url}");
        }
    }

    #[test]
    fn local_and_reserved_addresses_are_not_public() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "::",
            "fc00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "2002:7f00:1::",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "140.82.112.3", "2606:4700:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn a_local_address_is_never_connected_to() {
        let error = get("https://127.0.0.1:1/skill.zip").await.unwrap_err();
        assert!(error.to_string().contains("not on the public internet"));
    }
}
