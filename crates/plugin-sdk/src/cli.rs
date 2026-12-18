//! The command line every SDK plugin's program takes (see [`crate::main`]):
//!
//! ```text
//! <program> run-plugin          serve as a plugin (stdio, or LSDOCS_PIPE)
//! <program>                     the same
//! <program> <command> [args]    run one of its commands standalone
//! <program> --version           its version and the protocol version
//! <program> --help              these, and its commands
//! ```

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use lsdocs_protocol::doctree::Value;
use lsdocs_protocol::{InitializeParams, PROTOCOL_VERSION, ProjectInfo};

use crate::{BoxFuture, Context, Event, EventSink, Plugin, Setup};

/// What the arguments ask for.
enum Action {
    Serve,
    Version,
    Help,
    Command(String, Vec<String>),
    Usage(String),
}

fn action(plugin: &Plugin, args: Vec<OsString>) -> Action {
    let mut args = args.into_iter();
    let Some(first) = args.next() else {
        return Action::Serve;
    };
    let Some(first) = first.to_str().map(str::to_owned) else {
        return Action::Usage("the first argument is not valid UTF-8".into());
    };
    let rest: Option<Vec<String>> = args.map(|a| a.into_string().ok()).collect();
    match first.as_str() {
        "run-plugin" => match rest.as_deref() {
            Some([]) => Action::Serve,
            _ => Action::Usage("`run-plugin` takes no arguments".into()),
        },
        "--version" | "-V" => Action::Version,
        "--help" | "-h" | "help" => Action::Help,
        name if plugin.commands.iter().any(|c| c.spec.name == name) => match rest {
            Some(rest) => Action::Command(first, rest),
            None => Action::Usage(format!("an argument of `{name}` is not valid UTF-8")),
        },
        other => Action::Usage(format!("no command named `{other}`")),
    }
}

/// The usage text: the forms, then the plugin's commands.
fn help(plugin: &Plugin, program: &str) -> String {
    let mut text = format!(
        "{} {}: an lsdocs plugin.\n\nUsage:\n  \
         {program} run-plugin           Serve as a plugin (stdio, or LSDOCS_PIPE); also with no arguments\n  \
         {program} <command> [args...]  Run one of its commands\n  \
         {program} --version            Print its version and the protocol version\n  \
         {program} --help               Print this help\n",
        plugin.name, plugin.version
    );
    if !plugin.commands.is_empty() {
        let width = plugin
            .commands
            .iter()
            .map(|c| c.spec.name.len())
            .max()
            .unwrap_or(0);
        text.push_str("\nCommands:\n");
        for c in &plugin.commands {
            text.push_str(&format!(
                "  {:width$}  {}\n",
                c.spec.name,
                c.spec.summary,
                width = width
            ));
        }
    }
    text
}

/// The program's name as typed, for the usage text.
fn program_name(plugin: &Plugin) -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| plugin.name.clone())
}

/// An exit code as the platform takes it: `0..=255` as is, anything else
/// a failure.
fn exit_code(code: i32) -> ExitCode {
    u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from)
}

/// Logs and diagnostics of a standalone command go to stderr.
struct Stderr(String);

impl EventSink for Stderr {
    fn send(&self, event: Event) -> BoxFuture<'_, ()> {
        match event {
            Event::Log(p) => eprintln!("{}: {}", self.0, p.message),
            Event::Diagnostics(p) => {
                for d in p.diagnostics {
                    eprintln!("{}: {}", self.0, d.message);
                }
            }
            Event::Progress(_) => {}
        }
        Box::pin(async {})
    }
}

/// Runs a command with no host: no project (the working directory as its
/// root) and default settings, on this thread, inside a runtime of its
/// own (so the handler's context can log).
fn run_standalone(plugin: &Plugin, name: String, args: Vec<String>) -> i32 {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("{}: failed to start: {e}", plugin.name);
            return 1;
        }
    };
    let _entered = runtime.enter();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let params = InitializeParams {
        project: ProjectInfo {
            root: Some(cwd.to_string_lossy().into_owned()),
            ..ProjectInfo::default()
        },
        ..InitializeParams::default()
    };
    let setup = Setup::with_settings(params, Value::Null);
    let ctx = Context::new(Arc::new(Stderr(plugin.name.clone())), &setup);
    let params = lsdocs_protocol::CommandParams {
        name,
        args,
        cwd: cwd.to_string_lossy().into_owned(),
    };
    match plugin.run_command(params, &ctx) {
        Ok(result) => result.exit_code,
        Err(message) => {
            eprintln!("{}: {message}", plugin.name);
            2
        }
    }
}

/// [`crate::main`] with the arguments given (without the program's name).
pub fn main_with(plugin: Plugin, args: Vec<OsString>) -> ExitCode {
    exit_code(main_code(plugin, args))
}

/// [`main_with`], returning the exit code as a number (for bindings, whose
/// languages exit themselves). Codes outside `0..=255` mean failure.
pub fn main_code(plugin: Plugin, args: Vec<OsString>) -> i32 {
    match action(&plugin, args) {
        Action::Serve => crate::serve_blocking(plugin),
        Action::Version => {
            println!(
                "{} {} (protocol {PROTOCOL_VERSION})",
                plugin.name, plugin.version
            );
            0
        }
        Action::Help => {
            print!("{}", help(&plugin, &program_name(&plugin)));
            0
        }
        Action::Command(name, args) => run_standalone(&plugin, name, args),
        Action::Usage(problem) => {
            eprint!(
                "{}: {problem}\n\n{}",
                plugin.name,
                help(&plugin, &program_name(&plugin))
            );
            2
        }
    }
}
