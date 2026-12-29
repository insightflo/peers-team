pub mod auth;
#[allow(dead_code)]
pub mod broker_client;
#[allow(dead_code)]
pub mod github_sync;
#[allow(dead_code)]
pub mod http_proto;
pub mod installer;
pub mod mcp;
pub mod mcp_gateway;
pub mod server;

use crate::auth::{parse_allowed_emails, parse_trusted_proxy_ips, AuthConfig, AuthMode};
use crate::server::{ServerConfig, TeamServer};
use std::env;
use std::io::{self, Read};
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
           --host <HOST>                  Bind host (default: 127.0.0.1)\n\
           --port <PORT>                  Bind port (default: 8787)\n\
           --db <PATH>                    SQLite DB path (default: teamd.db)\n\
           --seed                         Seed demo data if DB is empty\n\
           --evidence-dir <DIR>           Directory for persisted evidence bundles (default: .teamd-evidence)\n\
           --github-token <TOKEN>         GitHub REST API token (default: GITHUB_TOKEN env)\n\
           --broker-url <URL>             peers-bridge broker base URL (default: PEERS_BROKER_URL env)\n\
           --broker-token <TOKEN>         peers-bridge broker hub token (default: PEERS_BROKER_TOKEN env)\n\
           --watchdog-sec <SECS>          Lease watchdog interval in seconds, 0 disables (default: 15)\n\
           --github-sync-sec <SECS>       Sync branches and pull requests this often when a GitHub token is\n\
                                          set, 0 disables (default: TEAMD_GITHUB_SYNC_SEC or 300)\n\
           --web-dir <DIR>                Optional directory containing team.html override\n\
           --public-url <URL>             Public hub base URL used for invite and join links\n\
                                          (default: TEAMD_PUBLIC_URL env)\n\
           --trust-proxy-headers          Honor the last X-Forwarded-For address from trusted proxy peers\n\
                                          (default: TEAMD_TRUST_PROXY_HEADERS=1; loopback only unless\n\
                                          TEAMD_TRUSTED_PROXY_IPS is set)\n\
           --require-cross-device         Accept evidence only from another device than the assignee's\n\
                                          (default: TEAMD_REQUIRE_CROSS_DEVICE or off)\n\
         \n\
         RELAY OPTIONS (Zero-VPN Blind E2EE Uplink):\n\
           --relay-url <WS_URL>           Outbound peers-relay URL (default: TEAMD_RELAY_URL env)\n\
           --relay-key-file <PATH>        Host Ed25519 keypair JSON path (default: TEAMD_RELAY_KEY_FILE env)\n\
         \n\
         AUTH OPTIONS:\n\
           --auth-mode <MODE>             none|password|cloudflare|both (default: TEAMD_AUTH_MODE or none)\n\
           --admin-user <USER>            Admin username (default: TEAMD_ADMIN_USER or admin)\n\
           --admin-password-hash <HASH>   PBKDF2-SHA256 hash (default: TEAMD_ADMIN_PASSWORD_HASH env)\n\
           --session-secret <SECRET>      HMAC session signing secret (default: TEAMD_SESSION_SECRET or random)\n\
           --cf-allowed-emails <LIST>     Comma-separated allowed CF emails (default: TEAMD_CF_ALLOWED_EMAILS env)\n\
           --cf-aud <AUD>                 Expected Cloudflare Access JWT aud (default: TEAMD_CF_AUD env)\n\
           --cf-team-domain <DOMAIN>      Expected Cloudflare Access issuer host (default: TEAMD_CF_TEAM_DOMAIN env)\n\
           --hash-password <PW>           Print PBKDF2-SHA256 hash for <PW> and exit 0\n\
           --hash-password-stdin          Read password from stdin, print PBKDF2-SHA256 hash and exit 0\n\
           -h, --help                     Show this help message",
        teamd_core::VERSION
    );
}

#[derive(Debug)]
enum ParseOutcome {
    Run(Box<ServerConfig>),
    HashPassword(String),
    HashPasswordStdin,
    Help,
}

