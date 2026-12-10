//! How to use AIS Monitor from Claude or Codex: adds it to the clients on this
//! computer, and takes it out again.
//!
//! The server is this executable started as `ais-monitor mcp`. desktop-kit
//! works out the command from where the app runs, so the snippets are right
//! wherever it was installed. The kit's own connect window needs a newer Dioxus
//! than this app runs, so this one is drawn here over the kit's installer.

use std::collections::HashMap;

use desktop_kit::mcp::clients::{self, Client, State};
use desktop_kit::mcp::Connect;
use dioxus::prelude::*;

const ID: &str = "ais-monitor";

/// The MCP button, and the window it opens.
#[component]
pub fn McpButton(class: String) -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        button {
            class: "{class}",
            title: "Use AIS Monitor from Claude Desktop, Claude Code or Codex",
            onclick: move |_| open.set(true),
            "MCP"
        }
        if open() {
            McpDialog { on_close: move |_| open.set(false) }
        }
    }
}

#[component]
fn McpDialog(on_close: EventHandler<()>) -> Element {
    let command = use_signal(|| Connect::new(ID).command);
    let mut states = use_signal(|| None::<Vec<(Client, State)>>);
    let mut busy = use_signal(|| None::<Client>);
    let mut failed = use_signal(HashMap::<Client, String>::new);
    let mut changed = use_signal(|| false);

    use_future(move || async move {
        let c = command.peek().clone();
        states.set(Some(clients::states(ID, &c).await));
    });

    let act = move |client: Client, install: bool| {
        spawn(async move {
            busy.set(Some(client));
            failed.write().remove(&client);
            let c = command.peek().clone();
            let done = if install {
                clients::install(client, ID, &c).await
            } else {
                clients::uninstall(client, ID).await
            };
            match done {
                Ok(()) => changed.set(true),
                Err(why) => {
                    failed.write().insert(client, why);
                }
            }
            states.set(Some(clients::states(ID, &c).await));
            busy.set(None);
        });
    };

    rsx! {
        div { class: "mcp-backdrop", onclick: move |_| on_close.call(()) }
        div { class: "mcp-dialog",
            div { class: "mcp-dialog-header",
                div {
                    h3 { "Use AIS Monitor from Claude or Codex" }
                    p { class: "mcp-hint",
                        "Ask Claude about your Logic Apps in chat: which chain a workflow belongs to, why its \
                         last runs failed, what is sitting in a dead-letter queue, which settings drifted. It \
                         reads only: it never starts or stops an app, triggers a workflow, touches a message \
                         or changes a setting."
                    }
                }
                button { class: "btn btn-small", title: "Close", onclick: move |_| on_close.call(()), "✕" }
            }
            div { class: "mcp-dialog-body",
                match states() {
                    None => rsx! { p { class: "mcp-hint", "Looking at what is on this computer…" } },
                    Some(list) => rsx! {
                        for (client, state) in list {
                            ClientRow {
                                client,
                                state,
                                busy: busy() == Some(client),
                                locked: busy().is_some(),
                                error: failed.read().get(&client).cloned(),
                                on_install: move |_| act(client, true),
                                on_uninstall: move |_| act(client, false),
                            }
                        }
                    },
                }
                if changed() {
                    p { class: "mcp-hint mcp-note",
                        "Done. Quit Claude and open it again, or start a new Claude Code or Codex session, \
                         for AIS Monitor to appear."
                    }
                }
                p { class: "mcp-label", "Try it" }
                p { class: "mcp-hint",
                    "Sign in with az login as usual, then ask: “Which workflows of my dev Logic App failed \
                     today, and why?” Claude works on the connections saved here."
                }
                p { class: "mcp-hint mcp-note",
                    "Claude reads Azure as your signed-in az account, and what it reads goes to the AI model \
                     you use with it. Claude in the browser (claude.ai) can’t use this: it only connects to \
                     servers on the internet, and AIS Monitor runs on your computer."
                }
            }
        }
    }
}

/// One client: what it has of AIS Monitor, and the button that changes it.
#[component]
fn ClientRow(
    client: Client,
    state: State,
    busy: bool,
    locked: bool,
    error: Option<String>,
    on_install: EventHandler<()>,
    on_uninstall: EventHandler<()>,
) -> Element {
    let status = match &state {
        State::Missing => "Not on this computer".to_string(),
        State::Absent => "Not added yet".to_string(),
        State::Installed => "Added ✓".to_string(),
        State::Elsewhere(path) => format!("Added, but it starts another copy: {path}"),
        State::Unreadable(why) => format!("Could not be read: {why}"),
    };
    rsx! {
        div { class: "mcp-client",
            div { class: "mcp-client-info",
                p { class: "mcp-label", "{client.name()}" span { class: "mcp-hint", " · {client.about()}" } }
                p { class: "mcp-hint", "{status}" }
                if let Some(why) = error {
                    p { class: "mcp-hint mcp-error", "{why}" }
                }
            }
            div { class: "mcp-client-actions",
                if state.installable() {
                    button {
                        class: "btn btn-small",
                        disabled: locked,
                        onclick: move |_| on_install.call(()),
                        if busy { "…" } else if state.added() { "Update" } else { "Add" }
                    }
                }
                if state.added() {
                    button {
                        class: "btn btn-small",
                        disabled: locked,
                        onclick: move |_| on_uninstall.call(()),
                        "Remove"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_snippets_start_this_app_as_an_mcp_server() {
        let c = Connect::at(
            "ais-monitor",
            "/Applications/AIS Monitor.app/Contents/MacOS/ais-monitor",
        );
        assert!(c.desktop.contains("\"mcp\""));
        assert_eq!(
            c.code,
            "claude mcp add ais-monitor --scope user -- \"/Applications/AIS Monitor.app/Contents/MacOS/ais-monitor\" mcp"
        );
    }
}
