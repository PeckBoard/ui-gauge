//! Peckboard ui-gauge plugin (WebAssembly component, Rust SDK).
//!
//! Steers UI-generating agents toward the user's taste with a
//! **generate → review → learn → attach** loop: the user initiates
//! generation of a marked-up HTML page in a temp agent session; every
//! generated element carries `data-uig-id` / `data-uig-label` and gets
//! individual feedback (👍/👎, comment, star) on the UI Gauge page —
//! document-review style. Feedback composes into a per-folder **UI
//! preference prompt** the user can toggle onto every chat session in that
//! folder, and starred elements' screenshots are fetchable by agents as
//! visual references (`ui_gauge_reference_image`).
//!
//! ## Plugin Interface
//!
//! A component of the world `peckboard:plugin@1.0.0`, built for
//! `wasm32-wasip2` and packed with `manifest.json` (hooks, MCP tools,
//! routes, sidebar item, capabilities) by `peck-plugin pack`:
//! - `setup` / `shutdown` — no-ops here.
//! - `handle(hook, payload)` — one hook delivery; returns a verdict.
//!
//! ## State
//!
//! The host runs up to `concurrency` (4) instances of this component at
//! once, each with its own memory. All shared state lives in the plugin's
//! store; every read→modify→write holds the store lease of
//! `gauge::try_with_store_lock`. Instance memory holds nothing but per-call
//! values and the id counter of `gauge::new_id` (made unique across
//! instances by a random suffix).

#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code, unused_imports))]

mod gauge;
mod host;
#[cfg(test)]
mod manifest;
mod page;
mod prompt_sync;
mod tools;

use peckboard_plugin_sdk::Verdict;

#[cfg(target_arch = "wasm32")]
mod entry {
    use peckboard_plugin_sdk::{Plugin, export_plugin};

    struct UiGauge;

    impl Plugin for UiGauge {
        fn handle(hook: String, payload: String) -> Result<String, String> {
            Ok(super::dispatch_hook(&hook, super::parse_payload(&payload)?))
        }
    }

    export_plugin!(UiGauge);
}

/// The hook payload as JSON; an empty payload is `null`.
fn parse_payload(payload: &str) -> Result<serde_json::Value, String> {
    if payload.trim().is_empty() {
        return Ok(serde_json::Value::Null);
    }
    serde_json::from_str(payload).map_err(|e| format!("invalid hook payload: {e}"))
}

fn dispatch_hook(hook: &str, payload: serde_json::Value) -> String {
    match hook {
        "mcp.tool.invoke" => handle_invoke(payload),
        "timer.tick" => {
            // Clock + the one-time 0.2.x collection sweep.
            if let Some(now) = payload.get("now").and_then(|v| v.as_str()) {
                gauge::set_clock(now);
            }
            gauge::sweep_legacy_collections();
            skip()
        }
        // Sync the session's UI-taste block with its folder's toggle, then
        // stay out of the turn — never rewrite the message.
        "session.message.before" => {
            prompt_sync::sync(&payload);
            skip()
        }
        "session.agent.ended" => match on_agent_ended(&payload) {
            Ok(()) => skip(),
            // A notification: verdicts are ignored, so report in an allow.
            Err(e) => allow(serde_json::json!({ "ok": false, "error": e })),
        },
        "http.request.before" => match page::serve_public(payload) {
            Ok(resp) => allow(resp),
            Err(e) => cancel(&e),
        },
        "http.request.authed" => match page::serve_authed(payload) {
            Ok(resp) => allow(resp),
            Err(e) => cancel(&e),
        },
        _ => skip(),
    }
}

