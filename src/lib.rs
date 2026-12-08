#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-boot-failure-recovery: boot health diagnostics.
//!
//! Inspired by Debian's `systemd-analyze`/`bootlogd` recovery flow and
//! BSD `dmesg` triage: collects this-boot kernel errors from the journal,
//! failed systemd units, and produces a categorized report with
//! recovery suggestions. Read-only; no automatic remediation.

use std::process::Command;

/// journalctl binary (`$SIGMAOS_JOURNALCTL` override).
pub fn journalctl_bin() -> String {
    std::env::var("SIGMAOS_JOURNALCTL").unwrap_or_else(|_| "journalctl".into())
}

/// systemctl binary (`$SIGMAOS_SYSTEMCTL` override).
pub fn systemctl_bin() -> String {
    std::env::var("SIGMAOS_SYSTEMCTL").unwrap_or_else(|_| "systemctl".into())
}

fn run_stdout(bin: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run {bin}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(format!(
            "{bin} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// One kernel/journal error line from this boot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootError {
    /// Priority tag stripped from output (err/crit/alert/emerg).
    pub priority: String,
    /// Message text.
    pub message: String,
}

/// A failed systemd unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedUnit {
    /// Unit name, e.g. `casper-md5check.service`.
    pub unit: String,
    /// Load state (usually `loaded`).
    pub load: String,
    /// Active state (usually `failed`).
    pub active: String,
    /// Sub state (e.g. `failed`, `dead`).
    pub sub: String,
    /// Description column when present.
    pub description: String,
}

/// Category buckets used for the report and suggestions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ErrorClass {
    /// Kernel/hardware/driver messages.
    Kernel,
    /// Filesystem/mount related.
    Filesystem,
    /// Failed systemd service units.
    Service,
    /// Firmware/ACPI/TPM related.
    Firmware,
    /// Other/unclassified.
    Other,
}

/// Classify a journal error message.
pub fn classify(message: &str) -> ErrorClass {
    let m = message.to_lowercase();
    if m.contains("kernel:")
        || m.contains("acpi")
        || m.contains("tpm")
        || m.contains("firmware")
        || m.contains("microcode")
    {
        if m.contains("filesystem") || m.contains("ext4") || m.contains("btrfs") {
            return ErrorClass::Filesystem;
        }
        if m.contains("acpi") || m.contains("tpm") || m.contains("firmware") {
            return ErrorClass::Firmware;
        }
        ErrorClass::Kernel
    } else if m.contains("mount") || m.contains("fsck") || m.contains("filesystem") {
        ErrorClass::Filesystem
    } else {
        ErrorClass::Other
    }
}

/// Parse `journalctl -b -p err..alert -o cat` style output into errors.
/// Each non-empty line is one message; we keep the raw text.
pub fn parse_journal_errors(text: &str) -> Vec<BootError> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| BootError {
            priority: "err".into(),
            message: l.to_string(),
        })
        .collect()
}

/// Parse `systemctl --failed --no-legend --plain` output:
/// `UNIT LOAD ACTIVE SUB DESCRIPTION`
pub fn parse_failed_units(text: &str) -> Vec<FailedUnit> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches(['●', '*', ' ']).trim();
        if line.is_empty() || line.starts_with("UNIT") || line.starts_with("Legend") {
            continue;
        }
        let toks: Vec<&str> = line.split_whitespace().collect();
        if toks.len() < 4 || toks[2] != "failed" {
            continue;
        }
        out.push(FailedUnit {
            unit: toks[0].to_string(),
            load: toks[1].to_string(),
            active: toks[2].to_string(),
            sub: toks[3].to_string(),
            description: toks.get(4..).map(|d| d.join(" ")).unwrap_or_default(),
        });
    }
    out
}

/// Full boot health report.
#[derive(Debug, Clone, Default)]
pub struct BootReport {
    pub errors: Vec<BootError>,
    pub failed_units: Vec<FailedUnit>,
}

impl BootReport {
    pub fn is_healthy(&self) -> bool {
        self.errors.is_empty() && self.failed_units.is_empty()
    }

