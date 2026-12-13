//! Host layer: the Peckboard host functions this plugin calls, through the
//! component SDK (`peckboard_plugin_sdk::host`).
//!
//! Every host function is JSON in / JSON out; the SDK turns a capability
//! denial (`"denied: …"`), a failed operation or an `{"error": …}` reply into
//! `Err(String)`, so tool code can use `?`.
//!
//! On `wasm32` each [`HostFn`] is a component import of the interface its
//! capability names (`manifest.json` `capabilities`). On a native target
//! (`cargo test`) the SDK routes the same calls to the handler installed
//! with `peckboard_plugin_sdk::host::mock::set`; tests install [`fake`].

use peckboard_plugin_sdk::host;

/// Which host function a [`call_host`] targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostFn {
    StorePut,
    StoreGet,
    StoreList,
    StoreDelete,
    /// Atomic put-if-absent: the cross-instance lease behind
    /// `gauge::try_with_store_lock`.
    StorePutIfAbsent,
    CallerScope,
    // Page generation: spawn + drive a temp generation session, and fill
    // the folder/model pickers.
    CreateSession,
    DispatchCapture,
    ListFolders,
    ListModels,
    /// Attach/remove the folder's UI preference block on a session (core
    /// reads `session.system_prompt` at every dispatch).
    SetSessionSystemPrompt,
}

#[cfg(test)]
impl HostFn {
    /// The SDK / contract name (the old `peckboard_*` host function without
    /// the prefix).
    pub fn name(self) -> &'static str {
        match self {
            HostFn::StorePut => "store_put",
            HostFn::StoreGet => "store_get",
            HostFn::StoreList => "store_list",
            HostFn::StoreDelete => "store_delete",
            HostFn::StorePutIfAbsent => "store_put_if_absent",
            HostFn::CallerScope => "caller_scope",
            HostFn::CreateSession => "create_session",
            HostFn::DispatchCapture => "dispatch_capture",
            HostFn::ListFolders => "list_folders",
            HostFn::ListModels => "list_models",
            HostFn::SetSessionSystemPrompt => "set_session_system_prompt",
        }
    }

    /// Every variant (tests: name table vs. the SDK contract).
    pub const ALL: &'static [HostFn] = &[
        HostFn::StorePut,
        HostFn::StoreGet,
        HostFn::StoreList,
        HostFn::StoreDelete,
        HostFn::StorePutIfAbsent,
        HostFn::CallerScope,
        HostFn::CreateSession,
        HostFn::DispatchCapture,
        HostFn::ListFolders,
        HostFn::ListModels,
        HostFn::SetSessionSystemPrompt,
    ];
}

/// Invoke a host function with a JSON value and return its parsed JSON
/// reply; a denial, a failure or an `{"error": …}` reply is `Err(String)`.
pub fn call_host(which: HostFn, input: &serde_json::Value) -> Result<serde_json::Value, String> {
    #[cfg(test)]
    fake::ensure_installed();
    match which {
        HostFn::StorePut => host::store_put(input),
        HostFn::StoreGet => host::store_get(input),
        HostFn::StoreList => host::store_list(input),
        HostFn::StoreDelete => host::store_delete(input),
        HostFn::StorePutIfAbsent => host::store_put_if_absent(input),
        HostFn::CallerScope => host::caller_scope(input),
        HostFn::CreateSession => host::create_session(input),
        HostFn::DispatchCapture => host::dispatch_capture(input),
        HostFn::ListFolders => host::list_folders(input),
        HostFn::ListModels => host::list_models(input),
        HostFn::SetSessionSystemPrompt => host::set_session_system_prompt(input),
    }
}

/// Random 32 bits from the host (`wasi:random/random` on `wasm32-wasip2`),
/// different in every instance of the pool. Keeps ids minted by concurrent
/// instances apart. Falls back to 0 if no entropy is available (never on a
/// supported host).
pub fn random_u32() -> u32 {
    let mut b = [0u8; 4];
    let _ = getrandom::fill(&mut b);
    u32::from_le_bytes(b)
}

/// Pause between lease attempts (`gauge::with_store_lock_waiting`). On
/// `wasm32-wasip2` the standard library sleeps on
/// `wasi:clocks/monotonic-clock` + `wasi:io/poll`; tests do not wait.
pub fn pause_ms(ms: u64) {
    #[cfg(not(test))]
    std::thread::sleep(std::time::Duration::from_millis(ms));
    #[cfg(test)]
    let _ = ms;
}

/// In-memory stand-in for the host, per test thread, installed as the SDK's
/// native mock handler ([`fake::ensure_installed`], called by [`call_host`]):
/// calls arrive by their SDK name, as they would cross the component
/// boundary. Holds the document store, the caller scope, folders, models,
/// created sessions and the system prompts written; any function can be
/// denied as a narrower grant would ([`fake::deny`]).
#[cfg(test)]
pub mod fake {
    use std::cell::{Cell, RefCell};
    use std::collections::{BTreeMap, BTreeSet};

    use serde_json::{Value, json};

    use super::HostFn;

