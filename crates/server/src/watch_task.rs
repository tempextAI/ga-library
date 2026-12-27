//! Optional bounded polling auto-ingest task for `ga-library-server` (`--watch-secs`).

use std::sync::Arc;
use std::time::Duration;

use ga_library_core::{LibraryStore, WatchSnapshot, clamp_watch_interval_secs};
use tokio::task::JoinHandle;

/// Spawn a background task that runs [`LibraryStore::watch_tick`] every `interval_secs`.
///
/// Ticks run on the blocking pool. A failed tick keeps the previous snapshot and
/// the task keeps polling; the task ends when the server aborts it on shutdown.
pub(crate) fn spawn_watch_task(store: Arc<LibraryStore>, interval_secs: u64) -> JoinHandle<()> {
    let period = Duration::from_secs(clamp_watch_interval_secs(interval_secs));
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(period);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut snapshot = WatchSnapshot::default();
        for _ in 0..u64::MAX {
            ticker.tick().await;
            let tick_store = Arc::clone(&store);
            let previous = std::mem::take(&mut snapshot);
            let joined = tokio::task::spawn_blocking(move || {
                let outcome = tick_store.watch_tick(&previous);
                (previous, outcome)
            })
            .await;
            match joined {
                Ok((_, Ok((next, _report)))) => snapshot = next,
                Ok((previous, Err(err))) => {
                    snapshot = previous;
                    eprintln!("ga-library-server: watch tick failed: {err}");
                }
                Err(_cancelled) => break,
            }
        }
    })
}
