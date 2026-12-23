//! The `veld` command line. This file only parses arguments and maps outcomes to exit codes;
//! every command lives in `commands/`, and the shared pipeline in `pipeline.rs`.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod app;
mod cli;
mod commands;
mod error;
mod fsutil;
mod pipeline;
mod registry;
mod selection;
mod setup;
mod ui;

use std::process::ExitCode;

use clap::Parser;

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    let ui = ui::Ui::new(cli.no_color, cli.quiet, cli.verbose);
    if cli.format != cli::OutputFormat::Json {
        return run(&cli, &ui).into();
    }
    let report: &'static ui::Report = Box::leak(Box::default());
    let exit = run(&cli, &ui.with_json(report));
    println!("{:#}", report.document(cli.command.name(), exit.code()));
    exit.into()
}

fn run(cli: &cli::Cli, ui: &ui::Ui) -> error::Exit {
    commands::run(cli, ui).unwrap_or_else(|err| error::report(ui, &err))
}
