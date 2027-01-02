//! Plugin commands: declared in the capabilities, run by a `command`
//! request with their arguments untouched.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use lsdocs_plugin_sdk::protocol::{
    CommandParams, CommandSpec, InitializeParams, InitializedParams, notification, request,
};
use lsdocs_plugin_sdk::{Context, Plugin, serve_on};
use lsdocs_rpc::{Error, ErrorCode, Options, Router, transport};

/// What the `echo` command was run with.
type Seen = Arc<Mutex<Vec<(Vec<String>, PathBuf)>>>;

fn plugin(seen: Seen) -> Plugin {
    Plugin::new("cmds", "0.1.0")
        .command(
            "echo",
            "Print the arguments",
            move |args: Vec<String>, cwd: PathBuf, _ctx: &Context| {
                seen.lock().unwrap().push((args, cwd));
                3
            },
        )
        .command_for_each(
            "other",
            "Do nothing",
            |_: Vec<String>, _: PathBuf, _: &Context| 0,
        )
}

#[test]
fn commands_are_declared() {
    let plugin = plugin(Arc::default());
    let specs = vec![
        CommandSpec {
            name: "echo".into(),
            summary: "Print the arguments".into(),
            each: false,
        },
        CommandSpec {
            name: "other".into(),
            summary: "Do nothing".into(),
            each: true,
        },
    ];
    assert_eq!(plugin.commands(), specs);
    assert_eq!(plugin.capabilities().commands, specs);
}

#[test]
fn bad_command_names_fail_setup() {
    let noop = |_: Vec<String>, _: PathBuf, _: &Context| 0;
    let bad = Plugin::new("p", "0").command("Bad", "x", noop);
    let err = bad.setup(&InitializeParams::default()).unwrap_err();
    assert!(err.contains("`Bad`"), "{err}");
    let twice = Plugin::new("p", "0")
        .command("x", "a", noop)
        .command("x", "b", noop);
    let err = twice.setup(&InitializeParams::default()).unwrap_err();
    assert!(err.contains("two commands are named `x`"), "{err}");
}

#[tokio::test]
async fn a_command_runs_with_its_args() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (host_side, plugin_side) = transport::memory();
    let server = tokio::spawn(serve_on(plugin(seen.clone()), plugin_side));
    let (host, connection) = lsdocs_rpc::connect(host_side, Router::new(), Options::default());
    let client = tokio::spawn(connection.run());

    let init = host
        .request::<request::Initialize>(&InitializeParams::default())
        .await
        .unwrap();
    assert_eq!(init.capabilities.commands.len(), 2);
    host.notify::<notification::Initialized>(&InitializedParams::default())
        .await
        .unwrap();

    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let result = host
        .request::<request::Command>(&CommandParams {
            name: "echo".into(),
            args: vec!["--help".into(), "x".into()],
            cwd: cwd.clone(),
        })
        .await
        .unwrap();
    assert_eq!(result.exit_code, 3);
    assert_eq!(
        *seen.lock().unwrap(),
        [(
            vec!["--help".to_owned(), "x".to_owned()],
            PathBuf::from(&cwd)
        )]
    );

    let unknown = host
        .request::<request::Command>(&CommandParams {
            name: "nope".into(),
            args: vec![],
            cwd,
        })
        .await;
    assert!(
        matches!(&unknown, Err(Error::Remote(e)) if e.code == ErrorCode::INVALID_PARAMS),
        "{unknown:?}"
    );

    host.request::<request::Shutdown>(&()).await.unwrap();
    host.notify::<notification::Exit>(&()).await.unwrap();
    server.await.unwrap().unwrap();
    client.await.unwrap().unwrap();
}
