//! Single-binary CLI entry point for `peers-relay`.

use peers_relay::wire::{RELAY_CONTRACT_VERSION, RELAY_VERSION};
use peers_relay::{RelayConfig, RelayServer};
use std::env;
use std::process::ExitCode;

#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Run(RelayConfig),
    Help,
    Version,
}

fn print_help() {
    println!(
        "\
peers-relay {RELAY_VERSION} (Doriterm transport contract v{RELAY_CONTRACT_VERSION})
Clean-room blind E2EE WebSocket relay server.

USAGE:
    peers-relay [OPTIONS]

OPTIONS:
    --host <ADDR>               Bind host/IP (default: 127.0.0.1, env: PEERS_RELAY_HOST)
    --port <PORT>               Bind TCP port (default: 7788, env: PEERS_RELAY_PORT)
    --public-origin <ORIGIN>    Override relay origin for host Ed25519 auth
                                (e.g. wss://relay.example.com, env: PEERS_RELAY_PUBLIC_ORIGIN)
    --trust-proxy-headers       Trust CF-Connecting-IP / X-Forwarded-For / X-Forwarded-Proto /
                                Host headers from a reverse proxy (default: false,
                                env: PEERS_RELAY_TRUST_PROXY_HEADERS=1)
    --auth-timeout-ms <MS>      Host auth reply timeout (default: 10000, env: AUTH_TIMEOUT_MS)
    --pending-timeout-ms <MS>   Pending client session timeout (default: 10000, env: PENDING_TIMEOUT_MS)
    --idle-timeout-ms <MS>      Idle socket reap timeout (default: 90000, env: IDLE_TIMEOUT_MS)
    --max-active <N>            Max active sessions per host (default: 32, env: MAX_ACTIVE)
    --max-pending <N>           Max pending sessions per host (default: 8, env: MAX_PENDING)
    -V, --version               Print version and exit
    -h, --help                  Print this help message and exit"
    );
}

fn env_string(key: &str) -> Option<String> {
    env::var(key).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn env_parse<T: std::str::FromStr>(key: &str) -> Result<Option<T>, String> {
    match env_string(key) {
        Some(raw) => raw
            .parse::<T>()
            .map(Some)
            .map_err(|_| format!("invalid value for env {key}: '{raw}'")),
        None => Ok(None),
    }
}

fn parse_args_with_base<I>(args: I, mut cfg: RelayConfig) -> Result<CliAction, String>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let (flag, inline_val) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (arg.as_str(), None),
        };
        let mut take_val = |name: &str| -> Result<String, String> {
            match inline_val.clone() {
                Some(v) => Ok(v),
                None => iter
                    .next()
                    .ok_or_else(|| format!("missing value for {name}")),
            }
        };

        match flag {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--host" => {
                cfg.host = take_val("--host")?;
            }
            "--port" => {
                let raw = take_val("--port")?;
                cfg.port = raw
                    .parse::<u16>()
                    .map_err(|_| format!("invalid --port: '{raw}'"))?;
            }
            "--public-origin" => {
                let raw = take_val("--public-origin")?;
                let trimmed = raw.trim().trim_end_matches('/').to_string();
                cfg.public_origin = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                };
            }
            "--trust-proxy-headers" => {
                cfg.trust_proxy_headers =
                    !matches!(inline_val.as_deref(), Some("0") | Some("false") | Some("no"));
            }
            "--auth-timeout-ms" => {
                let raw = take_val("--auth-timeout-ms")?;
                cfg.auth_timeout_ms = raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --auth-timeout-ms: '{raw}'"))?;
            }
            "--pending-timeout-ms" => {
                let raw = take_val("--pending-timeout-ms")?;
                cfg.pending_timeout_ms = raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --pending-timeout-ms: '{raw}'"))?;
            }
            "--idle-timeout-ms" => {
                let raw = take_val("--idle-timeout-ms")?;
                cfg.idle_timeout_ms = raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --idle-timeout-ms: '{raw}'"))?;
            }
            "--max-active" => {
                let raw = take_val("--max-active")?;
                cfg.max_active = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-active: '{raw}'"))?;
            }
            "--max-pending" => {
                let raw = take_val("--max-pending")?;
                cfg.max_pending = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-pending: '{raw}'"))?;
            }
            other => return Err(format!("unknown argument: '{other}' (try --help)")),
        }
    }
    Ok(CliAction::Run(cfg))
}

