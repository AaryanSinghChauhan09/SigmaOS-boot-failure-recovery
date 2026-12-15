#![forbid(unsafe_code)]
//! SigmaOS-boot-failure-recovery — boot health report CLI.
//!
//! Commands:
//!   recover report [--json]
//!   recover errors
//!   recover units
//!   recover suggest
//!
//! Read-only diagnostics: journal errors this boot + failed systemd
//! units + recovery suggestions.

use std::process::ExitCode;

use boot_failure_recovery::{collect, BootReport};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-boot-failure-recovery: {msg}");
    ExitCode::FAILURE
}

const USAGE: &str = "usage: sigmaos-boot-failure-recovery <command>\n\
         \n\
         commands:\n\
         \x20 report [--json]\n\
         \x20 errors\n\
         \x20 units\n\
         \x20 suggest";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn print_counts(r: &BootReport) {
    for (class, n) in r.class_counts() {
        println!("{class:?}: {n}");
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        help();
    }
    let Some((cmd, rest)) = args.split_first() else {
        usage();
    };
    let report = match collect() {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    match cmd.as_str() {
        "report" => {
            if rest.iter().any(|a| a == "--json") {
                println!(
                    "{{\"healthy\": {}, \"errors\": {}, \"failed_units\": {}}}",
                    report.is_healthy(),
                    report.errors.len(),
                    report.failed_units.len()
                );
            } else {
                println!(
                    "boot report: {}",
                    if report.is_healthy() {
                        "healthy"
                    } else {
                        "issues found"
                    }
                );
                println!(
                    "journal errors (err..alert, this boot): {}",
                    report.errors.len()
                );
                println!("failed units: {}", report.failed_units.len());
                print_counts(&report);
                for e in report.errors.iter().take(10) {
                    println!("  err: {}", e.message);
                }
                if report.errors.len() > 10 {
                    println!("  ... ({} more)", report.errors.len() - 10);
                }
                for u in &report.failed_units {
                    println!("  unit: {} ({})", u.unit, u.description);
                }
                let sugg = report.suggestions();
                if !sugg.is_empty() {
                    println!("suggestions:");
                    for s in sugg {
                        println!("  - {s}");
                    }
                }
            }
            ExitCode::SUCCESS
        }
        "errors" => {
            for e in &report.errors {
                println!("{}", e.message);
            }
            ExitCode::SUCCESS
        }
        "units" => {
            for u in &report.failed_units {
                println!("{:<45} {} {} {}", u.unit, u.load, u.active, u.sub);
            }
            ExitCode::SUCCESS
        }
        "suggest" => {
            for s in report.suggestions() {
                println!("{s}");
            }
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}
