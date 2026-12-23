use crate::components::replication_panel::{needs_sign_in, SignInButton};
use crate::services::replication::LakehouseRef;
use crate::services::replication_history::{self as history, History};
use dioxus::prelude::*;

const DAYS: i64 = 30;

#[derive(Props, Clone, PartialEq)]
pub struct HistoryViewProps {
    pub lakehouse: LakehouseRef,
    pub table: String,
    /// A longer stretch without a check counts as the monitor being silent.
    pub stale_after_secs: i64,
    pub signing: bool,
    pub on_sign_in: EventHandler<MouseEvent>,
}

/// Replication KPIs over the last 30 days. Loaded when first shown and then on
/// request only: these figures do not move by the minute.
#[component]
pub fn HistoryView(props: HistoryViewProps) -> Element {
    let lakehouse: Signal<LakehouseRef> = use_signal(|| props.lakehouse.clone());
    let table: Signal<String> = use_signal(|| props.table.clone());
    let mut history: Signal<Option<History>> = use_signal(|| None);
    let mut progress: Signal<(usize, usize)> = use_signal(|| (0, 0));
    let mut loading: Signal<bool> = use_signal(|| false);
    let mut error: Signal<Option<String>> = use_signal(|| None);
    let mut selected: Signal<usize> = use_signal(|| 0);

    let mut load = move || {
        if *loading.peek() {
            return;
        }
        loading.set(true);
        error.set(None);
        progress.set((0, 0));
        spawn(async move {
            let (lh, table) = (lakehouse.peek().clone(), table.peek().clone());
            let result = history::load(&lh, &table, DAYS, move |done, total| {
                // Not on every file: each update renders the view again.
                if done % 100 == 0 || done == total {
                    progress.set((done, total));
                }
            })
            .await;
            match result {
                Ok(h) => history.set(Some(h)),
                Err(e) => error.set(Some(e)),
            }
            loading.set(false);
        });
    };
    use_hook(load);

    let busy = *loading.read();
    let (done, total) = *progress.read();
    let err = error.read().clone();
    let stale_after_secs = props.stale_after_secs;
    // Recomputed when the data changes, not on every render.
    let report = use_memo(move || {
        history
            .read()
            .as_ref()
            .and_then(|h| history::summarize(&h.samples, chrono::Utc::now(), stale_after_secs))
    });
    let report = report.read().clone();
    let unread = history.read().as_ref().map_or(0, |h| h.unread);
    let loaded = history.read().is_some();
    let on_sign_in = props.on_sign_in;

    rsx! {
        div {
            div { class: "func-note",
                "Last {DAYS} days, by UTC day. "
                button {
                    class: "btn btn-small",
                    disabled: busy,
                    onclick: move |_| load(),
                    if busy { "Reading…" } else { "Reload" }
                }
            }
            if busy {
                div { class: "func-loading",
                    if total == 0 {
                        "Listing the monitor's checks…"
                    } else {
                        "Reading checks: {done} of {total}. The first load of a month is long; later ones only read what is new."
                    }
                }
            }
            if let Some(e) = err {
                div { class: "az-error", "{e}" }
                if needs_sign_in(&e) {
                    SignInButton { signing: props.signing, onclick: move |e| on_sign_in.call(e) }
                }
            }
            if unread > 0 {
                div { class: "az-error",
                    "{unread} check file(s) could not be read, so the figures miss them. Reload tries them again."
                }
            }
            if loaded && report.is_none() {
                div { class: "func-note", "No check recorded in the last {DAYS} days." }
            }
            if let Some(r) = report {
                {
                    let sel = (*selected.read()).min(r.subscriptions.len().saturating_sub(1));
                    let daily = r.subscriptions.get(sel).map(|s| s.daily.clone()).unwrap_or_default();
                    let since = r.first.format("%d/%m %H:%M").to_string();
                    let silent = duration(r.total.silent_s);
                    rsx! {
                        div { class: "func-note", "{r.total.checks} checks since {since} UTC." }
                        div { class: "repl-cards",
                            div { class: "repl-card",
                                div { class: "repl-card-label", "Fault-free checks" }
                                div { class: "repl-card-value", { pct(r.total.fault_free_pct()) } }
                                div { class: "repl-card-sub", "latency, tables and errors" }
                            }
                            div { class: "repl-card",
                                div { class: "repl-card-label", "Monitor warnings" }
                                div { class: "repl-card-value", "{r.total.warnings}" }
                                div { class: "repl-card-sub", "status other than success" }
                            }
                            div { class: "repl-card",
                                div { class: "repl-card-label", "Within latency threshold" }
                                div { class: "repl-card-value", { pct(r.total.within_pct()) } }
                            }
                            div { class: "repl-card",
                                div { class: "repl-card-label", "Monitor coverage" }
                                div { class: "repl-card-value", { pct(r.total.coverage_pct()) } }
                                div { class: "repl-card-sub", "{silent} without a check" }
                            }
                            div { class: "repl-card",
                                div { class: "repl-card-label", "Distribution errors" }
                                div { class: "repl-card-value", "{r.total.errors}" }
                            }
                        }

                        if !r.problems.is_empty() {
                            h3 { class: "repl-section", "What checks reported" }
                            table { class: "func-table",
                                thead {
                                    tr {
                                        th { "Problem" }
                                        th { class: "func-th-num", "Checks" }
                                    }
                                }
                                tbody {
                                    for (problem, n) in &r.problems {
                                        tr {
                                            td { "{problem}" }
                                            td { class: "func-td-num", "{n}" }
                                        }
                                    }
                                }
                            }
                        }

                        h3 { class: "repl-section", "Latency by publication" }
                        table { class: "func-table",
                            thead {
                                tr {
                                    th { "Publication → subscriber" }
                                    th { class: "func-th-num", "Median" }
                                    th { class: "func-th-num", "95th pct" }
                                    th { class: "func-th-num", "Max" }
                                    th { class: "func-th-num", "Within threshold" }
                                }
                            }
                            tbody {
                                for s in &r.subscriptions {
                                    tr {
                                        td { "{s.name}" }
                                        td { class: "func-td-num", "{s.latency.median_s} s" }
                                        td { class: "func-td-num", "{s.latency.p95_s} s" }
                                        td { class: "func-td-num", "{s.latency.max_s} s" }
                                        td { class: "func-td-num", { pct(s.within_pct) } }
                                    }
                                }
                            }
                        }

                        h3 { class: "repl-section", "By day" }
                        if r.subscriptions.len() > 1 {
                            div { class: "func-note",
                                "Latency of "
                                select {
                                    class: "select-depth",
                                    value: "{sel}",
                                    onchange: move |e: Event<FormData>| {
                                        if let Ok(i) = e.value().parse::<usize>() {
                                            selected.set(i);
                                        }
                                    },
                                    for (i, s) in r.subscriptions.iter().enumerate() {
                                        option { value: "{i}", "{s.name}" }
                                    }
                                }
                            }
                        }
                        table { class: "func-table",
                            thead {
                                tr {
                                    th { "Day" }
                                    th { class: "func-th-num", "Checks" }
                                    th { class: "func-th-num", "Coverage" }
                                    th { class: "func-th-num", "Fault-free" }
                                    th { class: "func-th-num", "Warnings" }
                                    th { class: "func-th-num", "Median" }
                                    th { class: "func-th-num", "95th pct" }
                                    th { class: "func-th-num", "Max" }
                                    th { class: "func-th-num", "Errors" }
                                }
                            }
                            tbody {
                                for (date, d) in r.days.iter().rev() {
                                    tr {
                                        td { { date.format("%d/%m").to_string() } }
                                        td { class: "func-td-num", "{d.checks}" }
                                        td { class: "func-td-num", { pct(d.coverage_pct()) } }
                                        td { class: if d.fault_free < d.checks { "func-td-num func-errors has-errors" } else { "func-td-num" },
                                            { pct(d.fault_free_pct()) }
                                        }
                                        td { class: "func-td-num", "{d.warnings}" }
                                        td { class: "func-td-num", { seconds(daily.get(date).map(|l| l.median_s)) } }
                                        td { class: "func-td-num", { seconds(daily.get(date).map(|l| l.p95_s)) } }
                                        td { class: "func-td-num", { seconds(daily.get(date).map(|l| l.max_s)) } }
                                        td { class: "func-td-num", "{d.errors}" }
                                    }
                                }
                            }
                        }

                        h3 { class: "repl-section", "Tables that differed from the source" }
                        if r.tables.is_empty() {
                            div { class: "func-note", "None." }
                        } else {
                            table { class: "func-table",
                                thead {
                                    tr {
                                        th { "Table" }
                                        th { class: "func-th-num", "Checks behind" }
                                        th { class: "func-th-num", "Longest stretch" }
                                        th { class: "func-th-num", "Most rows" }
                                    }
                                }
                                tbody {
                                    for t in &r.tables {
                                        tr {
                                            td { "{t.name}" }
                                            td { class: "func-td-num", "{t.checks_behind}" }
                                            td { class: "func-td-num", { duration(t.longest_s) } }
                                            td { class: "func-td-num", "{t.max_rows}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// One decimal, rounded down: 99.97 % must not read as 100 %.
fn pct(value: Option<f64>) -> String {
    value.map_or_else(
        || "—".to_string(),
        |v| format!("{:.1} %", (v * 10.0).floor() / 10.0),
    )
}

fn seconds(value: Option<i64>) -> String {
    value.map_or_else(|| "—".to_string(), |v| format!("{v} s"))
}

fn duration(secs: i64) -> String {
    match secs {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s => format!("{} h {:02} min", s / 3600, s % 3600 / 60),
    }
}
