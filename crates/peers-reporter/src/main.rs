use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::AtomicBool;

use peers_relay::tunnel::RelayClientConfig;
use peers_reporter::{
    default_outbox_dir, FileOutbox, ReporterClient, ReporterDaemon, TaskMapping, DEFAULT_MAX_FILES,
};

const TOKEN_ENV_VARS: [&str; 3] = [
    "PEERS_TEAM_TOKEN",
    "PEERS_DEVICE_TOKEN",
    "TEAMD_DEVICE_TOKEN",
];

struct CliArgs {
    teamd_url: String,
    token: String,
    token_from_argv: bool,
    token_file_warning: Option<String>,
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
    peers-reporter --teamd-url <URL> --token-file <PATH> [OPTIONS]
    peers-reporter --relay-url <WS_URL> --relay-host-id <ID> --relay-host-pub <B64URL> --token-file <PATH> [OPTIONS]

OPTIONS:
    --teamd-url <URL>          Base URL of teamd (e.g. http://127.0.0.1:8787; optional when --relay-url is set)
    --token-file <PATH>        Read device Bearer token from a protected file (recommended: chmod 600)
    --token <TOKEN>            Device Bearer token (deprecated: exposes credential in argv; prefer --token-file or env)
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
    -h, --help                 Show this help message

TOKEN ENV FALLBACK (first non-empty wins):
    PEERS_TEAM_TOKEN, PEERS_DEVICE_TOKEN, TEAMD_DEVICE_TOKEN",
        env!("CARGO_PKG_VERSION")
    );
}

fn env_opt(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn env_token_with(get_env: &impl Fn(&str) -> Option<String>) -> Option<String> {
    for key in TOKEN_ENV_VARS {
        if let Some(val) = get_env(key)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            return Some(val);
        }
    }
    None
}

fn read_token_file(path: &Path) -> Result<(String, Option<String>), String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("Failed to read --token-file {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "--token-file {} is not a regular file",
            path.display()
        ));
    }

    #[cfg(unix)]
    let warning = {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            Some(format!(
                "token file {} has permissions {:04o} (accessible by group/others); recommend chmod 600",
                path.display(),
                mode
            ))
        } else {
            None
        }
    };
    #[cfg(not(unix))]
    let warning: Option<String> = None;

    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read --token-file {}: {e}", path.display()))?;
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        return Err(format!("--token-file {} is empty", path.display()));
    }
    Ok((trimmed, warning))
}

fn next_val(args: &[String], idx: &mut usize, flag: &str) -> Result<String, String> {
    *idx += 1;
    args.get(*idx)
        .cloned()
        .ok_or_else(|| format!("Missing value for {flag}"))
}

fn format_unknown_arg(arg: &str) -> String {
    let name = arg.split_once('=').map(|(k, _)| k).unwrap_or(arg);
    format!("Unknown argument: {name}")
}

fn parse_args(args: &[String]) -> Result<Option<CliArgs>, String> {
    parse_args_with_env(args, env_opt)
}