fn env_non_empty(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// `0` turns the automatic sync off; short intervals would use up GitHub's hourly limit.
fn parse_sync_interval(raw: &str) -> Result<u64, String> {
    match raw.trim().parse::<u64>() {
        Ok(sec) if sec == 0 || sec >= 60 => Ok(sec),
        _ => Err(format!("invalid GitHub sync interval: {raw} (0, or 60 seconds and more)")),
    }
}

fn parse_positive_usize(raw: &str, name: &str) -> Result<usize, String> {
    match raw.trim().parse::<usize>() {
        Ok(n) if n >= 1 => Ok(n),
        _ => Err(format!("invalid {name}: {raw} (must be a positive integer)")),
    }
}

fn parse_positive_u64(raw: &str, name: &str) -> Result<u64, String> {
    match raw.trim().parse::<u64>() {
        Ok(n) if n >= 1 => Ok(n),
        _ => Err(format!("invalid {name}: {raw} (must be a positive integer)")),
    }
}

fn parse_trusted_proxy_list_raw(raw: &str) -> Result<Vec<String>, String> {
    let entries: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    parse_trusted_proxy_ips(raw)?;
    Ok(entries)
}

fn parse_args<I>(args: I) -> Result<ParseOutcome, String>
where
    I: IntoIterator<Item = String>,
{
    let mut auth_cfg = AuthConfig::default();
    if let Some(raw_mode) = env_non_empty("TEAMD_AUTH_MODE") {
        auth_cfg.mode = AuthMode::parse(&raw_mode)?;
    }
    if let Some(user) = env_non_empty("TEAMD_ADMIN_USER") {
        auth_cfg.admin_user = user;
    }
    if let Some(hash) = env_non_empty("TEAMD_ADMIN_PASSWORD_HASH") {
        auth_cfg.admin_password_hash = Some(hash);
    }
    if let Some(secret) = env_non_empty("TEAMD_SESSION_SECRET") {
        auth_cfg.session_secret = secret;
    }
    if let Some(emails) = env_non_empty("TEAMD_CF_ALLOWED_EMAILS") {
        auth_cfg.cf_allowed_emails = parse_allowed_emails(&emails);
    }
    if let Some(aud) = env_non_empty("TEAMD_CF_AUD") {
        auth_cfg.cf_aud = Some(aud);
    }
    if let Some(domain) = env_non_empty("TEAMD_CF_TEAM_DOMAIN") {
        auth_cfg.cf_team_domain = Some(domain);
    }

    let mut cfg = ServerConfig {
        github_token: env_non_empty("GITHUB_TOKEN"),
        broker_url: env_non_empty("PEERS_BROKER_URL"),
        broker_token: env_non_empty("PEERS_BROKER_TOKEN"),
        require_cross_device: env_non_empty("TEAMD_REQUIRE_CROSS_DEVICE")
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes")),
        relay_url: env_non_empty("TEAMD_RELAY_URL"),
        relay_key_file: env_non_empty("TEAMD_RELAY_KEY_FILE").map(PathBuf::from),
        github_sync_sec: match env_non_empty("TEAMD_GITHUB_SYNC_SEC") {
            Some(raw) => parse_sync_interval(&raw)?,
            None => ServerConfig::default().github_sync_sec,
        },
        header_read_timeout_sec: match env_non_empty("TEAMD_HEADER_READ_TIMEOUT_SEC") {
            Some(raw) => parse_positive_u64(&raw, "TEAMD_HEADER_READ_TIMEOUT_SEC")?,
            None => ServerConfig::default().header_read_timeout_sec,
        },
        max_connections: match env_non_empty("TEAMD_MAX_CONNECTIONS") {
            Some(raw) => parse_positive_usize(&raw, "TEAMD_MAX_CONNECTIONS")?,
            None => ServerConfig::default().max_connections,
        },
        max_conns_per_ip: match env_non_empty("TEAMD_MAX_CONNS_PER_IP") {
            Some(raw) => parse_positive_usize(&raw, "TEAMD_MAX_CONNS_PER_IP")?,
            None => ServerConfig::default().max_conns_per_ip,
        },
        max_conns_per_actor: match env_non_empty("TEAMD_MAX_CONNS_PER_ACTOR") {
            Some(raw) => parse_positive_usize(&raw, "TEAMD_MAX_CONNS_PER_ACTOR")?,
            None => ServerConfig::default().max_conns_per_actor,
        },
        public_url: env_non_empty("TEAMD_PUBLIC_URL"),
        trust_proxy_headers: env_non_empty("TEAMD_TRUST_PROXY_HEADERS")
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes")),
        trusted_proxy_ips: match env_non_empty("TEAMD_TRUSTED_PROXY_IPS") {
            Some(raw) => parse_trusted_proxy_list_raw(&raw)?,
            None => Vec::new(),
        },
        auth: auth_cfg,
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
            "--hash-password" => {
                let pw = take_val("--hash-password")?;
                return Ok(ParseOutcome::HashPassword(pw));
            }
            "--hash-password-stdin" => return Ok(ParseOutcome::HashPasswordStdin),
            "--trust-proxy-headers" => cfg.trust_proxy_headers = true,
            "--require-cross-device" => cfg.require_cross_device = true,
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
            "--github-sync-sec" => {
                let raw = take_val("--github-sync-sec")?;
                cfg.github_sync_sec = parse_sync_interval(&raw)?;
            }
            "--web-dir" => {
                let v = take_val("--web-dir")?;
                cfg.web_dir = if v.trim().is_empty() {
                    None
                } else {
                    Some(PathBuf::from(v))
                };
            }
            "--public-url" => {
                let v = take_val("--public-url")?;
                cfg.public_url = if v.trim().is_empty() {
                    None
                } else {
                    Some(v.trim().to_string())
                };
            }
            "--relay-url" => {
                let v = take_val("--relay-url")?;
                cfg.relay_url = if v.trim().is_empty() { None } else { Some(v) };
            }
            "--relay-key-file" => {
                let v = take_val("--relay-key-file")?;
                cfg.relay_key_file = if v.trim().is_empty() {
                    None
                } else {
                    Some(PathBuf::from(v))
                };
            }
            "--auth-mode" => {
                let raw = take_val("--auth-mode")?;
                cfg.auth.mode = AuthMode::parse(&raw)?;
            }
            "--admin-user" => {
                let v = take_val("--admin-user")?;
                if !v.trim().is_empty() {
                    cfg.auth.admin_user = v.trim().to_string();
                }
            }
            "--admin-password-hash" => {
                let v = take_val("--admin-password-hash")?;
                cfg.auth.admin_password_hash = if v.trim().is_empty() {
                    None
                } else {
                    Some(v.trim().to_string())
                };
            }
            "--session-secret" => {
                let v = take_val("--session-secret")?;
                if !v.trim().is_empty() {
                    cfg.auth.session_secret = v.trim().to_string();
                }
            }
            "--cf-allowed-emails" => {
                let v = take_val("--cf-allowed-emails")?;
                cfg.auth.cf_allowed_emails = parse_allowed_emails(&v);
            }
            "--cf-aud" => {
                let v = take_val("--cf-aud")?;
                cfg.auth.cf_aud = if v.trim().is_empty() {
                    None
                } else {
                    Some(v.trim().to_string())
                };
            }
            "--cf-team-domain" => {
                let v = take_val("--cf-team-domain")?;
                cfg.auth.cf_team_domain = if v.trim().is_empty() {
                    None
                } else {
                    Some(v.trim().to_string())
                };
            }
            unknown => return Err(format!("unknown argument: {unknown}")),
        }
    }

    if let Some(ref raw_url) = cfg.public_url {
        cfg.public_url = Some(
            crate::server::normalize_public_url(raw_url)
                .map_err(|e| format!("invalid --public-url value: {e}"))?,
        );
    }

    cfg.auth = cfg.auth.normalized();
    Ok(ParseOutcome::Run(Box::new(cfg)))
}

