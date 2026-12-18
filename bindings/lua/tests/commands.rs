//! Commands in a Lua plugin program (examples/commands.lua, run with
//! lsdocs-lua): standalone through `plugin:main()`, and served over a pipe
//! with the handler's output on stdout.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::{Command, Output};

use lsdocs_plugin_sdk::protocol::{CommandParams, PROTOCOL_VERSION};

fn program() -> Command {
    let example = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/commands.lua");
    let mut command = Command::new(env!("CARGO_BIN_EXE_lsdocs-lua"));
    command.arg(example);
    command
}

fn run(args: &[&str]) -> Output {
    program().args(args).output().unwrap()
}

fn lines(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_command_runs_standalone() {
    let out = run(&["echo", "a", "--b"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(lines(&out.stdout), ["a", "--b"]);
    assert_eq!(run(&["exit-with", "7"]).status.code(), Some(7));
}

#[test]
fn an_out_of_range_exit_code_fails() {
    for code in ["256", "-1"] {
        assert_eq!(run(&["exit-with", code]).status.code(), Some(1), "{code}");
    }
}

#[test]
fn version_names_the_protocol() {
    let out = run(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        lines(&out.stdout),
        [format!("lua-commands 0.1.0 (protocol {PROTOCOL_VERSION})")]
    );
}

#[test]
fn an_unknown_command_is_a_usage_error() {
    let out = run(&["nope"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("nope"));
}

#[test]
fn a_served_command_prints_to_stdout() {
    let run = lsdocs_plugin_sdk::testing::command_over_pipe(
        program(),
        CommandParams {
            name: "echo".into(),
            args: vec!["hi".into()],
            cwd: ".".into(),
        },
    )
    .unwrap();
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert_eq!(run.exit_code, 0, "{stderr}");
    assert_eq!(lines(&run.output.stdout), ["hi"]);
    assert!(!stderr.contains("hi"), "{stderr}");
}
