//! The replication monitor's checks over a period, and the KPIs they give.
//!
//! The monitor adds one small Parquet file per check, so a month is tens of
//! thousands of files. Each is read once: what the KPIs need from it is kept
//! in a local cache, and later loads only read the files added since.
//!
//! The table's data files are listed rather than its Delta log, which by
//! default only goes back 30 days and takes two requests per check.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::replication::{self, LakehouseRef, ReplicationHealth};
use super::store;

/// Files read at the same time.
const PARALLEL: usize = 32;
/// Files read between two saves of the cache (and two token refreshes).
const CHUNK: usize = 500;
/// Tries per file: OneLake throttles a burst of reads now and then.
const TRIES: u32 = 3;
/// Starts the problem that is the monitor's own verdict. The others are faults
/// measured from the check's figures.
const STATUS_PROBLEM: &str = "Monitor status: ";

/// What the KPIs keep of one check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    /// When the monitor ran the check, Unix seconds.
    pub at: i64,
    /// What it found wrong, the monitor's own status included.
    pub problems: Vec<String>,
    pub errors: i64,
    pub subscriptions: Vec<SampleSubscription>,
    /// Tables whose row count differs from the source.
    pub behind: Vec<(String, i64)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SampleSubscription {
    pub name: String,
    pub latency_s: Option<i64>,
    pub threshold_s: Option<i64>,
}

impl Sample {
    /// `None` when the check's timestamp cannot be read.
    pub fn from_health(h: &ReplicationHealth) -> Option<Self> {
        let at = DateTime::parse_from_rfc3339(&h.checked_at)
            .ok()?
            .timestamp();
        Some(Sample {
            at,
            problems: problems(h),
            errors: h.distribution_errors,
            subscriptions: h
                .subscriptions
                .iter()
                .map(|s| SampleSubscription {
                    name: format!("{} → {}", s.publication, s.subscriber_db),
                    latency_s: s.latency_s,
                    threshold_s: s.latency_threshold_s,
                })
                .collect(),
            behind: h
                .articles_behind
                .iter()
                .map(|a| (a.name.clone(), a.rows_diff))
                .collect(),
        })
    }
}

impl Sample {
    /// Whether the check reports a fault: a failure, latency over threshold,
    /// a table that failed to synchronise or a distribution error.
    fn has_fault(&self) -> bool {
        self.problems.iter().any(|p| !p.starts_with(STATUS_PROBLEM))
    }

    /// Whether the monitor's own status was anything but success.
    fn has_warning(&self) -> bool {
        self.problems.iter().any(|p| p.starts_with(STATUS_PROBLEM))
    }
}

/// What [`ReplicationHealth::is_healthy`] found wrong, in words.
fn problems(h: &ReplicationHealth) -> Vec<String> {
    let mut found = Vec::new();
    if !h.overall_status.eq_ignore_ascii_case("success") {
        found.push(format!("{STATUS_PROBLEM}{}", h.overall_status));
    }
    if h.has_failures {
        found.push("Monitor reported failures".to_string());
    }
    if h.subscriptions.iter().any(|s| s.over_threshold()) {
        found.push("Latency over threshold".to_string());
    }
    if !h.failed_articles.is_empty() {
        found.push("Tables failed to synchronise".to_string());
    }
    if h.distribution_errors > 0 {
        found.push("Distribution errors".to_string());
    }
    found
}

