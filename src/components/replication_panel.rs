use crate::components::chain_detail::AzConfig;
use crate::services::replication::{self, LakehouseRef, MonitorCandidate, ReplicationHealth};
use dioxus::prelude::*;

/// A check older than this means the monitor itself stopped writing, which
/// matters as much as anything the last check says. A profile can set its
/// own, for a monitor that runs less often.
const DEFAULT_STALE_MINUTES: u32 = 15;

#[derive(Props, Clone, PartialEq)]
pub struct ReplicationPanelProps {
    pub az_config: AzConfig,
}

/// SQL Server replication health, from the Lakehouse a replication monitor
/// writes to (see `services::replication` and docs/replication-contract.md).
///
/// Nobody should have to know where that Lakehouse is: when the profile names
/// none, the tab looks through the Fabric workspaces the user can see, uses
/// the one matching the profile's environment and saves it in the profile.
/// When none matches, it lists what it found.
#[component]
pub fn ReplicationPanel(props: ReplicationPanelProps) -> Element {
    // Kept in a signal so every handler below is Copy and can call the others.
    let az: Signal<AzConfig> = use_signal(|| props.az_config.clone());
    let mut setting: Signal<String> = use_signal(|| props.az_config.replication_lakehouse.clone());
    let mut source: Signal<Option<String>> = use_signal(|| None);
    let table = replication::table_name(&props.az_config.replication_table).to_string();
    let table_sig: Signal<String> = use_signal(|| table.clone());
    let stale_after_secs = i64::from(match props.az_config.replication_stale_minutes {
        0 => DEFAULT_STALE_MINUTES,
        m => m,
    }) * 60;

    let mut health: Signal<Option<ReplicationHealth>> = use_signal(|| None);
    let mut loading: Signal<bool> = use_signal(|| false);
    let mut error: Signal<Option<String>> = use_signal(|| None);
    // A refresh pressed while the last one is still reading must not let the
    // older answer land after the newer one.
    let mut guard = crate::hooks::fetch_guard::use_fetch_guard();

    let mut candidates: Signal<Option<Vec<MonitorCandidate>>> = use_signal(|| None);
    let mut discovering: Signal<bool> = use_signal(|| false);
    let mut discover_error: Signal<Option<String>> = use_signal(|| None);
    // The list stays open when the user asked to change monitor, rather than
    // the suggestion being taken again behind their back.
    let mut picking: Signal<bool> = use_signal(|| false);

    let mut fetch = move |lh: LakehouseRef| {
        let token = guard.begin();
        loading.set(true);
        error.set(None);
        spawn(async move {
            let table = table_sig.peek().clone();
            let result = replication::fetch_latest(&lh, &table).await;
            if !guard.is_current(token) {
                return;
            }
            match result {
                Ok(h) => health.set(Some(h)),
                Err(e) => error.set(Some(e)),
            }
            loading.set(false);
        });
    };

    let mut use_monitor = move |c: MonitorCandidate| {
        let mut cfg = az.read().clone();
        cfg.replication_lakehouse = c.setting();
        crate::screens::welcome::upsert_profile(&cfg);
        setting.set(c.setting());
        source.set(Some(format!("{} · {}", c.workspace_name, c.lakehouse_name)));
        picking.set(false);
        health.set(None);
        if let Some(lh) = replication::parse_lakehouse_ref(&c.setting()) {
            fetch(lh);
        }
    };

    let mut discover = move |keep_list_open: bool| {
        picking.set(keep_list_open);
        discovering.set(true);
        discover_error.set(None);
        spawn(async move {
            let table = table_sig.peek().clone();
            let result = replication::discover_monitors(&table).await;
            discovering.set(false);
            match result {
                Ok(found) => {
                    let rg = az.read().resource_group.clone();
                    let suggested = replication::suggest_monitor(&found, &rg);
                    candidates.set(Some(found.clone()));
                    if !*picking.peek() {
                        if let Some(i) = suggested {
                            use_monitor(found[i].clone());
                        }
                    }
                }
                Err(e) => discover_error.set(Some(e)),
            }
        });
    };

    use_hook(
        move || match replication::parse_lakehouse_ref(&setting.peek()) {
            Some(lh) => fetch(lh),
            None => discover(false),
        },
    );

    let lakehouse = replication::parse_lakehouse_ref(&setting.read());
    let show_list = lakehouse.is_none() || *picking.read();
    let busy = *loading.read();
    let err = error.read().clone();
    let current = health.read().clone();
    let found = candidates.read().clone();
    let finding = *discovering.read();
    let find_err = discover_error.read().clone();
    let suggested = found
        .as_ref()
        .and_then(|f| replication::suggest_monitor(f, &az.read().resource_group));
    let profile_env = replication::environment_of(&az.read().resource_group);

    rsx! {
        div { class: "func-panel repl-panel",
            div { class: "func-header",
                h2 { "Replication" }
                if let Some(src) = source.read().clone() {
                    span { class: "repl-source", "{src}" }
                }
                if lakehouse.is_some() {
                    button {
                        class: "btn btn-small",
                        disabled: busy,
                        onclick: move |_| {
                            if let Some(lh) = replication::parse_lakehouse_ref(&setting.read()) {
                                fetch(lh);
                            }
                        },
                        if busy { "Reading…" } else { "Refresh" }
                    }
                    button {
                        class: "btn btn-small",
                        disabled: finding,
                        title: "Look for the replication monitor in your Fabric workspaces again",
                        onclick: move |_| discover(true),
                        "Change monitor"
                    }
                }
            }

            if show_list {
                div { class: "repl-picker",
                    if finding {
                        div { class: "func-loading",
                            "Looking for the replication monitor in your Fabric workspaces… (about 15 s)"
                        }
                    } else if let Some(e) = find_err {
                        div { class: "az-error", "Could not list your Fabric workspaces: {e}" }
                    } else if let Some(list) = found {
                        if list.is_empty() {
                            div { class: "func-note repl-setup",
                                "None of the Fabric workspaces you can see has a Lakehouse with the \
                                 replication monitor's table ({table}). Ask for the Viewer role on the \
                                 workspace it writes to, then try again. A profile with no replication \
                                 to watch can hide this tab in its settings."
                            }
                            button { class: "btn btn-small", onclick: move |_| discover(true), "Try again" }
                        } else {
                            div { class: "repl-picker-title",
                                if suggested.is_none() {
                                    "Which replication monitor belongs to this profile?"
                                } else {
                                    "Replication monitors found in your Fabric workspaces"
                                }
                            }
                            for (i, c) in list.into_iter().enumerate() {
                                {
                                    let is_suggested = suggested == Some(i);
                                    let in_use = c.setting() == *setting.read();
                                    let pick = c.clone();
                                    rsx! {
                                        div { class: if is_suggested { "repl-candidate suggested" } else { "repl-candidate" },
                                            div { class: "repl-candidate-name",
                                                "{c.workspace_name}"
                                                span { class: "repl-candidate-lh", " · {c.lakehouse_name}" }
                                                if is_suggested {
                                                    span { class: "repl-badge",
                                                        "matches this profile ({profile_env.unwrap_or_default()})"
                                                    }
                                                }
                                            }
                                            button {
                                                class: "btn btn-small",
                                                disabled: in_use,
                                                onclick: move |_| use_monitor(pick.clone()),
                                                if in_use { "In use" } else { "Use" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if lakehouse.is_some() {
                if let Some(e) = err {
                    div { class: "az-error", "{e}" }
                }
                if busy && current.is_none() {
                    div { class: "func-loading", "Reading the latest check from OneLake…" }
                }
                if let Some(h) = current {
                    HealthView { health: h, stale_after_secs }
                }
                div { class: "func-note",
                    "Read from the Lakehouse's OneLake files (table {table}), not its SQL \
                     endpoint. Needs the Viewer role on the Fabric workspace."
                }
            }
        }
    }
}

#[derive(Props, Clone, PartialEq)]
struct HealthViewProps {
    health: ReplicationHealth,
    stale_after_secs: i64,
}

#[component]
fn HealthView(props: HealthViewProps) -> Element {
    let h = props.health;
    let age = h.age_secs(chrono::Utc::now());
    let stale = age.is_none_or(|a| a > props.stale_after_secs);
    let worst_latency = h.subscriptions.iter().filter_map(|s| s.latency_s).max();
    let behind = h
        .subscriptions
        .iter()
        .filter(|s| s.over_threshold())
        .count();
    let ok = h.overall_status.eq_ignore_ascii_case("success")
        && !h.has_failures
        && behind == 0
        && h.failed_articles.is_empty()
        && h.distribution_errors == 0;
    let status_class = if stale || !ok {
        "repl-card bad"
    } else {
        "repl-card good"
    };
    let status_label = if stale {
        "Monitor silent".to_string()
    } else if ok {
        "Healthy".to_string()
    } else {
        format!("Attention · {}", h.overall_status)
    };

    rsx! {
        div { class: "repl-cards",
            div { class: "{status_class}",
                div { class: "repl-card-label", "Status" }
                div { class: "repl-card-value", "{status_label}" }
            }
            div { class: if stale { "repl-card bad" } else { "repl-card" },
                div { class: "repl-card-label", "Last check" }
                div { class: "repl-card-value", { format_age(age) } }
                div { class: "repl-card-sub", "{h.checked_at}" }
            }
            div { class: if behind > 0 { "repl-card bad" } else { "repl-card" },
                div { class: "repl-card-label", "Worst latency" }
                div { class: "repl-card-value",
                    match worst_latency {
                        Some(l) => format!("{l} s"),
                        None => "—".to_string(),
                    }
                }
                div { class: "repl-card-sub",
                    if behind > 0 { "{behind} subscription(s) over threshold" } else { "within threshold" }
                }
            }
            div { class: if h.articles_behind.is_empty() && h.failed_articles.is_empty() { "repl-card" } else { "repl-card bad" },
                div { class: "repl-card-label", "Tables" }
                div { class: "repl-card-value",
                    "{h.articles_behind.len()} behind · {h.failed_articles.len()} failed"
                }
                div { class: "repl-card-sub", "{h.distribution_errors} distribution error(s)" }
            }
        }

        if stale {
            div { class: "az-error",
                "The replication monitor has not recorded a check for {format_age(age)}. \
                 What follows is the last state it saw, not the current one."
            }
        }

        h3 { class: "repl-section", "Subscriptions" }
        table { class: "func-table",
            thead {
                tr {
                    th { "Publication" }
                    th { "Subscriber DB" }
                    th { "Status" }
                    th { class: "func-th-num", "Latency" }
                    th { "Last sync" }
                }
            }
            tbody {
                for s in &h.subscriptions {
                    tr {
                        td { "{s.publication}" }
                        td { "{s.subscriber_db}" }
                        td { "{s.status_text}" }
                        td { class: if s.over_threshold() { "func-td-num func-errors has-errors" } else { "func-td-num" },
                            match (s.latency_s, s.latency_threshold_s) {
                                (Some(l), Some(t)) => format!("{l} s / {t} s"),
                                (Some(l), None) => format!("{l} s"),
                                _ => "—".to_string(),
                            }
                        }
                        td { class: "func-error-ts", "{s.last_sync}" }
                    }
                }
            }
        }

        h3 { class: "repl-section", "Publications" }
        table { class: "func-table",
            thead {
                tr {
                    th { "Publication" }
                    th { "Publisher DB" }
                    th { "Status" }
                    th { "Last sync" }
                }
            }
            tbody {
                for p in &h.publications {
                    tr {
                        td { "{p.publication}" }
                        td { "{p.publisher_db}" }
                        td { if p.warning != 0 { "{p.status_text} · warning {p.warning}" } else { "{p.status_text}" } }
                        td { class: "func-error-ts", "{p.last_sync}" }
                    }
                }
            }
        }

        if !h.articles_behind.is_empty() || !h.failed_articles.is_empty() {
            h3 { class: "repl-section", "Tables needing attention" }
            table { class: "func-table",
                thead {
                    tr {
                        th { "Table" }
                        th { "Problem" }
                    }
                }
                tbody {
                    for a in &h.failed_articles {
                        tr {
                            td { "{a}" }
                            td { class: "func-errors has-errors", "Synchronisation failed" }
                        }
                    }
                    for a in &h.articles_behind {
                        tr {
                            td { "{a.name}" }
                            td { class: "func-errors has-errors", "{a.rows_diff} row(s) differ from the source" }
                        }
                    }
                }
            }
        }

        if !h.recent_deliveries.is_empty() {
            h3 { class: "repl-section", "Recent distribution activity" }
            div { class: "repl-deliveries",
                for d in &h.recent_deliveries {
                    div { class: "func-log-line",
                        span { class: "func-error-ts", "{d.at}" }
                        span { class: "func-log-level", "" }
                        span { class: "func-log-msg", "{d.text}" }
                    }
                }
            }
        }
    }
}

fn format_age(age: Option<i64>) -> String {
    match age {
        None => "unknown".to_string(),
        Some(s) if s < 60 => format!("{}s ago", s.max(0)),
        Some(s) if s < 3600 => format!("{}m ago", s / 60),
        Some(s) if s < 86_400 => format!("{}h ago", s / 3600),
        Some(s) => format!("{}d ago", s / 86_400),
    }
}
