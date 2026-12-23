//! SQL Server transactional replication health, as a replication monitor
//! records it in a Fabric Lakehouse (by default the table
//! `health_replication_db`). The row format is documented in
//! `docs/replication-contract.md`, so any monitor that writes it is read here,
//! whatever database it replicates.
//!
//! The table is read straight from its OneLake files, never through the
//! Lakehouse's SQL endpoint: some customers allow file access to their data
//! but no SQL. Every check the monitor runs is one Delta commit adding one
//! parquet file with one row, so the latest health is the row in the file the
//! newest commit added. No Delta library is needed for that, only the commit
//! JSON and a parquet row reader.

use crate::services::azure;
use serde_json::Value;

pub(crate) const ONELAKE: &str = "https://onelake.dfs.fabric.microsoft.com";
/// The table read when the profile names none.
pub const DEFAULT_TABLE: &str = "health_replication_db";
pub(crate) const DFS_VERSION: &str = "2023-11-03";
/// Commits looked at, newest first, before giving up on finding one that
/// added a file. Maintenance commits (optimize, vacuum) add none.
const COMMITS_TO_SCAN: usize = 10;
/// Deliveries from the distribution history worth showing.
const RECENT_DELIVERIES: usize = 5;

/// The table a profile's setting names, or [`DEFAULT_TABLE`] when it is empty.
/// A Lakehouse table name is letters, digits and underscores; anything else
/// is not one, and is ignored rather than put into a OneLake path.
pub fn table_name(setting: &str) -> &str {
    let s = setting.trim();
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        s
    } else {
        DEFAULT_TABLE
    }
}

/// Where the monitor writes: a Fabric workspace and a Lakehouse in it.
#[derive(Clone, Debug, PartialEq)]
pub struct LakehouseRef {
    pub workspace: String,
    pub lakehouse: String,
}

/// Read a profile's setting: the Lakehouse URL copied from the Fabric portal
/// (`…/groups/<workspace>/lakehouses/<lakehouse>…`) or `<workspace>/<lakehouse>`.
/// `None` when it is empty or names no pair of ids.
pub fn parse_lakehouse_ref(setting: &str) -> Option<LakehouseRef> {
    let s = setting.trim();
    if s.is_empty() {
        return None;
    }
    let path = s.split(['?', '#']).next().unwrap_or("");
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let after = |key: &str| {
        parts
            .iter()
            .position(|p| p.eq_ignore_ascii_case(key))
            .and_then(|i| parts.get(i + 1))
            .map(|v| v.to_string())
    };
    let (workspace, lakehouse) = match (after("groups"), after("lakehouses")) {
        (Some(w), Some(l)) => (w, l),
        _ if parts.len() == 2 => (parts[0].to_string(), parts[1].to_string()),
        _ => return None,
    };
    (is_guid(&workspace) && is_guid(&lakehouse)).then_some(LakehouseRef {
        workspace,
        lakehouse,
    })
}

fn is_guid(s: &str) -> bool {
    let groups: Vec<&str> = s.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.chars().all(|c| c.is_ascii_hexdigit()))
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct SubscriptionStatus {
    pub publication: String,
    pub subscriber_db: String,
    pub status_text: String,
    /// Seconds between the publisher and this subscriber.
    pub latency_s: Option<i64>,
    pub latency_threshold_s: Option<i64>,
    pub last_sync: String,
}

