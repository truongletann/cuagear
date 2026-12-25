#![allow(dead_code)] // Removed in Task 11 once all modules are wired into main loop

mod cli;
mod install;
mod state;
mod update;
mod win;

use cli::Command;

fn main() {
    let cmd = match cli::parse() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Lỗi: {e}");
            std::process::exit(2);
        }
    };

    match cmd {
        Command::Help => print!("{}", cli::help_text()),
        Command::Version => println!("cuagear {}", env!("CARGO_PKG_VERSION")),
        Command::Probe => {
            if let Err(e) = win::probe::run_probe() {
                eprintln!("Probe lỗi: {e}");
                std::process::exit(1);
            }
        }
        Command::Run { debug } => {
            let summary = cuagear_core::tray_summary::summarize(&[], 20);
            println!("cuagear (debug={debug}): {}", summary.tooltip);
        }
        Command::Install | Command::Uninstall { .. } | Command::Update { .. } => {
            eprintln!(
                "Lệnh lifecycle sẽ hoàn thiện ở Task 11 (repo={}, task={})",
                update::REPO,
                install::TASK_NAME
            );
        }
    }
}
