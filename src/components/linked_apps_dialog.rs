//! Which other Logic Apps join this one's chains.

use crate::services::{azure, linked_apps, linked_apps::LinkedApp};
use dioxus::prelude::*;

/// The Link apps button, and the window it opens. `on_saved` fires once a new
/// choice is on disk and the chains need rebuilding.
#[component]
pub fn LinkAppsButton(
    subscription: String,
    app_name: String,
    disabled: bool,
    on_saved: EventHandler<()>,
) -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        button {
            class: "btn btn-small",
            disabled,
            title: "Follow chains into other Logic Apps of this subscription",
            onclick: move |_| open.set(true),
            "Link apps"
        }
        if open() {
            LinkAppsDialog {
                subscription: subscription.clone(),
                app_name: app_name.clone(),
                on_close: move |saved| {
                    open.set(false);
                    if saved {
                        on_saved.call(());
                    }
                },
            }
        }
    }
}

#[component]
fn LinkAppsDialog(subscription: String, app_name: String, on_close: EventHandler<bool>) -> Element {
    let mut chosen = use_signal(|| linked_apps::load(&subscription, &app_name));
    let mut error = use_signal(|| Option::<String>::None);
    let sites = use_resource({
        let subscription = subscription.clone();
        move || {
            let sub = subscription.clone();
            async move {
                tokio::task::spawn_blocking(move || azure::list_logic_app_sites(&sub))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
            }
        }
    });
    let list = match &*sites.read() {
        None => rsx! { p { class: "mcp-hint", "Loading Logic Apps…" } },
        Some(Err(e)) => rsx! { p { class: "mcp-hint", "Couldn't list Logic Apps: {e}" } },
        Some(Ok(found)) => rsx! {
            for site in found.iter().filter(|s| s.name != app_name) {
                label { key: "{site.resource_group}/{site.name}", class: "mcp-hint",
                    style: "display: block;",
                    input {
                        r#type: "checkbox",
                        checked: chosen.read().iter().any(|l| l.name == site.name),
                        onchange: {
                            let app = LinkedApp {
                                resource_group: site.resource_group.clone(),
                                name: site.name.clone(),
                            };
                            move |e: Event<FormData>| {
                                let mut list = chosen.write();
                                list.retain(|l| l.name != app.name);
                                if e.checked() {
                                    list.push(app.clone());
                                }
                            }
                        },
                    }
                    " {site.name} ({site.resource_group})"
                }
            }
        },
    };
    rsx! {
        div { class: "mcp-backdrop", onclick: move |_| on_close.call(false) }
        div { class: "mcp-dialog",
            div { class: "mcp-dialog-header",
                div {
                    h3 { "Link Logic Apps to {app_name}" }
                    p { class: "mcp-hint",
                        "Chains follow queues into the apps you tick, such as one that reads what \
                         {app_name} sends. An app on a different Service Bus namespace is left out."
                    }
                }
                button { class: "btn btn-small", title: "Close", onclick: move |_| on_close.call(false), "✕" }
            }
            div { class: "mcp-dialog-body",
                {list}
                if let Some(e) = error() {
                    p { class: "mcp-hint", "Couldn't save: {e}" }
                }
                button {
                    class: "btn btn-small btn-primary",
                    onclick: move |_| match linked_apps::save(&subscription, &app_name, &chosen.read()) {
                        Ok(()) => on_close.call(true),
                        Err(e) => error.set(Some(e.to_string())),
                    },
                    "Save and rebuild chains"
                }
            }
        }
    }
}
