use std::path::PathBuf;
use std::process::ExitCode;

use term_ipc::Client;

const USAGE: &str = "usage: termctl [--socket PATH] run <command> [args...] | list";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("termctl: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1).peekable();
    let mut socket = None;
    if args.peek().map(String::as_str) == Some("--socket") {
        args.next();
        socket = Some(PathBuf::from(args.next().ok_or(USAGE)?));
    }
    let verb = args.next().ok_or(USAGE)?;
    let dir = term_ipc::default_state_dir().ok_or("HOME is not set")?;
    let path = term_ipc::resolve_socket(socket.as_deref(), &dir)?;
    let mut client = Client::connect(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match verb.as_str() {
        "run" => {
            let name = args.next().ok_or(USAGE)?;
            let rest: Vec<String> = args.collect();
            client.run(&name, &rest)
        }
        "list" => {
            for (name, help) in client.list()? {
                println!("{name}\t{help}");
            }
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}
