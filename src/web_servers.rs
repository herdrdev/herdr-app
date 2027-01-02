//! Detects local dev servers (listening TCP ports) so the browser start page
//! can offer them as one-click cards, scoped to the active Space's folder.
//!
//! The pipeline mirrors how editor browsers (e.g. Orca) surface running
//! servers: list listening sockets with their owning pid, resolve each pid's
//! working directory, then (in `window.rs`) keep the ones whose directory sits
//! inside the active Space's folder. Local machine only — a remote Space's
//! servers are not reachable as `localhost` here.

use std::path::PathBuf;

/// One listening TCP server found on this machine.
#[derive(Clone, Debug, PartialEq)]
pub struct DetectedServer {
    /// Host to connect to (loopback/wildcard binds are normalized to localhost).
    pub host: String,
    pub port: u16,
    pub pid: u64,
    /// The owning process's command name, e.g. `node`, `vite`.
    pub process: String,
    /// The owning process's working directory, used to attribute it to a Space.
    pub cwd: Option<PathBuf>,
}

impl DetectedServer {
    pub fn url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }
    /// What the card shows as its address, e.g. `localhost:3000`.
    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// lsof lives in a fixed system path; a GUI app's PATH may not include it.
#[cfg(target_os = "macos")]
const LSOF: &str = "/usr/sbin/lsof";
#[cfg(target_os = "linux")]
const LSOF: &str = "lsof";

/// Scan listening TCP servers on the local machine, with each one's owning
/// process command and working directory resolved. Blocking (runs `lsof`); call
/// it off the UI thread.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn scan() -> Vec<DetectedServer> {
    // -n/-P: no DNS/port-name lookups (fast). -Fpcn: machine-readable fields
    // pid, command, name. -sTCP:LISTEN: listening sockets only.
    let output = crate::spawn::command(LSOF)
        .args(["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpcn"])
        .output();
    let Ok(output) = output else { return Vec::new() };
    let mut servers = parse_lsof(&String::from_utf8_lossy(&output.stdout));
    for server in &mut servers {
        server.cwd = crate::process_cwd::read(server.pid);
    }
    servers
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn scan() -> Vec<DetectedServer> {
    Vec::new()
}

