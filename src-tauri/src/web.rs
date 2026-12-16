//! Web pages for the assistant's research. The webview can't read other sites
//! itself (cross-origin rules), so it asks here for the bytes and turns them
//! into text.
//!
//! Only the public internet can be reached: an address the model got from a
//! page or a document must never open something on this computer or the local
//! network. Names are checked after they resolve, so a public name pointing at
//! a private address is refused too, and so is a redirect to one.

use crate::error::AppError;
use futures_util::StreamExt;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use reqwest::{Client, Url, header};
use serde::Serialize;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tauri::ipc::Response;

/// Pages and PDFs larger than this aren't read.
const MAX_BYTES: usize = 30 << 20;
const TIMEOUT: Duration = Duration::from_secs(40);
const MAX_REDIRECTS: usize = 8;
const PRIVATE: &str =
    "That address is on this computer or the local network. Only public web pages can be read.";

/// What came back, sent before the bytes as one line of JSON.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PageHead {
    /// Where the redirects ended.
    url: String,
    content_type: String,
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b)) // carrier NAT, also Tailscale
        || (a == 198 && (18..20).contains(&b))
        || (a == 192 && b == 0 && c == 0))
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let s = ip.segments();
    // NAT64 carries an IPv4 address at its end.
    if s[0] == 0x64 && s[1] == 0xff9b {
        let [.., a, b, c, d] = ip.octets();
        return is_public_v4(Ipv4Addr::new(a, b, c, d));
    }
    // Global unicast only (2000::/3), without 6to4 and Teredo tunnels.
    (s[0] & 0xe000) == 0x2000 && s[0] != 0x2002 && !(s[0] == 0x2001 && s[1] == 0)
}

/// False for an address written as a private or local IP; names are checked when they resolve.
fn may_open(url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let host = url.host_str().unwrap_or_default();
    match host.trim_start_matches('[').trim_end_matches(']').parse() {
        Ok(ip) => is_public(ip),
        Err(_) => !host.is_empty(),
    }
}

/// Resolves names to public addresses only.
#[derive(Debug)]
struct PublicDns;

impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|a| is_public(a.ip()))
                .collect();
            if found.is_empty() {
                return Err(PRIVATE.into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

fn client() -> Result<&'static Client, AppError> {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = Client::builder()
        .user_agent(concat!(
            "Mozilla/5.0 (compatible; Tantou/",
            env!("CARGO_PKG_VERSION"),
            ")"
        ))
        .timeout(TIMEOUT)
        .no_proxy() // A proxy would do the name lookups, past the check above.
        .dns_resolver(Arc::new(PublicDns))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() > MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if may_open(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error(PRIVATE)
            }
        }))
        .build()
        .map_err(|e| AppError::Internal(format!("the web client didn't start: {e}")))?;
    Ok(CLIENT.get_or_init(|| client))
}

/// The innermost reason, which says more than "error sending request".
fn reason(error: &reqwest::Error) -> String {
    let mut cause: &dyn std::error::Error = error;
    while let Some(next) = cause.source() {
        cause = next;
    }
    cause.to_string()
}

/// The bytes of a public web page or file, after one line of JSON saying what they are.
#[tauri::command]
pub async fn web_fetch(url: String) -> Result<Response, AppError> {
    let fail = |m: String| AppError::Ai(m);
    let url = Url::parse(url.trim()).map_err(|_| fail("That isn't a web address.".into()))?;
    if !may_open(&url) {
        return Err(fail(PRIVATE.into()));
    }
    let response = client()?
        .get(url)
        .header(
            header::ACCEPT,
            "text/html,application/xhtml+xml,application/pdf,text/*;q=0.9,*/*;q=0.5",
        )
        .send()
        .await
        .map_err(|e| {
            fail(if e.is_timeout() {
                "The page took too long to answer.".into()
            } else {
                format!("Couldn't open the page: {}", reason(&e))
            })
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(fail(format!("The site answered with an error ({status}).")));
    }
    let head = PageHead {
        url: response.url().to_string(),
        content_type: response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned(),
    };
    let mut out = serde_json::to_vec(&head).map_err(|e| AppError::Internal(e.to_string()))?;
    out.push(b'\n');
    let limit = out.len() + MAX_BYTES;
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|e| fail(format!("The page stopped loading: {}", reason(&e))))?;
        if out.len() + chunk.len() > limit {
            return Err(fail("The page is too large (over 30 MB).".into()));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(Response::new(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opens(address: &str) -> bool {
        Url::parse(address).is_ok_and(|url| may_open(&url))
    }

    #[test]
    fn may_open_should_accept_public_addresses() {
        let public = [
            "https://example.com/a?b=c",
            "http://8.8.8.8/",
            "https://[2606:4700:4700::1111]/",
        ];
        assert!(public.iter().all(|a| opens(a)));
    }

    #[test]
    fn may_open_should_refuse_this_computer_and_local_networks() {
        let private = [
            "http://127.0.0.1:8080/",
            "http://2130706433/", // 127.0.0.1 as one number
            "http://10.10.50.103/",
            "http://192.168.1.1/",
            "http://100.64.0.9:8090/",
            "http://169.254.169.254/latest/meta-data",
            "http://[::1]/",
            "http://[::ffff:10.0.0.1]/",
            "http://[64:ff9b::a00:1]/",
            "http://[fd00::1]/",
            "file:///C:/Windows/win.ini",
        ];
        let opened: Vec<_> = private.iter().filter(|a| opens(a)).collect();
        assert!(opened.is_empty(), "{opened:?}");
    }

    #[tokio::test]
    async fn public_dns_should_refuse_names_of_this_computer() {
        let name = "localhost".parse().expect("a valid name");
        assert!(PublicDns.resolve(name).await.is_err());
    }
}
