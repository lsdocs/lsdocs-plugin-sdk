//! Plugin commands: command-line tools a plugin offers, run as
//! `lsdocs <name> [args...]` (a `command` request) or as
//! `<program> <name> [args...]` (see [`crate::main`]).

use std::path::PathBuf;
use std::sync::Arc;

use lsdocs_protocol::{CommandParams, CommandResult, CommandSpec, valid_command_name};

use crate::Context;

/// Runs a command: its arguments (untouched, without the command's name),
/// the user's working directory, and the session's context. Returns the
/// exit code. The handler may read stdin and write stdout: the host runs
/// commands over a pipe, and the generated command line runs them in the
/// foreground.
pub trait CommandHandler: Send + Sync + 'static {
    /// Runs the command.
    fn run(&self, args: Vec<String>, cwd: PathBuf, ctx: &Context) -> i32;
}

impl<F> CommandHandler for F
where
    F: Fn(Vec<String>, PathBuf, &Context) -> i32 + Send + Sync + 'static,
{
    fn run(&self, args: Vec<String>, cwd: PathBuf, ctx: &Context) -> i32 {
        self(args, cwd, ctx)
    }
}

/// A declared command and its handler.
#[derive(Clone)]
pub(crate) struct Registered {
    pub(crate) spec: CommandSpec,
    pub(crate) handler: Arc<dyn CommandHandler>,
}

/// Checks the declared commands: valid, distinct names.
pub(crate) fn check(commands: &[Registered]) -> Result<(), String> {
    for (i, command) in commands.iter().enumerate() {
        let name = &command.spec.name;
        if !valid_command_name(name) {
            return Err(format!(
                "the command name `{name}` is not valid (lowercase letters, digits and `-`, \
                 starting with a letter)"
            ));
        }
        if commands[..i].iter().any(|c| &c.spec.name == name) {
            return Err(format!("two commands are named `{name}`"));
        }
    }
    Ok(())
}

/// Runs the command `params` names, if declared.
pub(crate) fn run(
    commands: &[Registered],
    params: CommandParams,
    ctx: &Context,
) -> Result<CommandResult, String> {
    let command = commands
        .iter()
        .find(|c| c.spec.name == params.name)
        .ok_or_else(|| format!("no command named `{}`", params.name))?;
    let exit_code = command
        .handler
        .run(params.args, PathBuf::from(params.cwd), ctx);
    Ok(CommandResult { exit_code })
}
