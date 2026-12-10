//! Checks a property catalog file before it goes next to the DLL.
//!
//! ```text
//! cargo run --example catalog_check -- path\to\estates-properties.txt
//! ```
//!
//! Prints every problem with its line and exits with 1, or prints `ok N properties, M offered`
//! and exits with 0. The rules live in `catalog::validate` (tested there); this is only the
//! command line around them. The catalog module needs nothing but `std`, so it is included
//! directly instead of making the mod's internals public.

#[allow(dead_code)]
#[path = "../src/core/catalog.rs"]
mod catalog;

use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(path) = std::env::args_os().nth(1) else {
        eprintln!("usage: catalog_check <catalog file>");
        return ExitCode::from(2);
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cannot read {}: {e}", path.to_string_lossy());
            return ExitCode::from(2);
        }
    };
    let problems = catalog::validate(&text);
    if !problems.is_empty() {
        for p in &problems {
            println!("{p}");
        }
        println!("{} problem(s)", problems.len());
        return ExitCode::from(1);
    }
    let (c, _) = catalog::parse(&text);
    println!(
        "ok {} properties, {} offered",
        c.properties.len(),
        c.offered_count()
    );
    ExitCode::SUCCESS
}
