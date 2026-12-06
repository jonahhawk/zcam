//! Stamps each build with a version, shown in the desktop app's title bar. It follows the same
//! scheme as the Rhino plug-in's package version: 1.<two-digit year><day of the year>.<minute of
//! the day>, taken from the clock (UTC) when the engine is compiled.

use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, minute) = (secs / 86_400, (secs % 86_400) / 60);
    // The year and the day within it, from the days since 1970 (leap years included).
    let (mut year, mut left) = (1970u64, days);
    loop {
        let len = if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) { 366 } else { 365 };
        if left < len {
            break;
        }
        left -= len;
        year += 1;
    }
    println!("cargo:rustc-env=ZCAM_VERSION=1.{:02}{:03}.{}", year % 100, left + 1, minute);
}