/// One data file already read.
#[derive(Serialize, Deserialize)]
struct CachedFile {
    file: String,
    samples: Vec<Sample>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct History {
    /// Oldest first, one per check.
    pub samples: Vec<Sample>,
    /// Files that could not be read: the figures miss those checks.
    pub unread: usize,
}

/// The checks of the last `days` days. `progress` gets (files read, files to
/// read), which only counts those the cache does not hold yet.
pub async fn load(
    lh: &LakehouseRef,
    table: &str,
    days: i64,
    mut progress: impl FnMut(usize, usize),
) -> Result<History, String> {
    let since = Utc::now() - chrono::Duration::days(days);
    let cache = cache_path(lh, table);
    let mut known = cache.as_deref().map(read_cache).unwrap_or_default();

    let (client, token) = replication::onelake_client().await?;
    let dir = format!("{}/Tables/{table}", lh.lakehouse);
    let pages = replication::list_pages(&client, &token, &lh.workspace, &dir, table).await?;
    let listed: Vec<(String, DateTime<Utc>)> = pages.iter().flat_map(|p| data_files(p)).collect();
    if listed.is_empty() {
        return Err(format!(
            "No data files found for {table} in this Lakehouse. Is the replication \
             monitor writing to it?"
        ));
    }
    // Newest first, so an interrupted first load keeps the recent days.
    let mut wanted: Vec<&(String, DateTime<Utc>)> =
        listed.iter().filter(|(_, at)| *at >= since).collect();
    wanted.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
    let in_period: HashSet<&str> = wanted.iter().map(|(n, _)| n.as_str()).collect();
    known.retain(|name, _| in_period.contains(name.as_str()));
    let missing: Vec<String> = wanted
        .iter()
        .filter(|(n, _)| !known.contains_key(n))
        .map(|(n, _)| n.clone())
        .collect();

    let total = missing.len();
    let mut done = 0;
    let mut unread = 0;
    progress(done, total);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| format!("OneLake: {e}"))?;

    for chunk in missing.chunks(CHUNK) {
        // A long first load can outlive one token.
        let token = tokio::task::spawn_blocking(replication::storage_token)
            .await
            .map_err(|e| e.to_string())??;
        let mut queue = chunk.iter().cloned();
        let mut reads = tokio::task::JoinSet::new();
        let mut failed = 0;
        let mut last_error = String::new();
        loop {
            while reads.len() < PARALLEL {
                let Some(name) = queue.next() else { break };
                let url = format!("{}/{}/{dir}/{name}", replication::ONELAKE, lh.workspace);
                let (client, token, table) = (client.clone(), token.clone(), table.to_string());
                reads.spawn(async move {
                    let result = read_file(&client, &token, &url, &table).await;
                    (name, result)
                });
            }
            let Some(joined) = reads.join_next().await else {
                break;
            };
            let (name, result) = joined.map_err(|e| e.to_string())?;
            match result {
                Ok(samples) => {
                    known.insert(name, samples);
                }
                Err(e) => {
                    failed += 1;
                    last_error = e;
                }
            }
            done += 1;
            progress(done, total);
        }
        // Nothing at all came through: access or network, not a bad file.
        if failed == chunk.len() {
            return Err(last_error);
        }
        unread += failed;
        if let Some(path) = &cache {
            write_cache(path, &known);
        }
    }

    // A compacted file repeats checks that its originals also hold.
    let since = since.timestamp();
    let mut by_time: BTreeMap<i64, Sample> = BTreeMap::new();
    for s in known.into_values().flatten() {
        if s.at >= since {
            by_time.insert(s.at, s);
        }
    }
    Ok(History {
        samples: by_time.into_values().collect(),
        unread,
    })
}

async fn read_file(
    client: &reqwest::Client,
    token: &str,
    url: &str,
    table: &str,
) -> Result<Vec<Sample>, String> {
    let mut tried = 0;
    let bytes = loop {
        tried += 1;
        match replication::get(client, token, url, table).await {
            Ok(b) => break b,
            Err(e) if tried >= TRIES => return Err(e),
            Err(_) => tokio::time::sleep(Duration::from_secs(u64::from(tried) * 2)).await,
        }
    };
    samples_in(bytes)
}

fn samples_in(bytes: bytes::Bytes) -> Result<Vec<Sample>, String> {
    use parquet::file::reader::{FileReader, SerializedFileReader};
    let reader = SerializedFileReader::new(bytes).map_err(|e| format!("parquet: {e}"))?;
    let rows = reader
        .get_row_iter(None)
        .map_err(|e| format!("parquet: {e}"))?;
    let mut samples = Vec::new();
    for row in rows {
        let row: Value = row.map_err(|e| format!("parquet: {e}"))?.to_json_value();
        samples.extend(Sample::from_health(&replication::parse_health(&row)));
    }
    Ok(samples)
}

