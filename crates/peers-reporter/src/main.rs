use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::atomic::AtomicBool;

use peers_relay::tunnel::RelayClientConfig;
use peers_reporter::{
    default_outbox_dir, FileOutbox, ReporterClient, ReporterDaemon, TaskMapping, DEFAULT_MAX_FILES,
};

struct CliArgs {
    teamd_url: String,
    token: String,
    relay_url: Option<String>,
    relay_host_id: Option<String>,
    relay_host_pub: Option<String>,
    outbox: PathBuf,
    max_files: usize,
    timeout: f64,
    verify_dir: Option<PathBuf>,
    task_map: Option<PathBuf>,
    dgate_db: Option<PathBuf>,
    peer_id: String,
    interval_sec: f64,
    flush_once: bool,
}

fn print_usage() {
    eprintln!(
        "peers-reporter {} — device-local dgate watcher & atomic outbox

USAGE:
    peers-reporter --teamd-url <URL> --token <TOKEN> [OPTIONS]
    peers-reporter --relay-url <WS_URL> --relay-host-id <ID> --relay-host-pub <B64URL> --token <TOKEN> [OPTIONS]

OPTIONS:
    --teamd-url <URL>          Base URL of teamd (e.g. http://127.0.0.1:8787; optional when --relay-url is set)
    --token <TOKEN>            Device Bearer token for teamd
    --relay-url <WS_URL>       Blind E2EE peers-relay URL (env: PEERS_RELAY_URL)
    --relay-host-id <ID>       Target teamd 26-char relay hostId (env: PEERS_RELAY_HOST_ID)
    --relay-host-pub <B64URL>  Pinned Ed25519 sign_pub of target teamd (env: PEERS_RELAY_HOST_PUB)
    --outbox <DIR>             Outbox directory (default: ~/.peers-team/outbox)
    --max-files <N>            Max pending outbox files (default: 500)
    --timeout <SEC>            HTTP/relay timeout seconds (default: 10.0)
    --verify-dir <DIR>         Optional .herdr/verify directory to scan
    --task-map <PATH>          Optional JSON file mapping fork_id -> task_id
    --dgate-db <PATH>          Optional dgate SQLite path (opened read-only)
    --peer-id <ID>             Reporter peer_id
    --interval-sec <N>         Daemon poll interval seconds (default: 5.0)
    --flush-once               Scan (if configured) and flush outbox once, then exit
    -h, --help                 Show this help message",
        env!("CARGO_PKG_VERSION")
    );
}

fn env_opt(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn next_val(args: &[String], idx: &mut usize, flag: &str) -> Result<String, String> {
    *idx += 1;
    args.get(*idx)
        .cloned()
        .ok_or_else(|| format!("Missing value for {flag}"))
}

fn parse_args(args: &[String]) -> Result<Option<CliArgs>, String> {
    let mut teamd_url: Option<String> = None;
    let mut token: Option<String> = None;
    let mut relay_url: Option<String> = env_opt("PEERS_RELAY_URL");
    let mut relay_host_id: Option<String> = env_opt("PEERS_RELAY_HOST_ID");
    let mut relay_host_pub: Option<String> = env_opt("PEERS_RELAY_HOST_PUB");
    let mut outbox: PathBuf = default_outbox_dir();
    let mut max_files: usize = DEFAULT_MAX_FILES;
    let mut timeout: f64 = 10.0;
    let mut verify_dir: Option<PathBuf> = None;
    let mut task_map: Option<PathBuf> = None;
    let mut dgate_db: Option<PathBuf> = None;
    let mut peer_id = String::new();
    let mut interval_sec: f64 = 5.0;
    let mut flush_once = false;

    let mut i = 1;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "-h" | "--help" => return Ok(None),
            "--teamd-url" => teamd_url = Some(next_val(args, &mut i, "--teamd-url")?),
            "--token" => token = Some(next_val(args, &mut i, "--token")?),
            "--relay-url" => relay_url = Some(next_val(args, &mut i, "--relay-url")?),
            "--relay-host-id" => relay_host_id = Some(next_val(args, &mut i, "--relay-host-id")?),
            "--relay-host-pub" => relay_host_pub = Some(next_val(args, &mut i, "--relay-host-pub")?),
            "--outbox" => outbox = PathBuf::from(next_val(args, &mut i, "--outbox")?),
            "--max-files" => {
                let raw = next_val(args, &mut i, "--max-files")?;
                max_files = raw
                    .parse()
                    .map_err(|_| format!("Invalid --max-files: {raw}"))?;
            }
            "--timeout" => {
                let raw = next_val(args, &mut i, "--timeout")?;
                timeout = raw
                    .parse()
                    .map_err(|_| format!("Invalid --timeout: {raw}"))?;
            }
            "--verify-dir" => verify_dir = Some(PathBuf::from(next_val(args, &mut i, "--verify-dir")?)),
            "--task-map" => task_map = Some(PathBuf::from(next_val(args, &mut i, "--task-map")?)),
            "--dgate-db" => dgate_db = Some(PathBuf::from(next_val(args, &mut i, "--dgate-db")?)),
            "--peer-id" => peer_id = next_val(args, &mut i, "--peer-id")?,
            "--interval-sec" | "--interval" => {
                let raw = next_val(args, &mut i, arg)?;
                interval_sec = raw
                    .parse()
                    .map_err(|_| format!("Invalid {arg}: {raw}"))?;
            }
            "--flush-once" => flush_once = true,
            other => return Err(format!("Unknown argument: {other}")),
        }
        i += 1;
    }

    let teamd_url = match (teamd_url, &relay_url) {
        (Some(u), _) => u,
        (None, Some(_)) => "relay://e2ee".to_string(),
        (None, None) => return Err("Missing required --teamd-url (or --relay-url)".to_string()),
    };
    let token = token.ok_or_else(|| "Missing required --token".to_string())?;

    if relay_url.is_some() && (relay_host_id.is_none() || relay_host_pub.is_none()) {
        return Err(
            "--relay-url requires both --relay-host-id and --relay-host-pub (pinned Ed25519 key)"
                .to_string(),
        );
    }

    Ok(Some(CliArgs {
        teamd_url,
        token,
        relay_url,
        relay_host_id,
        relay_host_pub,
        outbox,
        max_files,
        timeout,
        verify_dir,
        task_map,
        dgate_db,
        peer_id,
        interval_sec,
        flush_once,
    }))
}

