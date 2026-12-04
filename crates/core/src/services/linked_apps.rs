//! Other Logic Apps whose workflows join the opened app's chains.
//!
//! A chain can cross apps: one receives over HTTP and sends to a queue another
//! reads. Discovery merges them under the opened app and records here which app
//! each borrowed workflow lives in, so per-workflow `az` calls go to that one.

use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LinkedApp {
    pub resource_group: String,
    pub name: String,
}

/// Workflow name → the linked app it lives in. The opened app's own are absent.
pub type Routes = HashMap<String, LinkedApp>;

fn root(base: Option<PathBuf>) -> PathBuf {
    std::env::var_os("AIS_MONITOR_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            base.unwrap_or_else(|| PathBuf::from("."))
                .join("ais-monitor")
        })
}

// A choice, not a cache: kept out of the folder Refresh empties.
fn selection_path(sub: &str, app: &str) -> PathBuf {
    root(dirs::config_dir())
        .join("linked-apps")
        .join(format!("{sub}_{app}.json"))
}

fn routes_path(sub: &str, app: &str) -> PathBuf {
    root(dirs::cache_dir())
        .join(format!("{sub}_{app}"))
        .join("_routes.json")
}

fn read<T: serde::de::DeserializeOwned + Default>(path: PathBuf) -> T {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn load(sub: &str, app: &str) -> Vec<LinkedApp> {
    read(selection_path(sub, app))
}

pub fn save(sub: &str, app: &str, linked: &[LinkedApp]) -> std::io::Result<()> {
    let json = serde_json::to_string(linked).map_err(std::io::Error::other)?;
    crate::services::store::write_private(&selection_path(sub, app), &json)
}

pub fn save_routes(sub: &str, app: &str, routes: &Routes) {
    if let Ok(json) = serde_json::to_string(routes) {
        crate::services::store::write_best_effort(&routes_path(sub, app), &json);
    }
}

/// The resource group and app that `workflow`, shown under `app`, lives in.
pub fn resolve(sub: &str, rg: &str, app: &str, workflow: &str) -> (String, String) {
    let routes: Routes = read(routes_path(sub, app));
    pick(&routes, rg, app, workflow)
}

fn pick(routes: &Routes, rg: &str, app: &str, workflow: &str) -> (String, String) {
    match routes.get(workflow) {
        Some(l) => (l.resource_group.clone(), l.name.clone()),
        None => (rg.to_string(), app.to_string()),
    }
}

/// The Service Bus host an app's settings point at, when they say so plainly.
pub fn service_bus_host(settings: &HashMap<String, String>) -> Option<String> {
    let find = |suffix: &str| {
        settings
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&format!("serviceBus_{suffix}")))
            .map(|(_, v)| v.as_str())
    };
    let host = find("fullyQualifiedNamespace").or_else(|| {
        // Only the host is taken from the connection string, never the key.
        find("connectionString")?
            .split(';')
            .find_map(|part| part.strip_prefix("Endpoint=sb://"))
    })?;
    let host = host.trim().trim_end_matches('/').to_ascii_lowercase();
    (!host.is_empty() && !host.starts_with('@')).then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routed_workflow_goes_to_its_app_and_others_stay() {
        let routes = Routes::from([(
            "B".to_string(),
            LinkedApp {
                resource_group: "rg2".into(),
                name: "app2".into(),
            },
        )]);
        assert_eq!(
            pick(&routes, "rg1", "app1", "B"),
            ("rg2".into(), "app2".into())
        );
        assert_eq!(
            pick(&routes, "rg1", "app1", "A"),
            ("rg1".into(), "app1".into())
        );
    }

    #[test]
    fn host_comes_from_either_setting() {
        let one = |k: &str, v: &str| HashMap::from([(k.to_string(), v.to_string())]);
        let want = Some("ns.servicebus.windows.net".to_string());
        assert_eq!(
            service_bus_host(&one(
                "serviceBus_fullyQualifiedNamespace",
                "NS.servicebus.windows.net"
            )),
            want
        );
        assert_eq!(
            service_bus_host(&one(
                "serviceBus_connectionString",
                "Endpoint=sb://ns.servicebus.windows.net/;SharedAccessKey=x"
            )),
            want
        );
        assert_eq!(
            service_bus_host(&one(
                "serviceBus_connectionString",
                "@Microsoft.KeyVault(x)"
            )),
            None
        );
    }
}
