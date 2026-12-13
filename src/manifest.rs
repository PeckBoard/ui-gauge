//! Tests of the static `manifest.json` (embedded by `peck-plugin pack`):
//! the declared surface matches what the code serves, and every host
//! function the code calls is covered by a requested capability.

use serde_json::Value;

use crate::host::HostFn;

const MANIFEST: &str = include_str!("../manifest.json");

fn manifest() -> Value {
    serde_json::from_str(MANIFEST).expect("manifest.json is JSON")
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect()
}

/// Capability that grants each host function (the plan's "Capability →
/// imports" table; `scope` is always allowed).
fn capability_of(f: HostFn) -> Option<&'static str> {
    use HostFn::*;
    match f {
        StorePut | StoreGet | StoreList | StoreDelete | StorePutIfAbsent => Some("store"),
        CreateSession | DispatchCapture | SetSessionSystemPrompt => Some("sessions-write"),
        ListFolders => Some("projects"),
        ListModels => Some("models"),
        CallerScope => None,
    }
}

#[test]
fn identity_and_pool() {
    let m = manifest();
    assert_eq!(m["id"], "ui-gauge");
    assert_eq!(m["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(m["description"], env!("CARGO_PKG_DESCRIPTION"));
    assert_eq!(m["concurrency"], 4);
}

#[test]
fn hooks_are_the_ones_dispatched() {
    let hooks = strings(&manifest()["hooks"]);
    assert_eq!(
        hooks,
        [
            "mcp.tool.invoke",
            "timer.tick",
            "session.agent.ended",
            "session.message.before",
            "http.request.before",
            "http.request.authed",
        ]
    );
}

#[test]
fn every_host_function_is_in_the_contract_and_requested() {
    let caps = strings(&manifest()["capabilities"]);
    for f in HostFn::ALL {
        let (_, iface, _) = peckboard_plugin_sdk::host::HOST_FUNCTIONS
            .iter()
            .find(|(n, _, _)| *n == f.name())
            .unwrap_or_else(|| panic!("{} is not a contract import", f.name()));
        if let Some(cap) = capability_of(*f) {
            assert_eq!(*iface, cap, "{} lives in interface {iface}", f.name());
            assert!(caps.iter().any(|c| c == cap), "{cap} not requested");
        }
    }
    // Nothing requested beyond what the code uses, plus `user-authority`
    // (the authed page routes) and `sessions-read` (the payloads of
    // `session.agent.ended` / `session.message.before`).
    for cap in &caps {
        let used = HostFn::ALL.iter().any(|f| capability_of(*f) == Some(cap));
        assert!(
            used || cap == "user-authority" || cap == "sessions-read",
            "{cap} requested but unused"
        );
    }
}

#[test]
fn four_tools_with_schemas_all_dispatched() {
    let m = manifest();
    let tools = m["mcp_tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "ui_gauge_submit_page",
            "ui_gauge_prefs",
            "ui_gauge_reference_image",
            "ui_gauge_history",
        ]
    );
    for t in tools {
        assert!(!t["description"].as_str().unwrap().is_empty(), "{t}");
        assert_eq!(t["input_schema"]["type"], "object", "{t}");
    }
    for name in names {
        let out = crate::dispatch_hook(
            "mcp.tool.invoke",
            serde_json::json!({ "tool": name, "arguments": {} }),
        );
        assert!(
            !out.contains("does not provide tool"),
            "{name} is declared but not dispatched"
        );
    }
}

#[test]
fn routes_and_sidebar_item() {
    let m = manifest();
    let public = m["routes"]["public"].as_array().unwrap();
    assert_eq!(public.len(), 1);
    assert_eq!(public[0]["path"], crate::page::PAGE_PATH);
    let authed = m["routes"]["authed"].as_array().unwrap();
    assert_eq!(authed.len(), 9);
    for r in authed {
        assert!(
            r["path"]
                .as_str()
                .unwrap()
                .starts_with("/api/plugin-ui/ui-gauge/"),
            "{r}"
        );
    }
    let items = m["ui"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["kind"], "sidebar");
    assert_eq!(items[0]["id"], "ui-gauge");
    assert_eq!(items[0]["path"], crate::page::PAGE_PATH);
    assert!(items[0]["icon"].as_str().unwrap().starts_with("<svg"));
    // No remote origin: the page talks only to its own server.
    assert!(m["ui"].get("connect").is_none());
    assert!(m["ui"].get("popups").is_none());
}