    /// Count errors per class.
    pub fn class_counts(&self) -> Vec<(ErrorClass, usize)> {
        let mut counts = vec![
            (ErrorClass::Kernel, 0),
            (ErrorClass::Filesystem, 0),
            (ErrorClass::Service, 0),
            (ErrorClass::Firmware, 0),
            (ErrorClass::Other, 0),
        ];
        for e in &self.errors {
            let c = classify(&e.message);
            if let Some(slot) = counts.iter_mut().find(|(k, _)| *k == c) {
                slot.1 += 1;
            }
        }
        for _ in &self.failed_units {
            if let Some(slot) = counts.iter_mut().find(|(k, _)| *k == ErrorClass::Service) {
                slot.1 += 1;
            }
        }
        counts.retain(|(_, n)| *n > 0);
        counts
    }

    /// Human/machine actionable suggestions.
    pub fn suggestions(&self) -> Vec<String> {
        let mut s = Vec::new();
        let classes = self.class_counts();
        if classes.iter().any(|(c, _)| *c == ErrorClass::Filesystem) {
            s.push("filesystem errors: run fsck on the affected device".into());
        }
        if classes.iter().any(|(c, _)| *c == ErrorClass::Firmware) {
            s.push("firmware/ACPI errors: check for BIOS/UEFI updates".into());
        }
        if !self.failed_units.is_empty() {
            s.push(format!(
                "{} failed unit(s): inspect with `systemctl status <unit>`",
                self.failed_units.len()
            ));
        }
        if !self.errors.is_empty() && classes.iter().all(|(c, _)| *c == ErrorClass::Kernel) {
            s.push("kernel errors only: likely driver issue — try older kernel".into());
        }
        if s.is_empty() && !self.is_healthy() {
            s.push("review errors above; check journalctl -b -p err".into());
        }
        s
    }
}

/// Collect a report from the live system.
pub fn collect() -> Result<BootReport, String> {
    let mut report = BootReport::default();
    // err..alert covers err, crit, alert, emerg.
    match run_stdout(
        &journalctl_bin(),
        &["-b", "-p", "err..alert", "-o", "cat", "--no-pager"],
    ) {
        Ok(text) => report.errors = parse_journal_errors(&text),
        Err(e) => eprintln!("warning: journalctl: {e}"),
    }
    match run_stdout(
        &systemctl_bin(),
        &["--failed", "--no-legend", "--plain", "--no-pager"],
    ) {
        Ok(text) => report.failed_units = parse_failed_units(&text),
        Err(e) => eprintln!("warning: systemctl: {e}"),
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_journal() {
        let text = "kernel: ACPI Error: ...\nbluetoothd: profiles/sap failed\n\n";
        let errs = parse_journal_errors(text);
        assert_eq!(errs.len(), 2);
        assert_eq!(errs[0].message, "kernel: ACPI Error: ...");
    }

    #[test]
    fn parse_units() {
        let text = "casper-md5check.service loaded failed failed casper-md5check Verify Live ISO checksums\n\
                    foo.service        loaded active exited  Some Service\n";
        let units = parse_failed_units(text);
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].unit, "casper-md5check.service");
        assert!(units[0].description.contains("Verify"));
    }

    #[test]
    fn classify_and_report() {
        let mut r = BootReport::default();
        r.errors.push(BootError {
            priority: "err".into(),
            message: "kernel: EXT4-fs error".into(),
        });
        r.failed_units.push(FailedUnit {
            unit: "x.service".into(),
            load: "loaded".into(),
            active: "failed".into(),
            sub: "failed".into(),
            description: String::new(),
        });
        assert!(!r.is_healthy());
        let sugg = r.suggestions();
        assert!(sugg.iter().any(|s| s.contains("fsck")));
        assert!(sugg.iter().any(|s| s.contains("systemctl status")));
    }

    #[test]
    fn healthy_report() {
        let r = BootReport::default();
        assert!(r.is_healthy());
        assert!(r.suggestions().is_empty());
    }
}
