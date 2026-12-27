//! Bounded polling auto-ingest command (`ga-library watch`).

use std::path::Path;
use std::time::Duration;

use ga_library_core::{LibraryStore, WatchSnapshot, WatchTickReport, clamp_watch_interval_secs};
use serde_json::json;

use crate::{Outcome, fail, ok};

/// Poll saved sync sources and auto-ingest new or changed documents.
///
/// Runs `max_ticks` ticks (at least one), or until interrupted when omitted.
/// Each tick that changes the catalog prints one `watch.tick` JSON line to stderr.
pub(crate) fn run_watch(
    home: &Path,
    interval_secs: u64,
    max_ticks: Option<u64>,
    dry_run: bool,
) -> Outcome {
    let store = match LibraryStore::open(home) {
        Ok(s) => s,
        Err(err) => return fail("watch", err.to_string()),
    };
    let interval = clamp_watch_interval_secs(interval_secs);
    if dry_run {
        return match store.list_sync_sources() {
            Ok(sources) => ok(
                "watch",
                json!({ "dry_run": true, "interval_secs": interval, "sources": sources }),
                format!(
                    "Would watch {} sync source(s) every {interval}s",
                    sources.len()
                ),
            ),
            Err(err) => fail("watch", err.to_string()),
        };
    }
    let tick_budget = max_ticks.map_or(u64::MAX, |m| m.max(1));
    let mut snapshot = WatchSnapshot::default();
    let mut totals = WatchTickReport::default();
    let mut ticks = 0u64;
    for tick in 0..tick_budget {
        if tick > 0 {
            std::thread::sleep(Duration::from_secs(interval));
        }
        let (next, report) = match store.watch_tick(&snapshot) {
            Ok(pair) => pair,
            Err(err) => return fail("watch", err.to_string()),
        };
        snapshot = next;
        ticks += 1;
        accumulate(&mut totals, &report);
        if report.changed() {
            eprintln!(
                "{}",
                json!({ "event": "watch.tick", "tick": ticks, "report": report })
            );
        }
    }
    ok(
        "watch",
        json!({
            "ticks": ticks,
            "interval_secs": interval,
            "totals": totals,
            "files_tracked": snapshot.files.len(),
            "bundles_tracked": snapshot.bundles.len(),
        }),
        format!(
            "Watched {ticks} tick(s): ingested {}, re-synced {} bundle(s), cached {} cover(s)",
            totals.files_ingested, totals.bundles_resynced, totals.covers_cached
        ),
    )
}

fn accumulate(totals: &mut WatchTickReport, report: &WatchTickReport) {
    totals.sources_scanned = report.sources_scanned;
    totals.files_seen = report.files_seen;
    totals.files_ingested += report.files_ingested;
    totals.files_failed += report.files_failed;
    totals.entries_retired += report.entries_retired;
    totals.bundles_resynced += report.bundles_resynced;
    totals.covers_cached += report.covers_cached;
    totals.retrieval_synced |= report.retrieval_synced;
    totals.deferred = report.deferred;
}