/// A generation session that ends without ever submitting a page flips the
/// pending generation to "ended" so the page can say so (a successful
/// submit already set it to "done"). Read unlocked first, so the agent ends
/// of every other session never touch the lease; then re-read and write
/// under it, so a submit that completes meanwhile is never overwritten.
fn on_agent_ended(payload: &serde_json::Value) -> Result<(), String> {
    let ended = payload
        .get("session_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let is_pending = |generation: &serde_json::Value| {
        !ended.is_empty()
            && generation.get("status").and_then(|s| s.as_str()) == Some("running")
            && generation.get("session_id").and_then(|s| s.as_str()) == Some(ended)
    };
    if !is_pending(&gauge::generation_state()) {
        return Ok(());
    }
    gauge::with_store_lock_waiting(|| {
        if is_pending(&gauge::generation_state()) {
            gauge::set_generation_state(serde_json::json!({
                "status": "ended",
                "session_id": ended,
                "finished_at": gauge::clock(),
            }));
        }
        Ok(())
    })
}

fn handle_invoke(payload: serde_json::Value) -> String {
    let tool = payload
        .get("tool")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let args = payload
        .get("arguments")
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    let result: Result<serde_json::Value, String> = match tool.as_str() {
        // The writing tool holds the cross-instance store lease so its
        // read→modify→write stays atomic when calls run on several wasm
        // instances (manifest `concurrency` 4).
        "ui_gauge_submit_page" => gauge::try_with_store_lock(|| tools::submit_page_tool(args))
            .and_then(|r| r.ok_or_else(|| gauge::BUSY_MSG.to_string())),
        "ui_gauge_prefs" => tools::prefs_tool(args),
        "ui_gauge_reference_image" => tools::reference_image_tool(args),
        "ui_gauge_history" => tools::history_tool(args),
        other => return cancel(&format!("ui-gauge does not provide tool '{other}'")),
    };

    match result {
        Ok(value) => allow(value),
        Err(reason) => cancel(&reason),
    }
}

fn allow(value: serde_json::Value) -> String {
    Verdict::allow_with(value).to_json()
}

fn cancel(reason: &str) -> String {
    Verdict::cancel(reason).to_json()
}