impl SubscriptionStatus {
    pub fn over_threshold(&self) -> bool {
        matches!((self.latency_s, self.latency_threshold_s), (Some(l), Some(t)) if l > t)
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct PublicationStatus {
    pub publication: String,
    pub publisher_db: String,
    pub status_text: String,
    pub last_sync: String,
    pub warning: i64,
}

/// A replicated table whose row count differs from its source.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ArticleDiff {
    pub name: String,
    pub rows_diff: i64,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Delivery {
    pub at: String,
    pub text: String,
}

/// One check of the replication, as the monitor recorded it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ReplicationHealth {
    /// When the monitor ran this check (RFC 3339).
    pub checked_at: String,
    pub overall_status: String,
    pub has_failures: bool,
    pub subscriptions: Vec<SubscriptionStatus>,
    pub publications: Vec<PublicationStatus>,
    pub articles_behind: Vec<ArticleDiff>,
    pub failed_articles: Vec<String>,
    pub distribution_errors: i64,
    pub recent_deliveries: Vec<Delivery>,
}

impl ReplicationHealth {
    /// Whether the check found nothing wrong. Says nothing about its age.
    pub fn is_healthy(&self) -> bool {
        self.overall_status.eq_ignore_ascii_case("success")
            && !self.has_failures
            && !self.subscriptions.iter().any(|s| s.over_threshold())
            && self.failed_articles.is_empty()
            && self.distribution_errors == 0
    }