/// Parse `lsof -Fpcn` output: one `p<pid>` then `c<command>` per process,
/// followed by an `n<host:port>` line per listening socket.
fn parse_lsof(text: &str) -> Vec<DetectedServer> {
    let mut out: Vec<DetectedServer> = Vec::new();
    // A process often binds the same port on both IPv4 and IPv6: show it once.
    let mut seen: std::collections::HashSet<(u64, u16)> = std::collections::HashSet::new();
    let mut pid: u64 = 0;
    let mut command = String::new();
    for line in text.lines() {
        let Some(tag) = line.chars().next() else { continue };
        let rest = &line[tag.len_utf8()..];
        match tag {
            'p' => {
                pid = rest.parse().unwrap_or(0);
                command.clear();
            }
            'c' => command = rest.to_string(),
            'n' => {
                if let Some((host, port)) = parse_endpoint(rest)
                    && seen.insert((pid, port))
                {
                    out.push(DetectedServer {
                        host,
                        port,
                        pid,
                        process: command.clone(),
                        cwd: None,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// `127.0.0.1:3000` | `*:3000` | `[::1]:3000` -> (connect host, port).
/// Wildcard and IPv6-loopback binds are reachable as `localhost`.
fn parse_endpoint(name: &str) -> Option<(String, u16)> {
    let colon = name.rfind(':')?;
    let host = name[..colon].trim_start_matches('[').trim_end_matches(']');
    let port: u16 = name[colon + 1..].parse().ok()?;
    if port == 0 {
        return None;
    }
    let host = match host {
        "*" | "0.0.0.0" | "::" | "" => "localhost",
        "::1" => "localhost",
        other => other,
    };
    Some((host.to_string(), port))
}

/// What probing a server's `/` found: a page's title and raw favicon bytes.
/// `probe` returns `None` when the server isn't an HTML page (filtering out
/// databases, system agents, and other non-web listeners).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageProbe {
    pub title: Option<String>,
    pub favicon: Option<Vec<u8>>,
}

/// GET the server's root over HTTP (via curl, which handles redirects, chunked
/// transfer, and gzip). Returns a probe only for HTML pages. Blocking.
pub fn probe(host: &str, port: u16) -> Option<PageProbe> {
    let base = format!("http://{host}:{port}");
    let html = curl_text(&format!("{base}/"))?;
    if !looks_like_html(&html) {
        return None;
    }
    let favicon = favicon_href(&html)
        .map(|href| join_url(&base, &href))
        .or_else(|| Some(format!("{base}/favicon.ico")))
        .and_then(|url| curl_bytes(&url))
        .filter(|b| !b.is_empty());
    Some(PageProbe {
        title: extract_title(&html),
        favicon,
    })
}

/// Fetch a URL's text body, capped in size and time. `None` on any error.
fn curl_text(url: &str) -> Option<String> {
    let out = crate::spawn::command("curl")
        .args(["-sL", "--compressed", "-m", "2", "--max-filesize", "3000000", "-A", "Herdr", url])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Fetch a URL's raw bytes (for a favicon); `-f` so HTTP errors yield nothing.
fn curl_bytes(url: &str) -> Option<Vec<u8>> {
    let out = crate::spawn::command("curl")
        .args(["-sLf", "-m", "2", "--max-filesize", "1000000", "-A", "Herdr", url])
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

fn looks_like_html(body: &str) -> bool {
    let head = body.get(..body.len().min(4096)).unwrap_or(body).to_ascii_lowercase();
    ["<!doctype html", "<html", "<head", "<title", "<meta", "<body"]
        .iter()
        .any(|needle| head.contains(needle))
}

fn title_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?is)<title[^>]*>(.*?)</title>").unwrap())
}

fn extract_title(html: &str) -> Option<String> {
    let raw = title_regex().captures(html)?.get(1)?.as_str();
    let text = decode_entities(raw);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = text.chars().take(120).collect();
    (!text.is_empty()).then_some(text)
}

fn link_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?is)<link\b[^>]*>").unwrap())
}

/// The href of the first `<link rel="...icon...">`, if any.
fn favicon_href(html: &str) -> Option<String> {
    link_regex().find_iter(html).find_map(|m| {
        let tag = m.as_str();
        let rel = tag_attr(tag, "rel")?;
        if !rel.to_ascii_lowercase().contains("icon") {
            return None;
        }
        tag_attr(tag, "href").filter(|h| !h.is_empty())
    })
}

/// Value of an HTML attribute within a single tag (either quote style).
fn tag_attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.match_indices(name).find(|&(i, _)| {
        // Preceded by whitespace and followed by `=` (allowing spaces).
        tag[..i].chars().last().is_none_or(char::is_whitespace)
            && tag[i + name.len()..].trim_start().starts_with('=')
    })?;
    let after = tag[at.0 + name.len()..].trim_start();
    let after = after.strip_prefix('=')?.trim_start();
    let (quote, rest) = after.split_at(after.chars().next().filter(|c| *c == '"' || *c == '\'').map(char::len_utf8)?);
    rest.find(quote).map(|end| rest[..end].to_string())
}

/// Resolve a (possibly relative) favicon href against the server's base URL.
fn join_url(base: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else if let Some(rest) = href.strip_prefix("//") {
        format!("http://{rest}")
    } else if href.starts_with('/') {
        format!("{base}{href}")
    } else {
        format!("{base}/{href}")
    }
}

fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_title_and_decodes_entities() {
        let html = "<html><head><title>  Vite &amp; React\n</title></head>";
        assert_eq!(extract_title(html).as_deref(), Some("Vite & React"));
    }

    #[test]
    fn finds_favicon_href_with_either_quotes() {
        let html = r#"<link rel="shortcut icon" href="/favicon.png"><link rel='stylesheet' href='x'>"#;
        assert_eq!(favicon_href(html).as_deref(), Some("/favicon.png"));
        assert_eq!(favicon_href("<link rel=stylesheet href=x>"), None);
    }

    #[test]
    fn joins_urls() {
        assert_eq!(join_url("http://localhost:3000", "/a.ico"), "http://localhost:3000/a.ico");
        assert_eq!(join_url("http://localhost:3000", "a.ico"), "http://localhost:3000/a.ico");
        assert_eq!(join_url("http://localhost:3000", "https://cdn/x.ico"), "https://cdn/x.ico");
    }

    #[test]
    fn html_detection() {
        assert!(looks_like_html("<!DOCTYPE html><html>"));
        assert!(!looks_like_html("{\"json\":true}"));
    }

    #[test]
    fn parses_fields_and_dedupes_ipv4_ipv6() {
        let out = parse_lsof("p123\ncnode\nn127.0.0.1:3000\nn[::1]:3000\np456\ncvite\nn*:5173\n");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].process, "node");
        assert_eq!((out[0].host.as_str(), out[0].port), ("127.0.0.1", 3000));
        assert_eq!((out[1].host.as_str(), out[1].port), ("localhost", 5173));
    }

    #[test]
    fn endpoint_normalizes_wildcard_and_ipv6() {
        assert_eq!(parse_endpoint("*:8080"), Some(("localhost".into(), 8080)));
        assert_eq!(parse_endpoint("[::1]:9229"), Some(("localhost".into(), 9229)));
        assert_eq!(parse_endpoint("127.0.0.1:0"), None);
    }
}