fn config_from_env() -> Result<RelayConfig, String> {
    let mut cfg = RelayConfig::default();
    if let Some(host) = env_string("PEERS_RELAY_HOST") {
        cfg.host = host;
    }
    if let Some(port) = env_parse::<u16>("PEERS_RELAY_PORT")? {
        cfg.port = port;
    }
    if let Some(origin) = env_string("PEERS_RELAY_PUBLIC_ORIGIN") {
        cfg.public_origin = Some(origin.trim_end_matches('/').to_string());
    }
    if let Some(raw) = env_string("PEERS_RELAY_TRUST_PROXY_HEADERS") {
        cfg.trust_proxy_headers = matches!(
            raw.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        );
    }
    if let Some(ms) = env_parse::<u64>("AUTH_TIMEOUT_MS")? {
        cfg.auth_timeout_ms = ms;
    }
    if let Some(ms) = env_parse::<u64>("PENDING_TIMEOUT_MS")? {
        cfg.pending_timeout_ms = ms;
    }
    if let Some(ms) = env_parse::<u64>("IDLE_TIMEOUT_MS")? {
        cfg.idle_timeout_ms = ms;
    }
    if let Some(n) = env_parse::<usize>("MAX_ACTIVE")? {
        cfg.max_active = n;
    }
    if let Some(n) = env_parse::<usize>("MAX_PENDING")? {
        cfg.max_pending = n;
    }
    Ok(cfg)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sigterm) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sigterm.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let base_cfg = match config_from_env() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("[peers-relay] error: {err}");
            return ExitCode::from(2);
        }
    };

    let action = match parse_args_with_base(env::args().skip(1), base_cfg) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("[peers-relay] error: {err}");
            return ExitCode::from(2);
        }
    };

    let config = match action {
        CliAction::Help => {
            print_help();
            return ExitCode::SUCCESS;
        }
        CliAction::Version => {
            println!("peers-relay {RELAY_VERSION} (contract v{RELAY_CONTRACT_VERSION})");
            return ExitCode::SUCCESS;
        }
        CliAction::Run(cfg) => cfg,
    };

    let server = match RelayServer::bind(config.clone()).await {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "[peers-relay] failed to bind {}:{}: {err}",
                config.host, config.port
            );
            return ExitCode::FAILURE;
        }
    };

    let bound = server.local_addr();
    let origin_display = config.public_origin.as_deref().unwrap_or(
        if config.trust_proxy_headers {
            "<derived from trusted proxy headers>"
        } else {
            "<pinned to local bind address>"
        },
    );
    println!(
        "[peers-relay] v{RELAY_VERSION} (Doriterm contract v{RELAY_CONTRACT_VERSION}) listening on http://{bound}"
    );
    println!(
        "[peers-relay] origin={origin_display} trust_proxy_headers={} max_active={} max_pending={} auth_timeout={}ms pending_timeout={}ms idle_timeout={}ms",
        config.trust_proxy_headers,
        config.max_active,
        config.max_pending,
        config.auth_timeout_ms,
        config.pending_timeout_ms,
        config.idle_timeout_ms,
    );

    if let Err(err) = server.run(shutdown_signal()).await {
        eprintln!("[peers-relay] server error: {err}");
        return ExitCode::FAILURE;
    }

    println!("[peers-relay] shutdown complete");
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_flags_and_help_parse() {
        let args = vec![
            "--host",
            "0.0.0.0",
            "--port=8443",
            "--public-origin",
            "wss://relay.example.com/",
            "--trust-proxy-headers",
            "--auth-timeout-ms",
            "5000",
            "--pending-timeout-ms=4000",
            "--idle-timeout-ms",
            "60000",
            "--max-active",
            "64",
            "--max-pending=16",
        ]
        .into_iter()
        .map(String::from);

        let action = parse_args_with_base(args, RelayConfig::default()).unwrap();
        let CliAction::Run(cfg) = action else {
            panic!("expected Run");
        };
        assert_eq!(cfg.host, "0.0.0.0");
        assert_eq!(cfg.port, 8443);
        assert_eq!(
            cfg.public_origin.as_deref(),
            Some("wss://relay.example.com")
        );
        assert!(cfg.trust_proxy_headers);
        assert_eq!(cfg.auth_timeout_ms, 5000);
        assert_eq!(cfg.pending_timeout_ms, 4000);
        assert_eq!(cfg.idle_timeout_ms, 60000);
        assert_eq!(cfg.max_active, 64);
        assert_eq!(cfg.max_pending, 16);

        assert_eq!(
            parse_args_with_base(["--help".to_string()], RelayConfig::default()).unwrap(),
            CliAction::Help
        );
        assert_eq!(
            parse_args_with_base(["-V".to_string()], RelayConfig::default()).unwrap(),
            CliAction::Version
        );
        assert!(parse_args_with_base(["--unknown".to_string()], RelayConfig::default()).is_err());
    }
}