fn skip() -> String {
    Verdict::skip().to_json()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::fake;
    use serde_json::{Value, json};

    fn deliver(hook: &str, payload: Value) -> Value {
        let out = dispatch_hook(hook, parse_payload(&payload.to_string()).unwrap());
        serde_json::from_str(&out).unwrap()
    }

    const HTML: &str =
        "<html><body><div data-uig-id=\"hero\" data-uig-label=\"Hero\">x</div></body></html>";

    fn submit() -> Value {
        deliver(
            "mcp.tool.invoke",
            json!({
                "tool": "ui_gauge_submit_page",
                "arguments": {
                    "html": HTML,
                    "name": "Dash",
                    "elements": [{ "id": "hero", "label": "Hero" }],
                },
            }),
        )
    }

    fn authed(method: &str, path: &str, body: Value) -> Value {
        deliver(
            "http.request.authed",
            json!({ "method": method, "path": path, "body": body.to_string() }),
        )
    }

    #[test]
    fn payload_parsing() {
        assert_eq!(parse_payload("").unwrap(), Value::Null);
        assert_eq!(parse_payload("{\"a\":1}").unwrap()["a"], 1);
        assert!(
            parse_payload("{")
                .unwrap_err()
                .contains("invalid hook payload")
        );
    }

    #[test]
    fn verdict_wire_shape_is_unchanged() {
        assert_eq!(
            allow(json!({ "x": 1 })),
            r#"{"verdict":"allow","payload":{"x":1}}"#
        );
        assert_eq!(cancel("no"), r#"{"verdict":"cancel","reason":"no"}"#);
        assert_eq!(skip(), r#"{"verdict":"skip"}"#);
    }

    #[test]
    fn unknown_tool_and_hook() {
        let v = deliver(
            "mcp.tool.invoke",
            json!({ "tool": "nope", "arguments": {} }),
        );
        assert_eq!(v["verdict"], "cancel");
        assert!(v["reason"].as_str().unwrap().contains("'nope'"));
        assert_eq!(deliver("card.step.after", json!({}))["verdict"], "skip");
    }

    #[test]
    fn submit_stores_the_page_and_its_html_in_the_old_shapes() {
        let v = submit();
        assert_eq!(v["verdict"], "allow", "{v}");
        let id = v["payload"]["page_id"].as_str().unwrap().to_string();
        let page = fake::get("pages", &id).unwrap();
        assert_eq!(page["name"], "Dash");
        assert_eq!(page["elements"][0]["id"], "hero");
        assert_eq!(fake::get("page_html", &id).unwrap()["html"], HTML);
        assert!(fake::get("locks", "store").is_none(), "lease released");
    }

    /// Two overlapping calls on different instances: the second finds the
    /// lease held and answers "busy" without writing anything.
    #[test]
    fn a_contended_lease_makes_the_tool_busy() {
        fake::put("locks", "store", json!({ "at": "other instance" }));
        let v = submit();
        assert_eq!(v["verdict"], "cancel", "{v}");
        assert_eq!(v["reason"], gauge::BUSY_MSG);
        assert!(fake::calls_to("store_put").is_empty());
        let v = authed(
            "POST",
            "/api/plugin-ui/ui-gauge/feedback",
            json!({ "page_id": "p", "element_id": "_page" }),
        );
        assert_eq!(v["payload"]["status"], 400, "{v}");
        assert!(v["payload"]["body"].as_str().unwrap().contains("in flight"));
        let v = authed("POST", "/api/plugin-ui/ui-gauge/pages/p/delete", json!({}));
        assert_eq!(v["payload"]["status"], 400, "{v}");
    }

    /// A narrower grant (no `store`) surfaces as a tool error, never as a
    /// trap or an allow.
    #[test]
    fn denied_host_call_becomes_a_tool_error() {
        fake::deny("store_get");
        fake::deny("store_list");
        let v = deliver(
            "mcp.tool.invoke",
            json!({ "tool": "ui_gauge_reference_image", "arguments": { "id": "a:b" } }),
        );
        assert_eq!(v["verdict"], "cancel", "{v}");
        assert!(v["reason"].as_str().unwrap().starts_with("denied:"), "{v}");
        let v = authed("GET", "/api/plugin-ui/ui-gauge/state", json!(null));
        assert_eq!(v["payload"]["status"], 400, "{v}");
        assert!(v["payload"]["body"].as_str().unwrap().contains("denied"));
    }

    #[test]
    fn denied_models_degrade_the_pickers_to_empty() {
        fake::deny("list_models");
        fake::add_folder("f1", "Proj", "/w/proj");
        let v = authed("GET", "/api/plugin-ui/ui-gauge/pickers", json!(null));
        let body: Value = serde_json::from_str(v["payload"]["body"].as_str().unwrap()).unwrap();
        assert_eq!(body["models"], json!([]));
        assert_eq!(body["folders"][0]["id"], "f1");
    }

    #[test]
    fn generate_then_submit_from_the_generation_session_completes_it() {
        fake::add_folder("f1", "Proj", "/w/proj");
        let v = authed(
            "POST",
            "/api/plugin-ui/ui-gauge/generate",
            json!({ "folder_id": "f1", "model": "mock:mcp", "brief": "a settings page" }),
        );
        assert_eq!(v["payload"]["status"], 200, "{v}");
        let create = &fake::calls_to("create_session")[0];
        assert_eq!(create["folder_path"], "/w/proj");
        assert_eq!(create["is_temp"], true);
        let dispatch = &fake::calls_to("dispatch_capture")[0];
        assert_eq!(dispatch["session_id"], "gen-1");
        assert!(
            dispatch["prompt"]
                .as_str()
                .unwrap()
                .contains("a settings page")
        );
        assert_eq!(gauge::generation_state()["status"], "running");

        // A second generate while one runs is refused.
        let v = authed(
            "POST",
            "/api/plugin-ui/ui-gauge/generate",
            json!({ "folder_id": "f1", "model": "mock:mcp" }),
        );
        assert_eq!(v["payload"]["status"], 400, "{v}");

        fake::set_caller("gen-1", "f1");
        let v = submit();
        let id = v["payload"]["page_id"].as_str().unwrap();
        let g = gauge::generation_state();
        assert_eq!(g["status"], "done");
        assert_eq!(g["page_id"], id);
        assert_eq!(fake::get("pages", id).unwrap()["brief"], "a settings page");

        // The generation session ending afterwards changes nothing.
        deliver("session.agent.ended", json!({ "session_id": "gen-1" }));
        assert_eq!(gauge::generation_state()["status"], "done");
    }

    #[test]
    fn a_generation_session_ending_without_a_page_is_marked_ended() {
        fake::put(
            "engine",
            "generation",
            json!({ "status": "running", "session_id": "gen-9" }),
        );
        // Some other session: no lease taken, nothing changes.
        assert_eq!(
            deliver("session.agent.ended", json!({ "session_id": "other" }))["verdict"],
            "skip"
        );
        assert!(fake::calls_to("store_put_if_absent").is_empty());
        assert_eq!(gauge::generation_state()["status"], "running");

        let v = deliver("session.agent.ended", json!({ "session_id": "gen-9" }));
        assert_eq!(v["verdict"], "skip", "{v}");
        assert_eq!(gauge::generation_state()["status"], "ended");
        assert!(fake::get("locks", "store").is_none());
    }

    #[test]
    fn agent_ended_waits_for_the_lease_and_reports_when_it_never_frees() {
        fake::put(
            "engine",
            "generation",
            json!({ "status": "running", "session_id": "gen-9" }),
        );
        fake::put("locks", "store", json!({ "at": "other instance" }));
        let v = deliver("session.agent.ended", json!({ "session_id": "gen-9" }));
        assert_eq!(v["verdict"], "allow", "{v}");
        assert_eq!(v["payload"]["error"], gauge::BUSY_MSG);
        assert_eq!(gauge::generation_state()["status"], "running");
    }

    #[test]
    fn timer_tick_sets_the_clock_and_sweeps_once() {
        fake::put("baselines", "b1", json!({}));
        let v = deliver("timer.tick", json!({ "now": "2026-12-13T10:00:00+00:00" }));
        assert_eq!(v["verdict"], "skip");
        assert_eq!(gauge::clock(), "2026-12-13T10:00:00+00:00");
        assert!(fake::get("baselines", "b1").is_none());
        assert!(fake::get("engine", "swept_v3").is_some());
    }

    #[test]
    fn message_before_attaches_and_removes_the_taste_block() {
        fake::set_caller("chat-1", "f1");
        fake::put(
            "pages",
            "p1",
            json!({ "id": "p1", "name": "Dash", "elements": [{ "id": "hero", "label": "Hero" }] }),
        );
        fake::put(
            "feedback",
            "p1:hero",
            json!({ "page_id": "p1", "element_id": "hero", "verdict": "up", "comment": "bold" }),
        );
        let v = authed(
            "POST",
            "/api/plugin-ui/ui-gauge/folders",
            json!({ "folder_id": "f1", "enabled": true }),
        );
        assert_eq!(v["payload"]["status"], 200, "{v}");
        let v = deliver(
            "session.message.before",
            json!({ "session_id": "chat-1", "text": "hi" }),
        );
        assert_eq!(v["verdict"], "skip");
        let prompt = fake::prompt_of("chat-1").unwrap().unwrap();
        assert!(prompt.contains("bold"), "{prompt}");

        // Unchanged block: no second host write.
        deliver("session.message.before", json!({ "session_id": "chat-1" }));
        assert_eq!(fake::calls_to("set_session_system_prompt").len(), 1);

        authed(
            "POST",
            "/api/plugin-ui/ui-gauge/folders",
            json!({ "folder_id": "f1", "enabled": false }),
        );
        deliver("session.message.before", json!({ "session_id": "chat-1" }));
        assert_eq!(fake::prompt_of("chat-1"), Some(None));
    }

    #[test]
    fn page_routes_are_served() {
        let v = deliver(
            "http.request.before",
            json!({ "method": "GET", "path": page::PAGE_PATH }),
        );
        assert_eq!(v["payload"]["status"], 200, "{v}");
        let v = authed("GET", "/api/plugin-ui/ui-gauge/state", json!(null));
        assert_eq!(v["payload"]["status"], 200, "{v}");
        let v = authed("GET", "/api/plugin-ui/ui-gauge/nope", json!(null));
        assert_eq!(v["payload"]["status"], 404, "{v}");
    }
}
