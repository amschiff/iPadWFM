//! Tiny executable smoke check using Rust's built-in harness; no iPad needed.

use std::process::Command;

#[test]
fn help_and_licenses_work_without_an_ipad() {
    for (flag, expected) in [
        ("--help", "iPad Wi-Fi Meter Help"),
        ("--licenses", "Third-Party Licenses"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_ipad-wifi-meter"))
            .arg(flag)
            .output()
            .expect("launch meter");
        assert!(output.status.success(), "{flag} failed: {output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains(expected));
        assert!(output.stderr.is_empty());
    }
}
