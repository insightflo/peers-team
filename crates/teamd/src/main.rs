#[allow(dead_code)]
pub mod broker_client;
#[allow(dead_code)]
pub mod github_sync;
#[allow(dead_code)]
pub mod http_proto;
pub mod installer;
pub mod server;

use crate::server::{ServerConfig, TeamServer};
use std::env;
use std::path::PathBuf;
use std::process;

fn print_help() {
    println!(
        "teamd {} — peers-team control plane daemon (Rust)\n\
         \n\
         USAGE:\n\
           teamd [OPTIONS]\n\
         \n\
         OPTIONS:\n\
           --host <HOST>              Bind host (default: 127.0.0.1)\n\
           --port <PORT>              Bind port (default: 8787)\n\
           --db <PATH>                SQLite DB path (default: teamd.db)\n\
           --seed                     Seed demo data if DB is empty\n\
           --evidence-dir <DIR>       Directory for persisted evidence bundles (default: .teamd-evidence)\n\
           --github-token <TOKEN>     GitHub REST API token (default: GITHUB_TOKEN env)\n\
           --broker-url <URL>         peers-bridge broker base URL (default: PEERS_BROKER_URL env)\n\
           --broker-token <TOKEN>     peers-bridge broker hub token (default: PEERS_BROKER_TOKEN env)\n\
           --watchdog-sec <SECS>      Lease watchdog interval in seconds, 0 disables (default: 15)\n\
           --web-dir <DIR>            Optional directory containing team.html override\n\
           -h, --help                 Show this help message",
        teamd_core::VERSION
    );
}

#[derive(Debug)]
enum ParseOutcome {
    Run(ServerConfig),
    Help,
}

fn parse_args<I>(args: I) -> Result<ParseOutcome, String>
where
    I: IntoIterator<Item = String>,
{
    let mut cfg = ServerConfig {
        github_token: env::var("GITHUB_TOKEN").ok().filter(|s| !s.trim().is_empty()),
        broker_url: env::var("PEERS_BROKER_URL")
            .ok()
            .filter(|s| !s.trim().is_empty()),
        broker_token: env::var("PEERS_BROKER_TOKEN")
            .ok()
            .filter(|s| !s.trim().is_empty()),
        ..ServerConfig::default()
    };

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        // Handle --flag=value and --flag value forms cleanly.
        let (flag, inline_val) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };

        let mut take_val = |name: &str| -> Result<String, String> {
            if let Some(v) = inline_val.clone() {
                Ok(v)
            } else {
                iter.next()
                    .ok_or_else(|| format!("missing value for {name}"))
            }
        };

        match flag {
            "-h" | "--help" => return Ok(ParseOutcome::Help),
            "--host" => cfg.host = take_val("--host")?,
            "--port" => {
                let raw = take_val("--port")?;
                cfg.port = raw
                    .parse::<u16>()
                    .map_err(|_| format!("invalid --port value: {raw}"))?;
            }
            "--db" => cfg.db_path = PathBuf::from(take_val("--db")?),
            "--seed" => cfg.seed = true,
            "--evidence-dir" => cfg.evidence_dir = PathBuf::from(take_val("--evidence-dir")?),
            "--github-token" => {
                let v = take_val("--github-token")?;
                cfg.github_token = if v.trim().is_empty() { None } else { Some(v) };
            }
            "--broker-url" => {
                let v = take_val("--broker-url")?;
                cfg.broker_url = if v.trim().is_empty() { None } else { Some(v) };
            }
            "--broker-token" => {
                let v = take_val("--broker-token")?;
                cfg.broker_token = if v.trim().is_empty() { None } else { Some(v) };
            }
            "--watchdog-sec" => {
                let raw = take_val("--watchdog-sec")?;
                cfg.watchdog_sec = raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --watchdog-sec value: {raw}"))?;
            }
            "--web-dir" => {
                let v = take_val("--web-dir")?;
                cfg.web_dir = if v.trim().is_empty() {
                    None
                } else {
                    Some(PathBuf::from(v))
                };
            }
            unknown => return Err(format!("unknown argument: {unknown}")),
        }
    }

    Ok(ParseOutcome::Run(cfg))
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let cfg = match parse_args(args) {
        Ok(ParseOutcome::Help) => {
            print_help();
            return;
        }
        Ok(ParseOutcome::Run(c)) => c,
        Err(msg) => {
            eprintln!("error: {msg}");
            eprintln!("Try 'teamd --help' for usage.");
            process::exit(2);
        }
    };

    let db_display = cfg.db_path.display().to_string();
    let server = match TeamServer::bind(cfg) {
        Ok(s) => s,
        Err(msg) => {
            eprintln!("error: {msg}");
            process::exit(1);
        }
    };

    let addr = server.addr();
    println!(
        "teamd (rust) listening on http://{}:{} db={}",
        addr.ip(),
        addr.port(),
        db_display
    );

    if let Err(err) = server.serve_forever() {
        eprintln!("server error: {err}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_flags_and_help() {
        let help = parse_args(["--help".to_string()]).unwrap();
        assert!(matches!(help, ParseOutcome::Help));

        let parsed = parse_args([
            "--host".to_string(),
            "0.0.0.0".to_string(),
            "--port=9090".to_string(),
            "--db".to_string(),
            "/tmp/test.db".to_string(),
            "--seed".to_string(),
            "--evidence-dir".to_string(),
            "/tmp/ev".to_string(),
            "--watchdog-sec".to_string(),
            "0".to_string(),
            "--web-dir".to_string(),
            "/tmp/web".to_string(),
        ])
        .unwrap();

        match parsed {
            ParseOutcome::Run(cfg) => {
                assert_eq!(cfg.host, "0.0.0.0");
                assert_eq!(cfg.port, 9090);
                assert_eq!(cfg.db_path, PathBuf::from("/tmp/test.db"));
                assert!(cfg.seed);
                assert_eq!(cfg.evidence_dir, PathBuf::from("/tmp/ev"));
                assert_eq!(cfg.watchdog_sec, 0);
                assert_eq!(cfg.web_dir, Some(PathBuf::from("/tmp/web")));
            }
            ParseOutcome::Help => panic!("expected Run"),
        }
    }
}
