//! HTTP and HTTPS through the system's `curl`. A plugin can't bring its own TLS: that needs a
//! native library the game already has linked, and the launcher refuses a second one.
use std::io::Write;
use std::process::{Command, Stdio};

use crate::words::{say, with};

/// A quoted value of a curl config file. Control characters can't be in any value here.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars().filter(|c| !c.is_control()) {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn config(url: &str, token: &str, body: Option<&str>) -> String {
    let mut c = String::new();
    let mut line = |k: &str, v: &str| c += &format!("{k} = {}\n", quoted(v));
    line("url", url);
    line("proto", "=http,https");
    line("connect-timeout", "10");
    line("max-time", "60");
    line("max-filesize", "134217728");
    line("user-agent", "chesttracker");
    line("header", "Expect:");
    line("write-out", "%{http_code}");
    if !token.is_empty() {
        line("header", &format!("X-CMSync-Token: {token}"));
    }
    if let Some(b) = body {
        line("header", "Content-Type: application/json");
        line("data-raw", b);
    }
    c + "silent\nshow-error\ngloboff\nhttp1.1\n"
}

/// Asks for `url` and gives the status and the body; it is a POST when there is a body to send.
/// Redirects are not followed: they would carry the key elsewhere.
pub fn call(url: &str, token: &str, body: Option<&str>) -> Result<(u16, Vec<u8>), String> {
    let mut cmd = Command::new("curl");
    // The user's own curl settings stay out of it, and all of it goes through stdin: arguments
    // can be read by every program.
    cmd.args(["-q", "-K", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let mut child = cmd.spawn().map_err(|e| with("could not run curl ({}); it has to be installed", &[&e]))?;
    let wrote = child.stdin.take().map(|mut i| i.write_all(config(url, token, body).as_bytes()));
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        let why = why.trim().strip_prefix("curl: ").unwrap_or(why.trim()).chars().take(160).collect::<String>();
        return Err(if why.is_empty() { say("curl failed").into() } else { why });
    }
    if let Some(Err(e)) = wrote {
        return Err(e.to_string());
    }
    // The status is the last three bytes.
    let mut bytes = out.stdout;
    let code = bytes.split_off(bytes.len().saturating_sub(3));
    let code = std::str::from_utf8(&code).ok().and_then(|c| c.parse().ok()).ok_or(say("an answer with no HTTP status"))?;
    Ok((code, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_cannot_break_out_of_their_line() {
        assert_eq!(quoted("a\"b\\c\nurl = x"), "\"a\\\"b\\\\curl = x\"");
        let c = config("http://a.b", "k\"\nproxy = evil", Some("{\"a\":\"\\n\"}"));
        assert!(!c.lines().any(|l| l.starts_with("proxy")));
        assert!(c.contains("write-out = \"%{http_code}\""));
    }

    #[test]
    fn a_closed_port_is_an_error() {
        assert!(call("http://127.0.0.1:9", "", None).is_err());
    }
}
