//! Linux side of the settings the audio stack owns: clock source (ALSA) and sample rate
//! (PipeWire). `platform/macos/audio.rs` offers the same two functions.

use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// The clock selector is a UAC class control owned by snd-usb-audio, which exposes it as an
/// ALSA control; going through ALSA avoids fighting the driver over the interface.
pub(crate) fn set_clock_source(source: i32) -> Result<(), String> {
    // shortcut: assumes the ALSA card id is "iD2"; look the card up by USB id if a second iD2 is connected.
    run_helper("amixer", &["-q", "-c", "iD2", "cset", "name=Audient Clock Selector Clock Source", &source.to_string()])
        .map_err(|e| format!("Changing the clock source failed: {e}"))
}

/// PipeWire opens the iD2 at its graph rate, so the rate is set there: immediately through
/// `clock.force-rate`, and in a config file of idmix's own so it survives restarts.
/// 48 kHz (PipeWire's default) removes the file instead.
pub(crate) fn set_sample_rate(rate: i32) -> Result<(), String> {
    let saved = save_rate(rate).map_err(|e| format!("Saving the sample rate for PipeWire failed: {e}"));
    let force = if rate == 48000 { 0 } else { rate };
    run_helper("pw-metadata", &["-n", "settings", "0", "clock.force-rate", &force.to_string()])
        .map_err(|e| format!("Changing the sample rate failed: {e}"))?;
    saved
}

fn save_rate(rate: i32) -> std::io::Result<()> {
    let Some(file) = crate::state::config_dir()
        .and_then(|d| d.parent().map(|c| c.join("pipewire/pipewire.conf.d/idmix-rate.conf")))
    else {
        return Ok(());
    };
    if rate == 48000 {
        return std::fs::remove_file(&file)
            .or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    }
    let text = format!(
        "# Written by idmix (Device → Sample rate). Choose 48 kHz there to remove it.\n\
         context.properties = {{\n    default.clock.rate = {rate}\n    default.clock.allowed-rates = [ {rate} ]\n}}\n"
    );
    let tmp = file.with_extension("tmp");
    std::fs::create_dir_all(file.parent().unwrap_or(&file))?;
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &file)
}

fn run_helper(program: &str, args: &[&str]) -> std::io::Result<()> {
    // Runs on the device worker, but must also bound shutdown's join of that worker.
    let mut child = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).spawn()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(std::io::Error::other(format!("{program} exited with {status}"))),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match result {
                    Err(e) => e,
                    _ => std::io::Error::new(std::io::ErrorKind::TimedOut, format!("{program} timed out")),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_helpers_report_failure_and_kill_a_hung_process() {
        let failure = run_helper("sh", &["-c", "exit 7"]).unwrap_err();
        assert!(failure.to_string().contains("exit status: 7"));
        let timeout = run_helper("sleep", &["30"]).unwrap_err();
        assert_eq!(timeout.kind(), std::io::ErrorKind::TimedOut);
    }
}
