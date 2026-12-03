use std::io::{self, BufReader};
use std::process::ExitCode;

use why_mcp::config::Config;
use why_mcp::tools::Server;
use why_mcp::{mcp, web};

const HELP: &str = "why-mcp: serves the Why of your repositories to coding agents

Usage:
  why-mcp              Run the MCP server over standard input and output
  why-mcp web [--port N]
                       Browse the graph at http://127.0.0.1:PORT (default 8765), read-only
  why-mcp --version

The repositories to serve are listed in ~/.why-mcp/why.yaml (or $WHY_MCP_HOME/why.yaml).
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("serve") => run(|server| {
            mcp::serve(server, BufReader::new(io::stdin()), io::stdout()).map_err(Into::into)
        }),
        Some("web") => {
            let port = match args.get(1).map(String::as_str) {
                Some("--port") => args.get(2).and_then(|p| p.parse::<u16>().ok()),
                None => Some(8765),
                _ => None,
            };
            match port {
                Some(port) => run(move |server| web::serve(server, port)),
                None => usage_error(),
            }
        }
        Some("--version" | "-V") => {
            println!("why-mcp {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Some(_) => usage_error(),
    }
}

fn usage_error() -> ExitCode {
    eprint!("{HELP}");
    ExitCode::from(2)
}

fn run(action: impl FnOnce(&mut Server) -> anyhow::Result<()>) -> ExitCode {
    let config = match Config::load_default() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{error:#}");
            return ExitCode::from(2);
        }
    };
    if config.repos.is_empty() && config.roots.is_empty() {
        eprintln!(
            "no repositories or roots configured: create {} (see why.example.yaml)",
            why_mcp::config::config_path().display()
        );
    }
    match Server::new(config).and_then(|mut server| action(&mut server)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::from(1)
        }
    }
}
