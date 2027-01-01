//! "Check for Updates": compares the built commit with GitHub's main branch, only on request.

use adw::prelude::*;
use gtk::{gio, glib};

const UNKNOWN: &str = "This copy can’t be compared with GitHub, probably because it was built from changes that aren’t published.";

/// `response` is the API's JSON with the HTTP status code on a final line.
fn message(response: &str) -> String {
    let (body, code) = response.rsplit_once('\n').unwrap_or((response, ""));
    if code == "404" {
        return UNKNOWN.to_owned();
    }
    // The comparison's own "status" comes before the ones listed per file.
    let status = body.split_once("\"status\"").and_then(|(_, rest)| rest.split('"').nth(1));
    match (code, status) {
        ("200", Some("identical")) => "idmix is up to date.".to_owned(),
        ("200", Some("ahead")) => {
            "A newer version is available. In your idmix folder, run:\n\ngit pull && sh platform/linux/install.sh".to_owned()
        }
        ("200", _) => UNKNOWN.to_owned(),
        _ => "Could not check GitHub. Try again later.".to_owned(),
    }
}

fn fetch() -> String {
    // Set by platform/linux/install.sh; absent in a plain `cargo build`.
    let Some(commit) = option_env!("IDMIX_COMMIT").filter(|c| !c.is_empty()) else { return UNKNOWN.to_owned() };
    let url = format!("https://api.github.com/repos/hanstammiste/idmix/compare/{commit}...main?per_page=1");
    match std::process::Command::new("curl").args(["-sS", "-m", "15", "-w", "\n%{http_code}", &url]).output() {
        Ok(out) => message(&String::from_utf8_lossy(&out.stdout)),
        Err(e) => format!("Checking for updates needs curl: {e}"),
    }
}

pub(crate) fn check(parent: Option<gtk::Window>) {
    glib::spawn_future_local(async move {
        let Ok(mut text) = gio::spawn_blocking(fetch).await else { return };
        // Reinstalling without the flag would make a writing copy read-only.
        if idmix_core::session::writes_enabled() {
            text = text.replace("install.sh", "install.sh --writes");
        }
        let dialog = adw::AlertDialog::new(Some("Updates"), Some(&text));
        dialog.add_response("ok", "OK");
        dialog.present(parent.as_ref());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_comparison_status_not_a_file_status() {
        let reply = |s: &str| format!("{{ \"status\": \"{s}\", \"files\": [{{\"status\":\"modified\"}}]}}\n200");
        assert_eq!(message(&reply("identical")), "idmix is up to date.");
        assert!(message(&reply("ahead")).starts_with("A newer version"));
        assert_eq!(message(&reply("diverged")), UNKNOWN);
        assert_eq!(message("{}\n404"), UNKNOWN);
        assert!(message("\n000").starts_with("Could not check"));
    }
}
