//! The command line `main` generates: `run-plugin`, commands run
//! standalone, `--version`, `--help`; run on the `commands` example.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::OnceLock;

/// The built `commands` example (built here: `cargo test --test cli`
/// alone does not build examples).
fn example() -> &'static PathBuf {
    static EXAMPLE: OnceLock<PathBuf> = OnceLock::new();
    EXAMPLE.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let out = Command::new(cargo)
            .args([
                "build",
                "-q",
                "-p",
                "lsdocs-plugin-sdk",
                "--example",
                "commands",
            ])
            .arg("--message-format=json")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        // The artifact message names the executable: cargo decides where
        // examples go.
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|m| m["target"]["name"] == "commands" && m["executable"].is_string())
            .map(|m| PathBuf::from(m["executable"].as_str().unwrap()))
            .unwrap()
    })
}

fn run(args: &[&str]) -> Output {
    Command::new(example()).args(args).output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

#[test]
fn version_names_the_protocol() {
    let out = run(&["--version"]);
    assert!(out.status.success());
    assert_eq!(stdout(&out), "example-commands 0.1.0 (protocol 0.10.1)\n");
}

#[test]
fn help_lists_commands() {
    let out = run(&["--help"]);
    assert!(out.status.success());
    let text = stdout(&out);
    assert!(text.contains("run-plugin"), "{text}");
    assert!(text.contains("echo"), "{text}");
    assert!(
        text.contains("Print each argument on its own line"),
        "{text}"
    );
    assert!(text.contains("exit-with"), "{text}");
}

#[test]
fn standalone_command_runs() {
    let out = run(&["echo", "a", "--b"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout(&out), "a\n--b\n");
    assert_eq!(run(&["exit-with", "7"]).status.code(), Some(7));
}

#[test]
fn unknown_is_usage_error() {
    let out = run(&["nope"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("nope"), "{err}");
    assert!(err.contains("run-plugin"), "{err}");
}

#[test]
fn served_command_writes_to_stdout() {
    use lsdocs_plugin_sdk::protocol::CommandParams;
    let run = lsdocs_plugin_sdk::testing::command_over_pipe(
        Command::new(example()),
        CommandParams {
            name: "echo".into(),
            args: vec!["hi".into()],
            cwd: ".".into(),
        },
    )
    .unwrap();
    assert_eq!(run.exit_code, 0);
    assert!(run.output.status.success());
    assert_eq!(stdout(&run.output), "hi\n");
}

#[test]
fn a_program_that_never_connects_fails_fast() {
    use lsdocs_plugin_sdk::protocol::CommandParams;
    let started = std::time::Instant::now();
    // `--version` prints and exits without connecting.
    let mut program = Command::new(example());
    program.arg("--version");
    let err = lsdocs_plugin_sdk::testing::command_over_pipe(
        program,
        CommandParams {
            name: "echo".into(),
            args: vec![],
            cwd: ".".into(),
        },
    )
    .unwrap_err();
    assert!(err.contains("without connecting"), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
}
