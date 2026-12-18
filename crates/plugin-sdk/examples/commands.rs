//! A plugin with two commands, for the generated command line's tests:
//! `echo` prints each argument on its own line; `exit-with` exits with
//! the code its first argument gives.

use std::path::PathBuf;
use std::process::ExitCode;

use lsdocs_plugin_sdk::{Context, Plugin};

fn main() -> ExitCode {
    let plugin = Plugin::new("example-commands", "0.1.0")
        .command(
            "echo",
            "Print each argument on its own line",
            |args: Vec<String>, _: PathBuf, _: &Context| {
                for arg in args {
                    println!("{arg}");
                }
                0
            },
        )
        .command(
            "exit-with",
            "Exit with the code given",
            |args: Vec<String>, _: PathBuf, _: &Context| {
                args.first().and_then(|a| a.parse().ok()).unwrap_or(1)
            },
        );
    lsdocs_plugin_sdk::main(plugin)
}