/// Settings the hub accepts but that most likely are not what the operator wants.
fn startup_warnings(cfg: &ServerConfig) -> Vec<String> {
    let mut warnings = Vec::new();
    let mode = cfg.auth.mode;
    if matches!(mode, AuthMode::Password | AuthMode::Both) && cfg.auth.admin_password_hash.is_none()
    {
        warnings.push(
            "nobody can sign in with a password: set TEAMD_ADMIN_PASSWORD_HASH \
             (`teamd --hash-password-stdin` prints the value)"
                .to_string(),
        );
    }
    if matches!(mode, AuthMode::Cloudflare | AuthMode::Both) && cfg.auth.cf_team_domain.is_none() {
        warnings.push(
            "nobody can sign in through Cloudflare Access: set TEAMD_CF_TEAM_DOMAIN".to_string(),
        );
    }
    let is_local = cfg.host == "localhost"
        || cfg.host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
    if mode == AuthMode::None && !is_local {
        warnings.push(format!(
            "sign-in is off, so everyone who can reach {} can use this hub: set TEAMD_AUTH_MODE",
            cfg.host
        ));
    }
    if let Some(ref raw_url) = cfg.public_url {
        if crate::server::is_loopback_url(raw_url) {
            warnings.push(format!(
                "TEAMD_PUBLIC_URL ({raw_url}) points to a loopback address; invite links will only work on this machine"
            ));
        }
    }
    warnings
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let cfg = match parse_args(args) {
        Ok(ParseOutcome::Help) => {
            print_help();
            return;
        }
        Ok(ParseOutcome::HashPassword(pw)) => {
            println!("{}", auth::hash_password(&pw));
            return;
        }
        Ok(ParseOutcome::HashPasswordStdin) => {
            let mut raw = String::new();
            if let Err(err) = io::stdin().read_to_string(&mut raw) {
                eprintln!("error: failed to read password from stdin: {err}");
                process::exit(1);
            }
            let pw = raw.trim_end_matches(&['\r', '\n'][..]);
            if pw.is_empty() {
                eprintln!("error: password from stdin must not be empty");
                process::exit(2);
            }
            println!("{}", auth::hash_password(pw));
            return;
        }
        Ok(ParseOutcome::Run(c)) => *c,
        Err(msg) => {
            eprintln!("error: {msg}");
            eprintln!("Try 'teamd --help' for usage.");
            process::exit(2);
        }
    };

    let db_display = cfg.db_path.display().to_string();
    let auth_mode_display = cfg.auth.mode.as_str();
    for warning in startup_warnings(&cfg) {
        eprintln!("warning: {warning}");
    }
    let server = match TeamServer::bind(cfg) {
        Ok(s) => s,
        Err(msg) => {
            eprintln!("error: {msg}");
            process::exit(1);
        }
    };

    let addr = server.addr();
    println!(
        "teamd (rust) listening on http://{}:{} db={} auth_mode={}",
        addr.ip(),
        addr.port(),
        db_display,
        auth_mode_display
    );
    if let Some(rs) = server.relay_status() {
        println!(
            "teamd relay uplink: url={} host_id={} sign_pub={}",
            rs.relay_url, rs.host_id, rs.sign_pub
        );
    }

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

        let hash_pw = parse_args(["--hash-password".to_string(), "my-secret".to_string()]).unwrap();
        assert!(matches!(hash_pw, ParseOutcome::HashPassword(ref pw) if pw == "my-secret"));

        let hash_stdin = parse_args(["--hash-password-stdin".to_string()]).unwrap();
        assert!(matches!(hash_stdin, ParseOutcome::HashPasswordStdin));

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
            "--github-sync-sec=0".to_string(),
            "--web-dir".to_string(),
            "/tmp/web".to_string(),
            "--public-url".to_string(),
            "https://hub.example/".to_string(),
            "--auth-mode".to_string(),
            "both".to_string(),
            "--admin-user".to_string(),
            "root".to_string(),
            "--admin-password-hash".to_string(),
            "pbkdf2_sha256$100000$aa$bb".to_string(),
            "--session-secret".to_string(),
            "fixed-secret".to_string(),
            "--cf-allowed-emails".to_string(),
            "Alice@Example.com, bob@example.com".to_string(),
            "--cf-aud".to_string(),
            "aud-123".to_string(),
            "--cf-team-domain".to_string(),
            "team.cloudflareaccess.com".to_string(),
            "--relay-url".to_string(),
            "wss://relay.example.com".to_string(),
            "--relay-key-file=/tmp/relay-host-key.json".to_string(),
            "--require-cross-device".to_string(),
        ])
        .unwrap();

        match parsed {
            ParseOutcome::Run(cfg) => {
                assert_eq!(cfg.host, "0.0.0.0");
                assert_eq!(cfg.port, 9090);
                assert!(cfg.require_cross_device);
                assert_eq!(cfg.db_path, PathBuf::from("/tmp/test.db"));
                assert!(cfg.seed);
                assert_eq!(cfg.evidence_dir, PathBuf::from("/tmp/ev"));
                assert_eq!(cfg.watchdog_sec, 0);
                assert_eq!(cfg.github_sync_sec, 0);
                assert_eq!(cfg.web_dir, Some(PathBuf::from("/tmp/web")));
                assert_eq!(cfg.public_url.as_deref(), Some("https://hub.example"));
                assert_eq!(cfg.auth.mode, AuthMode::Both);
                assert_eq!(cfg.auth.admin_user, "root");
                assert_eq!(
                    cfg.auth.admin_password_hash.as_deref(),
                    Some("pbkdf2_sha256$100000$aa$bb")
                );
                assert_eq!(cfg.auth.session_secret, "fixed-secret");
                assert_eq!(
                    cfg.auth.cf_allowed_emails,
                    vec!["alice@example.com", "bob@example.com"]
                );
                assert_eq!(cfg.auth.cf_aud.as_deref(), Some("aud-123"));
                assert_eq!(
                    cfg.auth.cf_team_domain.as_deref(),
                    Some("team.cloudflareaccess.com")
                );
                assert_eq!(cfg.relay_url.as_deref(), Some("wss://relay.example.com"));
                assert_eq!(
                    cfg.relay_key_file,
                    Some(PathBuf::from("/tmp/relay-host-key.json"))
                );
            }
            other => panic!("expected Run, got {other:?}"),
        }
    }

    #[test]
    fn warns_about_settings_that_lock_everyone_out_or_let_everyone_in() {
        let warnings = |args: &[&str]| match parse_args(args.iter().map(|a| a.to_string())) {
            Ok(ParseOutcome::Run(cfg)) => startup_warnings(&cfg),
            other => panic!("{other:?}"),
        };
        assert!(warnings(&["--auth-mode", "none"]).is_empty());
        assert!(warnings(&["--auth-mode", "none", "--host", "::1"]).is_empty());
        assert!(warnings(&["--auth-mode", "none", "--host", "0.0.0.0"])[0].contains("sign-in is off"));
        assert!(warnings(&["--auth-mode=password"])[0].contains("TEAMD_ADMIN_PASSWORD_HASH"));
        assert!(warnings(&["--auth-mode=cloudflare"])[0].contains("TEAMD_CF_TEAM_DOMAIN"));
        assert_eq!(warnings(&["--auth-mode=both"]).len(), 2);
        let ready = ["--auth-mode=password", "--admin-password-hash=x", "--host=0.0.0.0"];
        assert!(warnings(&ready).is_empty());
        assert!(
            warnings(&["--public-url=http://127.0.0.1:8787"])[0].contains("TEAMD_PUBLIC_URL")
        );
        assert!(parse_args(["--public-url", "ftp://hub.example"].map(String::from)).is_err());
    }

    #[test]
    fn validates_connection_limit_env_values() {
        assert_eq!(parse_positive_usize("128", "TEAMD_MAX_CONNECTIONS").unwrap(), 128);
        assert_eq!(parse_positive_usize(" 64 ", "TEAMD_MAX_CONNS_PER_IP").unwrap(), 64);
        assert_eq!(parse_positive_usize("192", "TEAMD_MAX_CONNS_PER_ACTOR").unwrap(), 192);
        assert_eq!(parse_positive_u64("3", "TEAMD_HEADER_READ_TIMEOUT_SEC").unwrap(), 3);
        assert!(parse_positive_u64("0", "TEAMD_HEADER_READ_TIMEOUT_SEC").is_err());
        assert!(parse_positive_usize("0", "TEAMD_MAX_CONNECTIONS").is_err());
        assert!(parse_positive_usize("-1", "TEAMD_MAX_CONNECTIONS").is_err());
        assert!(parse_positive_usize("abc", "TEAMD_MAX_CONNS_PER_IP").is_err());
        assert_eq!(
            parse_trusted_proxy_list_raw("127.0.0.1, 10.0.0.0/8").unwrap(),
            vec!["127.0.0.1".to_string(), "10.0.0.0/8".to_string()]
        );
        assert!(parse_trusted_proxy_list_raw("127.0.0.1, invalid").is_err());
    }
}