fn parse_args_with_env(
    args: &[String],
    get_env: impl Fn(&str) -> Option<String>,
) -> Result<Option<CliArgs>, String> {
    let mut teamd_url: Option<String> = None;
    let mut token_cli: Option<String> = None;
    let mut token_file: Option<PathBuf> = None;
    let mut relay_url: Option<String> = get_env("PEERS_RELAY_URL");
    let mut relay_host_id: Option<String> = get_env("PEERS_RELAY_HOST_ID");
    let mut relay_host_pub: Option<String> = get_env("PEERS_RELAY_HOST_PUB");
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
            "--token" => {
                let val = next_val(args, &mut i, "--token")?;
                if val.trim().is_empty() {
                    return Err("--token must not be empty".to_string());
                }
                token_cli = Some(val);
            }
            "--token-file" => {
                token_file = Some(PathBuf::from(next_val(args, &mut i, "--token-file")?));
            }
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
            other => return Err(format_unknown_arg(other)),
        }
        i += 1;
    }

    if token_cli.is_some() && token_file.is_some() {
        return Err("Specify only one of --token or --token-file".to_string());
    }

    let teamd_url = match (teamd_url, &relay_url) {
        (Some(u), _) => u,
        (None, Some(_)) => "relay://e2ee".to_string(),
        (None, None) => return Err("Missing required --teamd-url (or --relay-url)".to_string()),
    };

    let (token, token_from_argv, token_file_warning) = if let Some(path) = token_file {
        let (tok, warn) = read_token_file(&path)?;
        (tok, false, warn)
    } else if let Some(tok) = token_cli {
        (tok, true, None)
    } else if let Some(tok) = env_token_with(&get_env) {
        (tok, false, None)
    } else {
        return Err(
            "Missing required token (provide --token-file <PATH>, or set PEERS_TEAM_TOKEN / PEERS_DEVICE_TOKEN / TEAMD_DEVICE_TOKEN)"
                .to_string(),
        );
    };

    if relay_url.is_some() && (relay_host_id.is_none() || relay_host_pub.is_none()) {
        return Err(
            "--relay-url requires both --relay-host-id and --relay-host-pub (pinned Ed25519 key)"
                .to_string(),
        );
    }

    Ok(Some(CliArgs {
        teamd_url,
        token,
        token_from_argv,
        token_file_warning,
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

    if parsed.token_from_argv {
        eprintln!(
            "notice: --token exposes the credential in process argv; prefer --token-file <path> or PEERS_TEAM_TOKEN / PEERS_DEVICE_TOKEN / TEAMD_DEVICE_TOKEN"
        );
    }
    if let Some(ref warning) = parsed.token_file_warning {
        eprintln!("warning: {warning}");
    }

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
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = env::temp_dir().join(format!(
                "peers-reporter-cli-test-{}-{}-{}",
                std::process::id(),
                label,
                n
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| String::from(*s)).collect()
    }

    fn env_from<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_string())
        }
    }

    #[test]
    fn test_parse_args_flush_once() {
        let a = args(&[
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
        ]);

        let cfg = parse_args_with_env(&a, env_from(&[])).unwrap().unwrap();
        assert_eq!(cfg.teamd_url, "http://127.0.0.1:8765");
        assert_eq!(cfg.token, "tok-1");
        assert!(cfg.token_from_argv);
        assert!(cfg.token_file_warning.is_none());
        assert_eq!(cfg.outbox, PathBuf::from("/tmp/ob"));
        assert_eq!(cfg.verify_dir, Some(PathBuf::from("/tmp/vd")));
        assert_eq!(cfg.dgate_db, Some(PathBuf::from("/tmp/dgate.db")));
        assert_eq!(cfg.peer_id, "mac-1");
        assert!((cfg.interval_sec - 2.5).abs() < f64::EPSILON);
        assert!(cfg.flush_once);
    }

    #[test]
    fn test_parse_args_relay_mode() {
        let a = args(&[
            "peers-reporter",
            "--relay-url",
            "wss://relay.example.com",
            "--relay-host-id",
            "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--relay-host-pub",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "--token",
            "tok-relay",
        ]);
        let cfg = parse_args_with_env(&a, env_from(&[])).unwrap().unwrap();
        assert_eq!(cfg.teamd_url, "relay://e2ee");
        assert_eq!(cfg.relay_url.as_deref(), Some("wss://relay.example.com"));
        assert_eq!(
            cfg.relay_host_id.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert!(cfg.token_from_argv);

        // Missing --relay-host-pub must fail cleanly
        let bad = args(&[
            "peers-reporter",
            "--relay-url",
            "wss://relay.example.com",
            "--token",
            "tok-relay",
        ]);
        assert!(parse_args_with_env(&bad, env_from(&[])).is_err());
    }

    #[test]
    fn test_parse_args_token_file_trimmed_and_protected() {
        let td = TempDir::new("tok-ok");
        let tok_path = td.path().join("device.token");
        fs::write(&tok_path, "  tok-from-file\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tok_path, fs::Permissions::from_mode(0o600)).unwrap();
        }

        let a = args(&[
            "peers-reporter",
            "--teamd-url",
            "http://127.0.0.1:8787",
            "--token-file",
            tok_path.to_str().unwrap(),
        ]);
        let cfg = parse_args_with_env(&a, env_from(&[("PEERS_TEAM_TOKEN", "env-tok")]))
            .unwrap()
            .unwrap();
        assert_eq!(cfg.token, "tok-from-file");
        assert!(!cfg.token_from_argv);
        assert!(cfg.token_file_warning.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn test_parse_args_token_file_permissive_mode_warns() {
        use std::os::unix::fs::PermissionsExt;
        let td = TempDir::new("tok-perm");
        let tok_path = td.path().join("device.token");
        let sample_val = "sample-file-val-123";
        fs::write(&tok_path, format!("{sample_val}\n")).unwrap();
        fs::set_permissions(&tok_path, fs::Permissions::from_mode(0o644)).unwrap();

        let a = args(&[
            "peers-reporter",
            "--teamd-url",
            "http://127.0.0.1:8787",
            "--token-file",
            tok_path.to_str().unwrap(),
        ]);
        let cfg = parse_args_with_env(&a, env_from(&[])).unwrap().unwrap();
        assert_eq!(cfg.token, sample_val);
        assert!(!cfg.token_from_argv);
        let warn = cfg.token_file_warning.expect("expected chmod 600 warning");
        assert!(warn.contains("chmod 600"), "unexpected warning: {warn}");
        assert!(!warn.contains(sample_val), "warning must not leak token");
    }

    #[test]
    fn test_parse_args_token_file_errors() {
        let td = TempDir::new("tok-err");
        let missing = td.path().join("missing.token");
        let empty = td.path().join("empty.token");
        let ws = td.path().join("ws.token");
        fs::write(&empty, "").unwrap();
        fs::write(&ws, "  \n\t ").unwrap();

        for path in [&missing, &empty, &ws, &td.path().to_path_buf()] {
            let a = args(&[
                "peers-reporter",
                "--teamd-url",
                "http://127.0.0.1:8787",
                "--token-file",
                path.to_str().unwrap(),
            ]);
            assert!(
                parse_args_with_env(&a, env_from(&[])).is_err(),
                "expected error for {}",
                path.display()
            );
        }

        // Empty error specifically mentions empty
        let a_empty = args(&[
            "peers-reporter",
            "--teamd-url",
            "http://127.0.0.1:8787",
            "--token-file",
            empty.to_str().unwrap(),
        ]);
        let err = parse_args_with_env(&a_empty, env_from(&[]))
            .err()
            .expect("expected empty file error");
        assert!(err.contains("empty"), "unexpected error: {err}");

        // Reject combining --token and --token-file
        let valid = td.path().join("valid.token");
        fs::write(&valid, "tok-v").unwrap();
        let both = args(&[
            "peers-reporter",
            "--teamd-url",
            "http://127.0.0.1:8787",
            "--token",
            "tok-cli",
            "--token-file",
            valid.to_str().unwrap(),
        ]);
        assert!(parse_args_with_env(&both, env_from(&[])).is_err());

        // Reject empty --token
        let blank_cli = args(&[
            "peers-reporter",
            "--teamd-url",
            "http://127.0.0.1:8787",
            "--token",
            "   ",
        ]);
        assert!(parse_args_with_env(&blank_cli, env_from(&[])).is_err());
    }

    #[test]
    fn test_parse_args_token_env_fallback_and_precedence() {
        let base = args(&[
            "peers-reporter",
            "--teamd-url",
            "http://127.0.0.1:8787",
        ]);

        // Missing from all sources fails with guidance
        let err = parse_args_with_env(&base, env_from(&[]))
            .err()
            .expect("expected missing token error");
        assert!(err.contains("--token-file"));
        assert!(err.contains("PEERS_TEAM_TOKEN"));
        assert!(err.contains("PEERS_DEVICE_TOKEN"));
        assert!(err.contains("TEAMD_DEVICE_TOKEN"));

        // Each env var alone works and sets token_from_argv = false
        for (key, val) in [
            ("PEERS_TEAM_TOKEN", "  team-tok\n"),
            ("PEERS_DEVICE_TOKEN", "device-tok"),
            ("TEAMD_DEVICE_TOKEN", "teamd-tok"),
        ] {
            let cfg = parse_args_with_env(&base, env_from(&[(key, val)]))
                .unwrap()
                .unwrap();
            assert_eq!(cfg.token, val.trim());
            assert!(!cfg.token_from_argv);
        }

        // Priority order: PEERS_TEAM_TOKEN > PEERS_DEVICE_TOKEN > TEAMD_DEVICE_TOKEN
        let cfg = parse_args_with_env(
            &base,
            env_from(&[
                ("PEERS_TEAM_TOKEN", "first"),
                ("PEERS_DEVICE_TOKEN", "second"),
                ("TEAMD_DEVICE_TOKEN", "third"),
            ]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(cfg.token, "first");

        // Blank higher-priority env falls through
        let cfg = parse_args_with_env(
            &base,
            env_from(&[
                ("PEERS_TEAM_TOKEN", "   "),
                ("PEERS_DEVICE_TOKEN", "second"),
                ("TEAMD_DEVICE_TOKEN", "third"),
            ]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(cfg.token, "second");

        let cfg = parse_args_with_env(
            &base,
            env_from(&[
                ("PEERS_TEAM_TOKEN", ""),
                ("PEERS_DEVICE_TOKEN", "\n"),
                ("TEAMD_DEVICE_TOKEN", "third"),
            ]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(cfg.token, "third");

        // Explicit --token overrides env and marks token_from_argv
        let with_cli = args(&[
            "peers-reporter",
            "--teamd-url",
            "http://127.0.0.1:8787",
            "--token",
            "cli-override",
        ]);
        let cfg = parse_args_with_env(&with_cli, env_from(&[("PEERS_TEAM_TOKEN", "first")]))
            .unwrap()
            .unwrap();
        assert_eq!(cfg.token, "cli-override");
        assert!(cfg.token_from_argv);
    }

    #[test]
    fn test_unknown_argument_omits_value_after_equals() {
        let with_val = args(&["peers-reporter", "--unknown=sentinel-value"]);
        let err = parse_args_with_env(&with_val, env_from(&[]))
            .err()
            .expect("expected unknown argument error");
        assert_eq!(err, "Unknown argument: --unknown");
        assert!(!err.contains("sentinel-value"));

        let multi_eq = args(&["peers-reporter", "--unknown=first=second"]);
        let err = parse_args_with_env(&multi_eq, env_from(&[]))
            .err()
            .expect("expected unknown argument error");
        assert_eq!(err, "Unknown argument: --unknown");
        assert!(!err.contains("first"));
        assert!(!err.contains("second"));

        let no_val = args(&["peers-reporter", "--unknown"]);
        let err = parse_args_with_env(&no_val, env_from(&[]))
            .err()
            .expect("expected unknown argument error");
        assert_eq!(err, "Unknown argument: --unknown");

        let positional = args(&["peers-reporter", "unexpected"]);
        let err = parse_args_with_env(&positional, env_from(&[]))
            .err()
            .expect("expected unknown argument error");
        assert_eq!(err, "Unknown argument: unexpected");

        let positional_eq = args(&["peers-reporter", "key=sentinel-value"]);
        let err = parse_args_with_env(&positional_eq, env_from(&[]))
            .err()
            .expect("expected unknown argument error");
        assert_eq!(err, "Unknown argument: key");
        assert!(!err.contains("sentinel-value"));

        let leading_eq = args(&["peers-reporter", "=sentinel-value"]);
        let err = parse_args_with_env(&leading_eq, env_from(&[]))
            .err()
            .expect("expected unknown argument error");
        assert_eq!(err, "Unknown argument: ");
        assert!(!err.contains("sentinel-value"));
    }
}
