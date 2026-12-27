//! Standalone loopback HTTP server binary for `ga-library-server`.
//!
//! Configuration: `GA_LIBRARY_PORT` (default `47820`) and optional bounded
//! auto-ingest via `--watch-secs <N>` or `GA_LIBRARY_WATCH_SECS`.

use std::process::ExitCode;

use ga_library_core::LibraryStore;
use ga_library_server::{LibraryServerConfig, RunningLibraryServer};

const DEFAULT_SERVER_PORT: u16 = 47820;

fn parse_watch_secs() -> Result<Option<u64>, String> {
    let mut args = std::env::args().skip(1);
    let mut from_flag: Option<String> = None;
    while let Some(arg) = args.next() {
        if let Some(value) = arg.strip_prefix("--watch-secs=") {
            from_flag = Some(value.to_string());
        } else if arg == "--watch-secs" {
            from_flag = Some(args.next().ok_or("--watch-secs requires a value")?);
        } else {
            return Err(format!(
                "unknown argument '{arg}' (supported: --watch-secs <N>)"
            ));
        }
    }
    let raw = from_flag.or_else(|| std::env::var("GA_LIBRARY_WATCH_SECS").ok());
    match raw.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(text) => text
            .parse::<u64>()
            .map(Some)
            .map_err(|err| format!("invalid --watch-secs value '{text}': {err}")),
    }
}

fn parse_port_str(raw: Option<&str>, configured_port: u16) -> Result<u16, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(if configured_port != 0 {
            configured_port
        } else {
            DEFAULT_SERVER_PORT
        }),
        Some(text) => text
            .parse::<u16>()
            .map_err(|err| format!("invalid GA_LIBRARY_PORT value '{text}': {err}")),
    }
}

fn parse_port(configured_port: u16) -> Result<u16, String> {
    let raw = std::env::var("GA_LIBRARY_PORT").ok();
    parse_port_str(raw.as_deref(), configured_port)
}

#[tokio::main]
async fn main() -> ExitCode {
    let watch_interval_secs = match parse_watch_secs() {
        Ok(value) => value,
        Err(err) => {
            eprintln!("ga-library-server: {err}");
            return ExitCode::from(2);
        }
    };
    let library_root = LibraryStore::default_root_dir();
    let configured_port = LibraryStore::open(&library_root)
        .and_then(|s| s.load_app_settings())
        .map_or(0, |s| s.api.port);
    let port = match parse_port(configured_port) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("ga-library-server: {err}");
            return ExitCode::from(2);
        }
    };
    let config = LibraryServerConfig {
        port,
        library_root,
        watch_interval_secs,
        ..LibraryServerConfig::default()
    };
    match RunningLibraryServer::start(config).await {
        Ok(srv) => {
            println!("ga-library-server listening on {}", srv.base_url());
            if let Some(secs) = watch_interval_secs {
                println!("ga-library-server auto-ingest watch every {secs}s");
            }
            if let Err(err) = tokio::signal::ctrl_c().await {
                eprintln!("ga-library-server: ctrl-c listener stopped: {err}");
            }
            srv.shutdown().await;
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("ga-library-server: {err}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_port_str;

    #[test]
    fn parse_port_str_uses_env_then_settings_then_default() {
        assert_eq!(parse_port_str(None, 0), Ok(47820));
        assert_eq!(parse_port_str(Some(""), 0), Ok(47820));
        assert_eq!(parse_port_str(Some("   "), 48123), Ok(48123));
        assert_eq!(parse_port_str(None, 48123), Ok(48123));
        assert_eq!(parse_port_str(Some("0"), 48123), Ok(0));
        assert_eq!(parse_port_str(Some(" 8080 "), 48123), Ok(8080));
    }

    #[test]
    fn parse_port_str_rejects_invalid_and_out_of_range_values() {
        assert!(parse_port_str(Some("abc"), 0).is_err());
        assert!(parse_port_str(Some("-1"), 48123).is_err());
        assert!(parse_port_str(Some("70000"), 0).is_err());
    }
}
