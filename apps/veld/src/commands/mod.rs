//! One module per command. `run` dispatches the parsed command line.

mod check;
mod check_impl;
mod clean;
mod consumers;
mod context;
mod debug;
mod diff;
mod diff_markdown;
mod doctor;
mod export;
mod fmt;
mod generate;
mod guard;
mod hooks;
mod impact;
mod init;
mod lsp;
mod mcp;
mod plugin;
mod prove;
mod registry;
mod runtime_schema;
mod setup;
mod test;
mod test_coverage;
mod test_fuzz;
mod test_violation;
pub mod tools;
mod watch;

use anyhow::Result;
use clap::CommandFactory;

use crate::cli::{Cli, Command, OutputFormat};
use crate::error::{Exit, user};
use crate::ui::Ui;

/// `--format` where it means something: `json` needs a command that ends, `markdown` is `diff`'s.
fn check_format(cli: &Cli) -> Result<()> {
    let name = cli.command.name();
    match cli.format {
        OutputFormat::Json if cli.command.is_endless() => Err(user(format!(
            "`--format json` is one document per run; `veld {name}` has no end to print it at"
        ))),
        OutputFormat::Markdown if !matches!(cli.command, Command::Diff(_)) => Err(user(format!(
            "`--format markdown` is for `veld diff`, not `veld {name}`"
        ))),
        OutputFormat::Text | OutputFormat::Json | OutputFormat::Markdown => Ok(()),
    }
}

pub fn run(cli: &Cli, ui: &Ui) -> Result<Exit> {
    let config = cli.config.as_deref();
    check_format(cli)?;
    match &cli.command {
        Command::Init(args) => init::run(ui, args),
        Command::Check(args) => check::run(ui, config, args),
        Command::Watch(args) => watch::run(ui, config, &watch::Options::from(args)),
        Command::Generate(args) if args.watch => {
            watch::run(ui, config, &watch::Options::from(args))
        }
        Command::Generate(args) => generate::run(ui, config, args),
        Command::Clean(args) => clean::run(ui, config, args),
        Command::Setup(args) => setup::run(ui, config, args),
        Command::Doctor => doctor::run(ui, config),
        Command::Debug(cmd) => debug::run(ui, config, cmd),
        Command::Lsp => lsp::run(),
        Command::Mcp => mcp::run(config),
        Command::Completions { shell } => {
            let mut script = Vec::new();
            clap_complete::generate(*shell, &mut Cli::command(), "veld", &mut script);
            // A closed pipe (`veld completions bash | head`) is not an error.
            let _ = std::io::Write::write_all(&mut std::io::stdout(), &script);
            Ok(Exit::Ok)
        }
        Command::Fmt(args) => fmt::run(ui, config, args),
        Command::Diff(args) => diff::run(ui, config, args, cli.format),
        Command::Impact(args) => impact::run(ui, config, args),
        Command::Context(args) => context::run(ui, config, args),
        Command::Guard(args) => guard::run(ui, config, args),
        Command::Test(args) => test::run(ui, config, args),
        Command::Export(cmd) => export::run(ui, config, cmd),
        Command::Plugin(cmd) => plugin::run(ui, cmd),
        Command::Add(_)
        | Command::Install(_)
        | Command::Publish(_)
        | Command::Login(_)
        | Command::Logout(_)
        | Command::Registry(_) => {
            registry::run(ui, config, &cli.command).unwrap_or_else(|| Ok(Exit::Internal))
        }
    }
}
