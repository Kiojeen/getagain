//! Finds downloads that can be deleted because they can be had again. Deletes only what it is told to, and only what is safe.
pub mod archive;
pub mod check;
pub mod copies;
pub mod files;
pub mod judge;
pub mod remove;
pub mod source;

/// Where deleted files go, in this system's own words.
pub const BIN: &str = if cfg!(windows) { "Recycle Bin" } else { "Trash" };

pub fn size(bytes: u64) -> String {
    let mut n = bytes as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if n < 1000.0 {
            return if unit == "B" || n >= 100.0 { format!("{n:.0} {unit}") } else { format!("{n:.1} {unit}") };
        }
        n /= 1000.0;
    }
    format!("{n:.1} TB")
}
/// "1 file", "2 files".
pub fn count(n: usize) -> String { format!("{n} file{}", if n == 1 { "" } else { "s" }) }
/// A file name can hold codes that change what the terminal shows.
pub fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}
