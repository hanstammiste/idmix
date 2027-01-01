//! Checks GitHub's latest published release, only on request.

use adw::prelude::*;
use gtk::{gio, glib};

const API: &str = "https://api.github.com/repos/hanstammiste/idmix/releases/latest";
const RELEASES: &str = "https://github.com/hanstammiste/idmix/releases/latest";
const UNAVAILABLE: &str = "Could not check GitHub. Try again later.";
const UNKNOWN: &str = "Could not compare the app version with the latest release.";

// The only value we need is a top-level ASCII version tag; skip nested objects and strings.
fn release_tag(body: &str) -> Option<&str> {
    let mut depth = 0u32;
    let mut bytes = body.bytes().enumerate();
    while let Some((i, byte)) = bytes.next() {
        match byte {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.checked_sub(1)?,
            b'"' => {
                let end = loop {
                    match bytes.next()? {
                        (_, b'\\') => { bytes.next()?; }
                        (end, b'"') => break end,
                        _ => {}
                    }
                };
                if depth == 1 && &body[i + 1..end] == "tag_name"
                    && let Some(value) = body[end + 1..].trim_start().strip_prefix(':')
                {
                    return value.trim_start().strip_prefix('"')?.split_once('"').map(|(tag, _)| tag);
                }
            }
            _ => {}
        }
    }
    None
}

fn version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.');
    let mut next = || {
        let part = parts.next()?;
        part.bytes().all(|b| b.is_ascii_digit()).then(|| part.parse().ok()).flatten()
    };
    let version = [next()?, next()?, next()?];
    parts.next().is_none().then_some(version)
}

fn message(response: &str, current: &str) -> (String, bool) {
    let (body, code) = response.rsplit_once('\n').unwrap_or((response, ""));
    match code {
        "404" => ("No releases yet.".to_owned(), false),
        "200" => {
            let Some(tag) = release_tag(body) else { return (UNKNOWN.to_owned(), false) };
            let Some(latest) = tag.strip_prefix('v').and_then(version) else { return (UNKNOWN.to_owned(), false) };
            let Some(current) = version(current) else { return (UNKNOWN.to_owned(), false) };
            if latest > current {
                (format!("A newer version ({tag}) is available."), true)
            } else {
                ("idmix is up to date.".to_owned(), false)
            }
        }
        _ => (UNAVAILABLE.to_owned(), false),
    }
}

fn fetch() -> (String, bool) {
    match std::process::Command::new("curl").args(["-sS", "-m", "15", "-w", "\n%{http_code}", API]).output() {
        Ok(out) if out.status.success() => message(&String::from_utf8_lossy(&out.stdout), env!("CARGO_PKG_VERSION")),
        Ok(_) => (UNAVAILABLE.to_owned(), false),
        Err(e) => (format!("Checking for updates needs curl: {e}"), false),
    }
}

pub(crate) fn check(parent: Option<gtk::Window>) {
    glib::spawn_future_local(async move {
        let Ok((text, newer)) = gio::spawn_blocking(fetch).await else { return };
        let dialog = adw::AlertDialog::new(Some("Updates"), Some(&text));
        if newer {
            dialog.set_extra_child(Some(&gtk::LinkButton::new(RELEASES)));
        }
        dialog.add_response("ok", "OK");
        dialog.set_default_response(Some("ok"));
        dialog.present(parent.as_ref());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_latest_release_tag_numerically() {
        let check = |tag: &str| message(&format!("{{\"assets\":[{{\"tag_name\":\"v99.0.0\"}}],\"tag_name\": \"{tag}\"}}\n200"), "0.9.0");
        assert_eq!(check("v0.10.0"), ("A newer version (v0.10.0) is available.".to_owned(), true));
        assert_eq!(check("v0.9.0"), ("idmix is up to date.".to_owned(), false));
        assert_eq!(check("v0.8.9"), check("v0.9.0"));
        assert_eq!(check("dev").0, UNKNOWN);
        assert_eq!(message("{}\n404", "0.9.0").0, "No releases yet.");
        assert_eq!(message("\n000", "0.9.0").0, UNAVAILABLE);
    }
}