/// Data files of one listing page, with when they were written.
fn data_files(listing: &str) -> Vec<(String, DateTime<Utc>)> {
    let json: Value = serde_json::from_str(listing).unwrap_or(Value::Null);
    json["paths"]
        .as_array()
        .map(|paths| {
            paths
                .iter()
                .filter_map(|p| {
                    let name = p["name"].as_str()?.rsplit('/').next()?;
                    if !name.ends_with(".parquet") {
                        return None;
                    }
                    let at = DateTime::parse_from_rfc2822(p["lastModified"].as_str()?).ok()?;
                    Some((name.to_string(), at.with_timezone(&Utc)))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn cache_path(lh: &LakehouseRef, table: &str) -> Option<PathBuf> {
    let key: String = format!("{}_{}_{table}", lh.workspace, lh.lakehouse)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(
        dirs::cache_dir()?
            .join("ais-monitor")
            .join("replication")
            .join(format!("{key}.jsonl")),
    )
}

/// A line that cannot be read is skipped: that file is simply read again.
fn read_cache(path: &Path) -> HashMap<String, Vec<Sample>> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<CachedFile>(l).ok())
        .map(|c| (c.file, c.samples))
        .collect()
}

/// Best effort: without the cache the next load is only slower.
fn write_cache(path: &Path, known: &HashMap<String, Vec<Sample>>) {
    let mut out = String::new();
    for (file, samples) in known {
        let line = CachedFile {
            file: file.clone(),
            samples: samples.clone(),
        };
        if let Ok(json) = serde_json::to_string(&line) {
            out.push_str(&json);
            out.push('\n');
        }
    }
    let _ = store::write_private(path, &out);
}

// ── KPIs ────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Latency {
    pub median_s: i64,
    pub p95_s: i64,
    pub max_s: i64,
}

/// The whole period, or one day of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Period {
    pub checks: usize,
    /// Checks without a measured fault.
    pub fault_free: usize,
    /// Checks the monitor itself did not call a success.
    pub warnings: usize,
    /// Checks with a latency and a threshold, and how many were within it.
    pub measured: usize,
    pub within: usize,
    pub errors: i64,
    /// Seconds covered by the period, and those without a check.
    pub observed_s: i64,
    pub silent_s: i64,
}

impl Period {
    pub fn fault_free_pct(&self) -> Option<f64> {
        percent(self.fault_free as i64, self.checks as i64)
    }
    pub fn within_pct(&self) -> Option<f64> {
        percent(self.within as i64, self.measured as i64)
    }
    pub fn coverage_pct(&self) -> Option<f64> {
        percent(self.observed_s - self.silent_s, self.observed_s)
    }
}

fn percent(part: i64, whole: i64) -> Option<f64> {
    (whole > 0).then(|| part as f64 * 100.0 / whole as f64)
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubscriptionStats {
    pub name: String,
    pub latency: Latency,
    pub within_pct: Option<f64>,
    pub daily: BTreeMap<NaiveDate, Latency>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableStats {
    pub name: String,
    pub checks_behind: usize,
    /// Longest run of consecutive checks with a difference.
    pub longest_s: i64,
    pub max_rows: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub first: DateTime<Utc>,
    pub last: DateTime<Utc>,
    pub total: Period,
    /// Days in UTC, oldest first, including days without any check.
    pub days: Vec<(NaiveDate, Period)>,
    pub subscriptions: Vec<SubscriptionStats>,
    /// Checks showing each problem, most frequent first. One check can show
    /// several.
    pub problems: Vec<(String, usize)>,
    /// Most often behind first.
    pub tables: Vec<TableStats>,
}

/// KPIs of `samples` (oldest first) up to `now`. A stretch longer than
/// `gap_s` without a check counts as the monitor being silent. `None` without
/// any check.
pub fn summarize(samples: &[Sample], now: DateTime<Utc>, gap_s: i64) -> Option<Report> {
    let first = DateTime::from_timestamp(samples.first()?.at, 0)?;
    let last = DateTime::from_timestamp(samples.last()?.at, 0)?;
    let end = now.timestamp().max(last.timestamp());

    let mut days: BTreeMap<NaiveDate, Period> = BTreeMap::new();
    for (date, from, to) in by_day(first.timestamp(), end) {
        days.entry(date).or_default().observed_s = to - from;
    }
    let times = samples.iter().map(|s| s.at).chain(std::iter::once(end));
    for (a, b) in samples.iter().map(|s| s.at).zip(times.skip(1)) {
        if b - a > gap_s {
            for (date, from, to) in by_day(a, b) {
                days.entry(date).or_default().silent_s += to - from;
            }
        }
    }

    type PerSub = (Vec<i64>, usize, usize, BTreeMap<NaiveDate, Vec<i64>>);
    let mut subs: BTreeMap<&str, PerSub> = BTreeMap::new();
    // name → (checks, longest run, most rows, start of the current run)
    let mut tables: HashMap<&str, (usize, i64, i64, i64)> = HashMap::new();
    let mut previous: Option<&Sample> = None;
    let mut problems: BTreeMap<&str, usize> = BTreeMap::new();

    for s in samples {
        let date = DateTime::from_timestamp(s.at, 0)?.date_naive();
        let day = days.entry(date).or_default();
        day.checks += 1;
        day.fault_free += usize::from(!s.has_fault());
        day.warnings += usize::from(s.has_warning());
        day.errors += s.errors;
        for p in &s.problems {
            *problems.entry(p).or_default() += 1;
        }

        let mut measured = false;
        let mut within = true;
        for sub in &s.subscriptions {
            let Some(latency) = sub.latency_s else {
                continue;
            };
            let entry = subs.entry(&sub.name).or_default();
            entry.0.push(latency);
            entry.3.entry(date).or_default().push(latency);
            if let Some(threshold) = sub.threshold_s {
                measured = true;
                within &= latency <= threshold;
                entry.1 += 1;
                entry.2 += usize::from(latency <= threshold);
            }
        }
        day.measured += usize::from(measured);
        day.within += usize::from(measured && within);

        for (name, rows) in &s.behind {
            // The run goes on only if the previous check, not too long ago,
            // also had this table behind.
            let continues = previous
                .is_some_and(|p| s.at - p.at <= gap_s && p.behind.iter().any(|(n, _)| n == name));
            let t = tables.entry(name).or_insert((0, 0, 0, s.at));
            if !continues {
                t.3 = s.at;
            }
            t.0 += 1;
            t.1 = t.1.max(s.at - t.3);
            t.2 = t.2.max(rows.abs());
        }
        previous = Some(s);
    }

    let mut total = Period::default();
    for d in days.values() {
        total.checks += d.checks;
        total.fault_free += d.fault_free;
        total.warnings += d.warnings;
        total.measured += d.measured;
        total.within += d.within;
        total.errors += d.errors;
        total.observed_s += d.observed_s;
        total.silent_s += d.silent_s;
    }

    let subscriptions = subs
        .into_iter()
        .map(
            |(name, (mut all, measured, within, daily))| SubscriptionStats {
                name: name.to_string(),
                latency: latency_of(&mut all),
                within_pct: percent(within as i64, measured as i64),
                daily: daily
                    .into_iter()
                    .map(|(d, mut v)| (d, latency_of(&mut v)))
                    .collect(),
            },
        )
        .collect();

    let mut tables: Vec<TableStats> = tables
        .into_iter()
        .map(
            |(name, (checks_behind, longest_s, max_rows, _))| TableStats {
                name: name.to_string(),
                checks_behind,
                longest_s,
                max_rows,
            },
        )
        .collect();
    tables.sort_by(|a, b| {
        b.checks_behind
            .cmp(&a.checks_behind)
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut problems: Vec<(String, usize)> = problems
        .into_iter()
        .map(|(name, n)| (name.to_string(), n))
        .collect();
    problems.sort_by_key(|(_, n)| std::cmp::Reverse(*n));

    Some(Report {
        first,
        last,
        total,
        days: days.into_iter().collect(),
        subscriptions,
        problems,
        tables,
    })
}

/// The stretch `from..to` (Unix seconds) cut at UTC midnights.
fn by_day(from: i64, to: i64) -> Vec<(NaiveDate, i64, i64)> {
    let mut parts = Vec::new();
    let mut start = from;
    while start < to {
        let Some(at) = DateTime::from_timestamp(start, 0) else {
            break;
        };
        let end = ((start.div_euclid(86_400) + 1) * 86_400).min(to);
        parts.push((at.date_naive(), start, end));
        start = end;
    }
    parts
}

/// Nearest-rank percentiles.
fn latency_of(values: &mut [i64]) -> Latency {
    values.sort_unstable();
    let rank = |p: usize| {
        let i = (values.len() * p).div_ceil(100).max(1) - 1;
        values.get(i).copied().unwrap_or(0)
    };
    Latency {
        median_s: rank(50),
        p95_s: rank(95),
        max_s: rank(100),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-01T00:00:00Z
    const DAY: i64 = 1_796_083_200;

    fn sample(at: i64, latency: i64, behind: &[(&str, i64)]) -> Sample {
        Sample {
            at,
            problems: if latency <= 30 {
                Vec::new()
            } else {
                vec!["Latency over threshold".into()]
            },
            errors: 0,
            subscriptions: vec![SampleSubscription {
                name: "p → db".into(),
                latency_s: Some(latency),
                threshold_s: Some(30),
            }],
            behind: behind.iter().map(|(n, r)| (n.to_string(), *r)).collect(),
        }
    }

    fn at(ts: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(ts, 0).unwrap()
    }

    #[test]
    fn latency_and_health_over_the_period() {
        let samples: Vec<Sample> = (0..100).map(|i| sample(DAY + i * 60, i + 1, &[])).collect();
        let r = summarize(&samples, at(DAY + 99 * 60), 900).unwrap();
        assert_eq!(
            r.subscriptions[0].latency,
            Latency {
                median_s: 50,
                p95_s: 95,
                max_s: 100
            }
        );
        assert_eq!(r.total.fault_free_pct(), Some(30.0));
        assert_eq!(r.total.within_pct(), Some(30.0));
        assert_eq!(r.total.coverage_pct(), Some(100.0));
    }

    #[test]
    fn a_monitor_warning_is_not_a_fault() {
        let mut warned = sample(DAY, 1, &[]);
        warned.problems = vec![format!("{STATUS_PROBLEM}SucceededWithIssues")];
        let r = summarize(&[warned], at(DAY), 900).unwrap();
        assert_eq!((r.total.fault_free, r.total.warnings), (1, 1));
    }

    #[test]
    fn a_cache_written_with_the_healthy_flag_still_loads() {
        let old = r#"{"at":1,"healthy":false,"errors":0,"subscriptions":[],"behind":[],
            "problems":["Monitor status: x"]}"#;
        let s: Sample = serde_json::from_str(old).unwrap();
        assert!(s.has_warning() && !s.has_fault());
    }

    #[test]
    fn a_silent_monitor_is_counted_on_each_day_it_spans() {
        // One check an hour before midnight, the next an hour after.
        let samples = [sample(DAY - 3600, 1, &[]), sample(DAY + 3600, 1, &[])];
        let r = summarize(&samples, at(DAY + 3600), 900).unwrap();
        assert_eq!(r.days.len(), 2);
        assert_eq!(r.days[0].1.silent_s, 3600);
        assert_eq!(r.days[1].1.silent_s, 3600);
        assert_eq!(r.total.coverage_pct(), Some(0.0));
    }

    #[test]
    fn silence_up_to_now_counts() {
        let r = summarize(&[sample(DAY, 1, &[])], at(DAY + 7200), 900).unwrap();
        assert_eq!(r.total.silent_s, 7200);
    }

    #[test]
    fn a_table_run_ends_when_it_catches_up() {
        let t: &[(&str, i64)] = &[("t", -4)];
        let samples = [
            sample(DAY, 1, t),
            sample(DAY + 60, 1, t),
            sample(DAY + 120, 1, t),
            sample(DAY + 180, 1, &[]),
            sample(DAY + 240, 1, t),
        ];
        let r = summarize(&samples, at(DAY + 240), 900).unwrap();
        assert_eq!(
            r.tables,
            vec![TableStats {
                name: "t".into(),
                checks_behind: 4,
                longest_s: 120,
                max_rows: 4
            }]
        );
    }

    #[test]
    fn listing_keeps_data_files_and_their_time() {
        let files = data_files(
            r#"{"paths":[
                {"name":"lh/Tables/t/_delta_log","isDirectory":"true",
                 "lastModified":"Mon, 23 Nov 2026 07:23:18 GMT"},
                {"name":"lh/Tables/t/part-0.snappy.parquet",
                 "lastModified":"Mon, 23 Nov 2026 07:23:18 GMT"}
            ]}"#,
        );
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "part-0.snappy.parquet");
    }

    #[test]
    fn no_check_gives_no_report() {
        assert!(summarize(&[], at(DAY), 900).is_none());
    }
}
