//! Prints the files and the functions that compete for a report, with their signals, for offline fitting.
//! Usage: report_signals <index.sqlite3>, the report on stdin; one JSON value.

use std::io::Read;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let usage = "usage: report_signals <index.sqlite3>";
    let database = std::env::args().nth(1).ok_or(usage)?;
    let mut task = String::new();
    std::io::stdin().read_to_string(&mut task)?;
    let found = codaris_index::report_signals(Path::new(&database), &task)?;
    println!("{}", serde_json::to_string(&found)?);
    Ok(())
}