    thread_local! {
        static INSTALLED: Cell<bool> = const { Cell::new(false) };
        static STORE: RefCell<BTreeMap<(String, String), Value>> =
            const { RefCell::new(BTreeMap::new()) };
        static SCOPE: RefCell<Value> = RefCell::new(json!({}));
        static FOLDERS: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
        static SESSIONS: Cell<u32> = const { Cell::new(0) };
        /// session id → system prompt (None = cleared).
        static PROMPTS: RefCell<BTreeMap<String, Option<String>>> =
            const { RefCell::new(BTreeMap::new()) };
        /// SDK names of host functions answered with a denial.
        static DENIED: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
        /// Every call as (SDK name, input), in order.
        static CALLS: RefCell<Vec<(String, Value)>> = const { RefCell::new(Vec::new()) };
    }

    /// Install the fake as this thread's SDK mock handler (once per thread).
    pub fn ensure_installed() {
        if INSTALLED.with(|i| i.replace(true)) {
            return;
        }
        peckboard_plugin_sdk::host::mock::set(|name, input| {
            let input: Value = if input.is_empty() {
                Value::Null
            } else {
                serde_json::from_str(input).map_err(|e| format!("bad input JSON: {e}"))?
            };
            CALLS.with(|c| c.borrow_mut().push((name.to_string(), input.clone())));
            if DENIED.with(|d| d.borrow().contains(name)) {
                return Err(format!("denied: host function '{name}' is not granted"));
            }
            let which = HostFn::ALL
                .iter()
                .copied()
                .find(|h| h.name() == name)
                .ok_or_else(|| format!("fake host: unexpected host function '{name}'"))?;
            call(which, &input).map(|v| v.to_string())
        });
    }

    /// Answer calls to the host function `name` (SDK name) with a denial.
    pub fn deny(name: &str) {
        DENIED.with(|d| d.borrow_mut().insert(name.to_string()));
    }

    /// SDK names of every host call made on this thread so far.
    pub fn call_names() -> Vec<String> {
        CALLS.with(|c| c.borrow().iter().map(|(n, _)| n.clone()).collect())
    }

    /// Inputs of every call to `name`, in order.
    pub fn calls_to(name: &str) -> Vec<Value> {
        CALLS.with(|c| {
            c.borrow()
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
                .collect()
        })
    }

    pub fn set_caller(session_id: &str, folder_id: &str) {
        SCOPE.with(|s| {
            *s.borrow_mut() = json!({ "session_id": session_id, "folder_id": folder_id })
        });
    }

    pub fn add_folder(id: &str, name: &str, path: &str) {
        FOLDERS.with(|f| {
            f.borrow_mut()
                .push(json!({ "id": id, "name": name, "path": path }))
        });
    }

    /// Put a document straight into the store (another instance's write).
    pub fn put(collection: &str, key: &str, data: Value) {
        STORE.with(|s| {
            s.borrow_mut()
                .insert((collection.to_string(), key.to_string()), data)
        });
    }

    pub fn get(collection: &str, key: &str) -> Option<Value> {
        STORE.with(|s| {
            s.borrow()
                .get(&(collection.to_string(), key.to_string()))
                .cloned()
        })
    }

    /// The system prompt last written to `session_id` (`Some(None)` =
    /// cleared).
    pub fn prompt_of(session_id: &str) -> Option<Option<String>> {
        PROMPTS.with(|p| p.borrow().get(session_id).cloned())
    }

    fn key(input: &Value) -> (String, String) {
        let s = |k: &str| {
            input
                .get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        (s("collection"), s("key"))
    }

    pub fn call(which: HostFn, input: &Value) -> Result<Value, String> {
        Ok(match which {
            HostFn::StorePut => {
                STORE.with(|s| s.borrow_mut().insert(key(input), input["data"].clone()));
                json!({ "ok": true })
            }
            HostFn::StorePutIfAbsent => {
                let acquired = STORE.with(|s| match s.borrow_mut().entry(key(input)) {
                    std::collections::btree_map::Entry::Vacant(e) => {
                        e.insert(input["data"].clone());
                        true
                    }
                    std::collections::btree_map::Entry::Occupied(_) => false,
                });
                json!({ "acquired": acquired })
            }
            HostFn::StoreGet => {
                let v = STORE.with(|s| s.borrow().get(&key(input)).cloned());
                json!({ "value": v })
            }
            HostFn::StoreDelete => {
                STORE.with(|s| s.borrow_mut().remove(&key(input)));
                json!({ "ok": true })
            }
            HostFn::StoreList => {
                let coll = key(input).0;
                let items: Vec<Value> = STORE.with(|s| {
                    s.borrow()
                        .iter()
                        .filter(|((c, _), _)| *c == coll)
                        .map(|((_, k), v)| json!({ "key": k, "value": v }))
                        .collect()
                });
                json!({ "items": items })
            }
            HostFn::CallerScope => SCOPE.with(|s| s.borrow().clone()),
            HostFn::ListFolders => json!({ "folders": FOLDERS.with(|f| f.borrow().clone()) }),
            HostFn::ListModels => json!({ "models": [{ "id": "mock:mcp", "name": "MCP" }] }),
            HostFn::CreateSession => {
                let n = SESSIONS.with(|s| {
                    s.set(s.get() + 1);
                    s.get()
                });
                json!({ "session": { "id": format!("gen-{n}") } })
            }
            HostFn::DispatchCapture => json!({ "ok": true }),
            HostFn::SetSessionSystemPrompt => {
                let sid = input["session_id"].as_str().unwrap_or("").to_string();
                let text = input
                    .get("system_prompt")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                PROMPTS.with(|p| p.borrow_mut().insert(sid, text));
                json!({ "ok": true })
            }
        })
    }
}