fn run() -> Result<(), String> {
    let raw_args: Vec<String> = env::args().collect();
    let parsed = match parse_args(&raw_args)? {
        Some(cfg) => cfg,
        None => {
            print_usage();
            return Ok(());
        }
    };

    let task_map: HashMap<String, TaskMapping> = if let Some(ref map_path) = parsed.task_map {
        let raw = fs::read_to_string(map_path)
            .map_err(|e| format!("Failed to read --task-map {}: {e}", map_path.display()))?;
        serde_json::from_str(&raw)
            .map_err(|e| format!("Invalid --task-map JSON: {e}"))?
    } else {
        HashMap::new()
    };

    let outbox = FileOutbox::new(&parsed.outbox, parsed.max_files)
        .map_err(|e| format!("Failed to initialize outbox: {e}"))?;
    let mut client = ReporterClient::new(&parsed.teamd_url, &parsed.token, outbox, parsed.timeout);
    if let (Some(rurl), Some(rhid), Some(rpub)) = (
        parsed.relay_url.as_deref(),
        parsed.relay_host_id.as_deref(),
        parsed.relay_host_pub.as_deref(),
    ) {
        let relay_cfg = RelayClientConfig::new(rurl, rhid, rpub)
            .map_err(|e| format!("Invalid relay configuration: {e}"))?;
        client = client.with_relay(relay_cfg);
    }
    let daemon = ReporterDaemon::new(
        client,
        parsed.verify_dir,
        task_map,
        parsed.dgate_db,
        parsed.peer_id,
        parsed.interval_sec,
    );

    if parsed.flush_once {
        let res = daemon
            .run_once(false)
            .map_err(|e| format!("Flush failed: {e}"))?;
        let out = serde_json::to_string(&res)
            .map_err(|e| format!("Failed to serialize output: {e}"))?;
        println!("{out}");
        return Ok(());
    }

    let stop = AtomicBool::new(false);
    daemon
        .run_forever(&stop)
        .map_err(|e| format!("Daemon failed: {e}"))
}

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_args_flush_once() {
        let args: Vec<String> = vec![
            "peers-reporter",
            "--teamd-url",
            "http://127.0.0.1:8765",
            "--token",
            "tok-1",
            "--outbox",
            "/tmp/ob",
            "--verify-dir",
            "/tmp/vd",
            "--dgate-db",
            "/tmp/dgate.db",
            "--peer-id",
            "mac-1",
            "--interval-sec",
            "2.5",
            "--flush-once",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let cfg = parse_args(&args).unwrap().unwrap();
        assert_eq!(cfg.teamd_url, "http://127.0.0.1:8765");
        assert_eq!(cfg.token, "tok-1");
        assert_eq!(cfg.outbox, PathBuf::from("/tmp/ob"));
        assert_eq!(cfg.verify_dir, Some(PathBuf::from("/tmp/vd")));
        assert_eq!(cfg.dgate_db, Some(PathBuf::from("/tmp/dgate.db")));
        assert_eq!(cfg.peer_id, "mac-1");
        assert!((cfg.interval_sec - 2.5).abs() < f64::EPSILON);
        assert!(cfg.flush_once);
    }

    #[test]
    fn test_parse_args_relay_mode() {
        let args: Vec<String> = vec![
            "peers-reporter",
            "--relay-url",
            "wss://relay.example.com",
            "--relay-host-id",
            "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--relay-host-pub",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "--token",
            "tok-relay",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let cfg = parse_args(&args).unwrap().unwrap();
        assert_eq!(cfg.teamd_url, "relay://e2ee");
        assert_eq!(cfg.relay_url.as_deref(), Some("wss://relay.example.com"));
        assert_eq!(cfg.relay_host_id.as_deref(), Some("aaaaaaaaaaaaaaaaaaaaaaaaaa"));

        // Missing --relay-host-pub must fail cleanly
        let bad: Vec<String> = vec![
            "peers-reporter",
            "--relay-url",
            "wss://relay.example.com",
            "--token",
            "tok-relay",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert!(parse_args(&bad).is_err());
    }
}