    /// Seconds since the check, or `None` when its time can't be read.
    pub fn age_secs(&self, now: chrono::DateTime<chrono::Utc>) -> Option<i64> {
        chrono::DateTime::parse_from_rfc3339(&self.checked_at)
            .ok()
            .map(|t| (now - t.with_timezone(&chrono::Utc)).num_seconds())
    }
}

/// Turn the row (as JSON) into the health it describes. Lenient on purpose:
/// a field the monitor stops writing shows as empty rather than failing the
/// whole view.
pub fn parse_health(row: &Value) -> ReplicationHealth {
    let ops = &row["operations"];
    let data = |op: &str| -> Vec<Value> { ops[op]["data"].as_array().cloned().unwrap_or_default() };

    let subscriptions = data("subscription_status")
        .iter()
        .map(|s| SubscriptionStatus {
            publication: text(&s["publication"]),
            subscriber_db: text(&s["subscriber_db"]),
            status_text: text(&s["status_text"]),
            latency_s: int(&s["latency"]),
            latency_threshold_s: int(&s["latencythreshold"]),
            last_sync: text(&s["last_distsync"]),
        })
        .collect();

    let publications = data("publication_status")
        .iter()
        .map(|p| PublicationStatus {
            publication: text(&p["publication"]),
            publisher_db: text(&p["publisher_db"]),
            status_text: text(&p["status_text"]),
            last_sync: text(&p["last_distsync"]),
            warning: int(&p["warning"]).unwrap_or(0),
        })
        .collect();

    let mut articles_behind: Vec<ArticleDiff> = data("article_comparison")
        .iter()
        .map(|a| ArticleDiff {
            name: first_text(a, &["Article_Name", "article_name", "article", "name"]),
            rows_diff: ["RowsDiff", "rows_diff", "RowDiff"]
                .iter()
                .find_map(|k| int(&a[*k]))
                .unwrap_or(0),
        })
        .filter(|a| a.rows_diff != 0)
        .collect();
    articles_behind.sort_by_key(|a| std::cmp::Reverse(a.rows_diff.abs()));

    let failed_articles = data("failure_sync_articles")
        .iter()
        .map(|a| {
            let named = first_text(a, &["Article_Name", "article_name", "article", "name"]);
            if named.is_empty() {
                a.to_string()
            } else {
                named
            }
        })
        .collect();

    let mut deliveries: Vec<Delivery> = data("distribution_history")
        .iter()
        .map(|d| Delivery {
            at: text(&d["CommandDate"]),
            text: summarize_delivery(&text(&d["MessageText"])),
        })
        .collect();
    deliveries.sort_by(|a, b| b.at.cmp(&a.at));
    deliveries.truncate(RECENT_DELIVERIES);

    ReplicationHealth {
        checked_at: text(&row["timestamp"]),
        overall_status: text(&row["overall_status"]),
        has_failures: row["has_failures"].as_bool().unwrap_or(false),
        subscriptions,
        publications,
        articles_behind,
        failed_articles,
        distribution_errors: int(&ops["distribution_history"]["error_count"]).unwrap_or(0),
        recent_deliveries: deliveries,
    }
}

/// Distribution agents log periodic performance reports as an XML `<stats>`
/// element. Keep its throughput, which is what tells a slow agent apart, and
/// leave plain messages as they are.
fn summarize_delivery(message: &str) -> String {
    if !message.trim_start().starts_with("<stats") {
        return message.to_string();
    }
    let since = message.split("<sincelaststats").nth(1).unwrap_or(message);
    let attr = |name: &str| {
        since
            .split(&format!("{name}=\""))
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .and_then(|v| v.parse::<f64>().ok())
    };
    match (attr("cmds"), attr("cmdspersec"), attr("elapsedtime")) {
        (Some(cmds), Some(rate), Some(secs)) => {
            format!("Agent report: {cmds:.0} commands in {secs:.0} s ({rate:.0}/s)")
        }
        _ => "Agent performance report".to_string(),
    }
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn first_text(v: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|k| text(&v[*k]))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn int(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_f64().map(|f| f as i64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// A Lakehouse holding the replication monitor's table, found by
/// [`discover_monitors`].
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorCandidate {
    pub workspace_id: String,
    pub workspace_name: String,
    pub lakehouse_id: String,
    pub lakehouse_name: String,
}

impl MonitorCandidate {
    /// The profile setting that points at this Lakehouse.
    pub fn setting(&self) -> String {
        format!("{}/{}", self.workspace_id, self.lakehouse_id)
    }
}

const FABRIC_API: &str = "https://api.fabric.microsoft.com/v1";

/// Every Lakehouse the signed-in account can see that holds `table`, so
/// nobody has to go and copy ids out of the Fabric portal. Workspaces whose
/// Lakehouses can't be listed are skipped.
pub async fn discover_monitors(table: &str) -> Result<Vec<MonitorCandidate>, String> {
    let fabric_token =
        tokio::task::spawn_blocking(|| access_token("https://api.fabric.microsoft.com"))
            .await
            .map_err(|e| e.to_string())??;
    let storage = tokio::task::spawn_blocking(storage_token)
        .await
        .map_err(|e| e.to_string())??;
    let client = reqwest::Client::new();

    let workspaces =
        fabric_list(&client, &fabric_token, &format!("{FABRIC_API}/workspaces")).await?;
    let mut lookups = tokio::task::JoinSet::new();
    for ws in workspaces {
        let (client, fabric_token, storage, table) = (
            client.clone(),
            fabric_token.clone(),
            storage.clone(),
            table.to_string(),
        );
        lookups.spawn(async move {
            let ws_id = text(&ws["id"]);
            let ws_name = text(&ws["displayName"]);
            let url = format!("{FABRIC_API}/workspaces/{ws_id}/lakehouses");
            let lakehouses = fabric_list(&client, &fabric_token, &url)
                .await
                .unwrap_or_default();
            let mut found = Vec::new();
            for lh in lakehouses {
                let lh_id = text(&lh["id"]);
                if has_monitor_table(&client, &storage, &ws_id, &lh_id, &table).await {
                    found.push(MonitorCandidate {
                        workspace_id: ws_id.clone(),
                        workspace_name: ws_name.clone(),
                        lakehouse_id: lh_id,
                        lakehouse_name: text(&lh["displayName"]),
                    });
                }
            }
            found
        });
    }
    let mut all = Vec::new();
    while let Some(found) = lookups.join_next().await {
        all.extend(found.unwrap_or_default());
    }
    all.sort_by(|a, b| a.workspace_name.cmp(&b.workspace_name));
    Ok(all)
}

/// All items of a Fabric list endpoint, following `continuationUri`.
async fn fabric_list(
    client: &reqwest::Client,
    token: &str,
    first: &str,
) -> Result<Vec<Value>, String> {
    let mut items = Vec::new();
    let mut next = Some(first.to_string());
    while let Some(url) = next {
        let resp = client
            .get(&url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| format!("Fabric: {e}"))?;
        let status = resp.status();
        let body = resp.text().await.map_err(|e| format!("Fabric: {e}"))?;
        if !status.is_success() {
            return Err(format!(
                "Fabric {status}: {}",
                body.chars().take(300).collect::<String>()
            ));
        }
        let json: Value = serde_json::from_str(&body).map_err(|e| format!("Fabric: {e}"))?;
        items.extend(json["value"].as_array().cloned().unwrap_or_default());
        next = json["continuationUri"]
            .as_str()
            .filter(|u| !u.is_empty())
            .map(String::from);
    }
    Ok(items)
}

async fn has_monitor_table(
    client: &reqwest::Client,
    token: &str,
    workspace: &str,
    lakehouse: &str,
    table: &str,
) -> bool {
    let dir = format!("{lakehouse}/Tables/{table}/_delta_log");
    client
        .get(format!("{ONELAKE}/{workspace}"))
        .bearer_auth(token)
        .header("x-ms-version", DFS_VERSION)
        .query(&[
            ("resource", "filesystem"),
            ("recursive", "false"),
            ("directory", dir.as_str()),
            ("maxResults", "1"),
        ])
        .send()
        .await
        .is_ok_and(|r| r.status().is_success())
}

/// The environment a name points at, from its words: `rg-app-prd-01`
/// → prd, `Monitoring - STG` → stg. `None` when it names none.
pub fn environment_of(name: &str) -> Option<&'static str> {
    name.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .find_map(|word| match word {
            "prd" | "prod" | "production" => Some("prd"),
            "stg" | "staging" | "uat" | "rec" | "preprod" => Some("stg"),
            "dev" | "development" => Some("dev"),
            "tst" | "test" | "qa" => Some("tst"),
            _ => None,
        })
}

/// The candidate that matches the profile's environment, if one does. A
/// workspace naming no environment counts as production, the usual naming
/// (`Monitoring` next to `Monitoring - DEV`).
pub fn suggest_monitor(candidates: &[MonitorCandidate], profile_rg: &str) -> Option<usize> {
    let wanted = environment_of(profile_rg)?;
    let env = |c: &MonitorCandidate| {
        environment_of(&c.workspace_name).or(environment_of(&c.lakehouse_name))
    };
    candidates
        .iter()
        .position(|c| env(c) == Some(wanted))
        .or_else(|| {
            (wanted == "prd")
                .then(|| candidates.iter().position(|c| env(c).is_none()))
                .flatten()
        })
}

/// The latest check and the Delta version it was read at, so a later
/// [`poll_after`] only has to look at what came after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Latest {
    pub health: ReplicationHealth,
    /// Newest commit seen when this was read.
    pub version: u64,
}

/// What a [`poll_after`] found.
#[derive(Clone, Debug, PartialEq)]
pub enum Poll {
    /// No new check since the version given: the newest commit is this one
    /// (the same, or maintenance commits that added no check).
    Unchanged(u64),
    New(Latest),
}

/// Commits probed one by one after a known version before falling back to
/// listing the whole log. A monitor writing every minute adds about one per
/// refresh, so a full listing is only needed after a long gap.
const MAX_PROBE: u64 = 20;

/// The latest check recorded in the Lakehouse's `table`. Lists the whole
/// Delta log: for the first read, and when [`poll_after`] fell too far behind.
pub async fn fetch_latest(lh: &LakehouseRef, table: &str) -> Result<Latest, String> {
    let (client, token) = onelake_client().await?;
    let log_dir = log_dir(lh, table);

    let names = list_commits(&client, &token, &lh.workspace, &log_dir, table).await?;
    let mut versions: Vec<u64> = names.iter().filter_map(|n| commit_version(n)).collect();
    if versions.is_empty() {
        return Err(format!(
            "No Delta commits found for {table} in this Lakehouse. Is the replication \
             monitor writing to it?"
        ));
    }
    versions.sort_unstable_by(|a, b| b.cmp(a));
    let newest = versions[0];

    for &v in versions.iter().take(COMMITS_TO_SCAN) {
        let body = get(&client, &token, &commit_url(lh, &log_dir, v), table).await?;
        if let Some(path) = added_file(&String::from_utf8_lossy(&body)) {
            let health = read_check(&client, &token, lh, table, &path).await?;
            return Ok(Latest {
                health,
                version: newest,
            });
        }
    }
    Err(format!(
        "None of the last {COMMITS_TO_SCAN} commits of {table} added a file."
    ))
}

/// The latest check if one was recorded after `version`, found by asking for
/// the next commits by name rather than listing the log: one or two small
/// requests when nothing or one check is new.
pub async fn poll_after(lh: &LakehouseRef, table: &str, version: u64) -> Result<Poll, String> {
    let (client, token) = onelake_client().await?;
    let log_dir = log_dir(lh, table);

    // Bodies of the commits after `version`, oldest first.
    let mut new_commits: Vec<(u64, bytes::Bytes)> = Vec::new();
    for v in version + 1..=version + MAX_PROBE {
        match get_if_exists(&client, &token, &commit_url(lh, &log_dir, v), table).await? {
            Some(body) => new_commits.push((v, body)),
            None => break,
        }
    }
    let Some(&(newest, _)) = new_commits.last() else {
        return Ok(Poll::Unchanged(version));
    };
    if new_commits.len() as u64 == MAX_PROBE {
        // Far behind (the tab was left without refreshing for a long time):
        // the listing finds the true newest commit in one go.
        return fetch_latest(lh, table).await.map(Poll::New);
    }
    for (_, body) in new_commits.iter().rev() {
        if let Some(path) = added_file(&String::from_utf8_lossy(body)) {
            let health = read_check(&client, &token, lh, table, &path).await?;
            return Ok(Poll::New(Latest {
                health,
                version: newest,
            }));
        }
    }
    Ok(Poll::Unchanged(newest))
}

pub(crate) async fn onelake_client() -> Result<(reqwest::Client, String), String> {
    let token = tokio::task::spawn_blocking(storage_token)
        .await
        .map_err(|e| e.to_string())??;
    Ok((reqwest::Client::new(), token))
}

pub(crate) fn log_dir(lh: &LakehouseRef, table: &str) -> String {
    format!("{}/Tables/{table}/_delta_log", lh.lakehouse)
}

fn commit_url(lh: &LakehouseRef, log_dir: &str, version: u64) -> String {
    format!("{ONELAKE}/{}/{log_dir}/{version:020}.json", lh.workspace)
}

/// `00000000000000000123.json` → 123.
fn commit_version(name: &str) -> Option<u64> {
    name.strip_suffix(".json")?.parse().ok()
}

async fn read_check(
    client: &reqwest::Client,
    token: &str,
    lh: &LakehouseRef,
    table: &str,
    path: &str,
) -> Result<ReplicationHealth, String> {
    let url = format!(
        "{ONELAKE}/{}/{}/Tables/{table}/{path}",
        lh.workspace, lh.lakehouse
    );
    let bytes = get(client, token, &url, table).await?;
    let row = first_row_json(bytes, table)?;
    Ok(parse_health(&row))
}

pub(crate) fn storage_token() -> Result<String, String> {
    access_token("https://storage.azure.com")
}

fn access_token(resource: &str) -> Result<String, String> {
    let out = azure::az_command(&[
        "account",
        "get-access-token",
        "--resource",
        resource,
        "--query",
        "accessToken",
        "-o",
        "tsv",
    ])
    .output()
    .map_err(|e| format!("az account get-access-token: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Names of the JSON commit files in the Delta log.
async fn list_commits(
    client: &reqwest::Client,
    token: &str,
    workspace: &str,
    log_dir: &str,
    table: &str,
) -> Result<Vec<String>, String> {
    let pages = list_pages(client, token, workspace, log_dir, table).await?;
    Ok(pages.iter().flat_map(|p| commit_names(p)).collect())
}

/// The listing of one directory, one body per page.
pub(crate) async fn list_pages(
    client: &reqwest::Client,
    token: &str,
    workspace: &str,
    dir: &str,
    table: &str,
) -> Result<Vec<String>, String> {
    let mut pages = Vec::new();
    let mut continuation: Option<String> = None;
    loop {
        let mut req = client
            .get(format!("{ONELAKE}/{workspace}"))
            .bearer_auth(token)
            .header("x-ms-version", DFS_VERSION)
            .query(&[
                ("resource", "filesystem"),
                ("recursive", "false"),
                ("directory", dir),
            ]);
        if let Some(c) = &continuation {
            req = req.query(&[("continuation", c.as_str())]);
        }
        let resp = req.send().await.map_err(|e| format!("OneLake: {e}"))?;
        let status = resp.status();
        let next = resp
            .headers()
            .get("x-ms-continuation")
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.is_empty())
            .map(String::from);
        let body = resp.text().await.map_err(|e| format!("OneLake: {e}"))?;
        if !status.is_success() {
            return Err(onelake_error(status, &body, table));
        }
        pages.push(body);
        match next {
            Some(c) => continuation = Some(c),
            None => break,
        }
    }
    Ok(pages)
}

/// File names of the `<version>.json` commits in one listing page.
fn commit_names(listing: &str) -> Vec<String> {
    let json: Value = serde_json::from_str(listing).unwrap_or(Value::Null);
    json["paths"]
        .as_array()
        .map(|paths| {
            paths
                .iter()
                .filter_map(|p| p["name"].as_str())
                .filter_map(|n| n.rsplit('/').next())
                .filter(|n| {
                    n.strip_suffix(".json")
                        .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
                })
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// The data file the commit added, or `None` for a commit that added none.
fn added_file(commit: &str) -> Option<String> {
    commit
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find_map(|v| v["add"]["path"].as_str().map(String::from))
}

pub(crate) async fn get(
    client: &reqwest::Client,
    token: &str,
    url: &str,
    table: &str,
) -> Result<bytes::Bytes, String> {
    let resp = client
        .get(url)
        .bearer_auth(token)
        .header("x-ms-version", DFS_VERSION)
        .send()
        .await
        .map_err(|e| format!("OneLake: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(onelake_error(status, &body, table));
    }
    resp.bytes().await.map_err(|e| format!("OneLake: {e}"))
}

/// Like [`get`], but a file that does not exist (yet) is `None`, not an error.
async fn get_if_exists(
    client: &reqwest::Client,
    token: &str,
    url: &str,
    table: &str,
) -> Result<Option<bytes::Bytes>, String> {
    let resp = client
        .get(url)
        .bearer_auth(token)
        .header("x-ms-version", DFS_VERSION)
        .send()
        .await
        .map_err(|e| format!("OneLake: {e}"))?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(onelake_error(status, &body, table));
    }
    resp.bytes()
        .await
        .map(Some)
        .map_err(|e| format!("OneLake: {e}"))
}

pub(crate) fn onelake_error(status: reqwest::StatusCode, body: &str, table: &str) -> String {
    match status.as_u16() {
        401 | 403 => "OneLake refused access. You need at least the Viewer role on this \
                     Fabric workspace."
            .to_string(),
        404 => format!("Not found on OneLake: check the Lakehouse in the profile ({table})."),
        _ => format!(
            "OneLake {status}: {}",
            body.chars().take(300).collect::<String>()
        ),
    }
}

fn first_row_json(bytes: bytes::Bytes, table: &str) -> Result<Value, String> {
    use parquet::file::reader::{FileReader, SerializedFileReader};
    let reader = SerializedFileReader::new(bytes).map_err(|e| format!("parquet: {e}"))?;
    let mut rows = reader
        .get_row_iter(None)
        .map_err(|e| format!("parquet: {e}"))?;
    match rows.next() {
        Some(row) => Ok(row.map_err(|e| format!("parquet: {e}"))?.to_json_value()),
        None => Err(format!("The latest {table} file holds no row.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WS: &str = "11111111-2222-4333-8444-555555555555";
    const LH: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";

    #[test]
    fn commit_names_and_urls_round_trip() {
        assert_eq!(commit_version("00000000000000000123.json"), Some(123));
        assert_eq!(
            commit_version("00000000000000000123.checkpoint.parquet"),
            None
        );
        assert_eq!(commit_version("_last_checkpoint"), None);
        let lh = LakehouseRef {
            workspace: WS.into(),
            lakehouse: LH.into(),
        };
        let url = commit_url(&lh, &log_dir(&lh, DEFAULT_TABLE), 123);
        assert!(
            url.ends_with("/_delta_log/00000000000000000123.json"),
            "{url}"
        );
        let name = url.rsplit('/').next().unwrap();
        assert_eq!(commit_version(name), Some(123));
    }

    #[test]
    fn table_name_defaults_and_refuses_paths() {
        assert_eq!(table_name(""), DEFAULT_TABLE);
        assert_eq!(table_name("  "), DEFAULT_TABLE);
        assert_eq!(table_name(" repl_health_2 "), "repl_health_2");
        assert_eq!(table_name("../other"), DEFAULT_TABLE);
        assert_eq!(table_name("a/b"), DEFAULT_TABLE);
    }

    #[test]
    fn lakehouse_ref_from_portal_url_and_pair() {
        let url = format!(
            "https://app.fabric.microsoft.com/groups/{WS}/lakehouses/{LH}?experience=fabric-developer"
        );
        let want = Some(LakehouseRef {
            workspace: WS.into(),
            lakehouse: LH.into(),
        });
        assert_eq!(parse_lakehouse_ref(&url), want);
        assert_eq!(parse_lakehouse_ref(&format!(" {WS}/{LH} ")), want);
        assert_eq!(parse_lakehouse_ref(""), None);
        assert_eq!(parse_lakehouse_ref("not/ids"), None);
    }

    #[test]
    fn commit_names_keep_only_versioned_json() {
        let listing = json!({"paths": [
            {"name": "lh/Tables/t/_delta_log/00000000000000000009.json"},
            {"name": "lh/Tables/t/_delta_log/00000000000000000008.checkpoint.parquet"},
            {"name": "lh/Tables/t/_delta_log/_last_checkpoint"},
            {"name": "lh/Tables/t/_delta_log/00000000000000000010.json"}
        ]})
        .to_string();
        assert_eq!(
            commit_names(&listing),
            ["00000000000000000009.json", "00000000000000000010.json"]
        );
    }

    #[test]
    fn added_file_reads_the_add_action() {
        let commit = [
            json!({"commitInfo": {"operation": "WRITE"}}).to_string(),
            json!({"add": {"path": "part-0001.snappy.parquet", "size": 1}}).to_string(),
        ]
        .join("\n");
        assert_eq!(
            added_file(&commit).as_deref(),
            Some("part-0001.snappy.parquet")
        );
        assert_eq!(
            added_file(&json!({"remove": {"path": "x"}}).to_string()),
            None
        );
    }

    #[test]
    fn health_parses_the_monitor_row() {
        let row = json!({
            "timestamp": "2026-11-10T20:01:01.955496+00:00",
            "overall_status": "Success",
            "has_failures": false,
            "operations": {
                "subscription_status": {"data": [{
                    "publication": "ERP-PRD-Publication",
                    "subscriber_db": "erp-prd-replica",
                    "status_text": "In progress",
                    "latency": 45, "latencythreshold": 30,
                    "last_distsync": "2026-11-10 21:00:58.073000 +00:00"
                }]},
                "publication_status": {"data": [{
                    "publication": "ERP-PRD-Publication",
                    "publisher_db": "erpprd", "status_text": "In progress",
                    "last_distsync": "2026-11-10 21:00:58.073000 +00:00", "warning": 0
                }]},
                "article_comparison": {"data": [
                    {"Article_Name": "SINVOICE", "RowsDiff": 3},
                    {"Article_Name": "ITMMASTER", "RowsDiff": 0}
                ]},
                "failure_sync_articles": {"data": [{"Article_Name": "STOCK"}]},
                "distribution_history": {"error_count": 0, "data": [
                    {"CommandDate": "2026-11-10 20:00:00", "MessageText": "older"},
                    {"CommandDate": "2026-11-10 21:00:58", "MessageText": "newest"}
                ]}
            }
        });
        let h = parse_health(&row);
        assert_eq!(h.overall_status, "Success");
        assert_eq!(h.subscriptions.len(), 1);
        assert!(h.subscriptions[0].over_threshold());
        assert_eq!(h.publications[0].publisher_db, "erpprd");
        assert_eq!(
            h.articles_behind,
            [ArticleDiff {
                name: "SINVOICE".into(),
                rows_diff: 3
            }]
        );
        assert_eq!(h.failed_articles, ["STOCK"]);
        assert_eq!(h.recent_deliveries[0].text, "newest");
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-10T21:01:01.955496+00:00")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(h.age_secs(now), Some(3600));
    }

    /// Reads a real Lakehouse: `AIS_REPLICATION_LAKEHOUSE=<ws>/<lh> cargo test
    /// -p ais-monitor-core live_lakehouse -- --ignored --nocapture`.
    /// `cargo test -p ais-monitor-core live_discovery -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_discovery() {
        let found = discover_monitors(DEFAULT_TABLE).await.expect("discover");
        for c in &found {
            println!(
                "{} / {} -> {}",
                c.workspace_name,
                c.lakehouse_name,
                c.setting()
            );
        }
        println!(
            "suggested for prd: {:?}",
            suggest_monitor(&found, "rg-app-prd-01")
        );
    }

    #[tokio::test]
    #[ignore]
    async fn live_lakehouse() {
        let setting =
            std::env::var("AIS_REPLICATION_LAKEHOUSE").expect("set AIS_REPLICATION_LAKEHOUSE");
        let lh = parse_lakehouse_ref(&setting).expect("workspace/lakehouse ids");
        let h = fetch_latest(&lh, DEFAULT_TABLE)
            .await
            .expect("fetch")
            .health;
        println!("{h:#?}");
        assert!(!h.checked_at.is_empty());
    }

    fn candidate(ws: &str) -> MonitorCandidate {
        MonitorCandidate {
            workspace_id: WS.into(),
            workspace_name: ws.into(),
            lakehouse_id: LH.into(),
            lakehouse_name: "replication_monitoring".into(),
        }
    }

    #[test]
    fn environment_comes_from_name_words() {
        assert_eq!(environment_of("rg-app-prd-01"), Some("prd"));
        assert_eq!(environment_of("Monitoring - STG"), Some("stg"));
        assert_eq!(environment_of("Monitoring"), None);
        // "dev" inside a word is not an environment.
        assert_eq!(environment_of("rg-devops-tools"), None);
    }

    #[test]
    fn suggestion_follows_the_profile_environment() {
        let c = [
            candidate("Monitoring"),
            candidate("Monitoring - DEV"),
            candidate("Monitoring - STG"),
        ];
        assert_eq!(suggest_monitor(&c, "rg-app-prd-01"), Some(0));
        assert_eq!(suggest_monitor(&c, "rg-app-stg-01"), Some(2));
        assert_eq!(suggest_monitor(&c, "rg-app-dev-01"), Some(1));
        assert_eq!(suggest_monitor(&c, "rg-misc"), None);
    }

    #[test]
    fn agent_stats_become_one_line() {
        let xml = r#"<stats state="1" work="1500"><reader fetch="33"/><sincelaststats elapsedtime="300" work="10" cmds="1905" cmdspersec="184.000000"><reader fetch="0"/></sincelaststats><message>Normal events</message></stats>"#;
        assert_eq!(
            summarize_delivery(xml),
            "Agent report: 1905 commands in 300 s (184/s)"
        );
        assert_eq!(
            summarize_delivery("5 transaction(s) were delivered."),
            "5 transaction(s) were delivered."
        );
    }

    #[test]
    fn health_survives_missing_operations() {
        let h = parse_health(&json!({"timestamp": "x"}));
        assert!(h.subscriptions.is_empty() && h.failed_articles.is_empty());
        assert_eq!(h.age_secs(chrono::Utc::now()), None);
    }
}
