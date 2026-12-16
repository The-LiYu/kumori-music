//! Minimal source-text-only QuickJS worker. No OS, networking, loader, timers,
//! Rust callbacks, environment or account data are made available to JS.
use rquickjs::{Context, Function, Object, Promise, Runtime, context::intrinsic};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub(super) const MAX_SCRIPT: u64 = 2 * 1024 * 1024;
pub(super) const MAX_INPUT: usize = 256 * 1024;
pub(super) const MAX_OUTPUT: usize = 16 * 1024;
const MAX_URL: usize = 2048;
const MAX_STEPS: usize = 96;
const JS_TIMEOUT: Duration = Duration::from_millis(500);
const JS_MEMORY: usize = 32 * 1024 * 1024;

// Browser-like names only for LX compatibility. There is no DOM. The bridge
// records a requested GET; it cannot perform it. The parent validates the one
// exact HTTPS endpoint before the first network operation and runs a new
// isolated VM with the matching public response. No native JS functions cross
// the sandbox boundary.
const BRIDGE: &str = r#"
(() => {
    "use strict";
    const freeze = Object.freeze;
    const define = Object.defineProperty;
    const array = Array.isArray;
    const keys = Object.keys;
    const parse = JSON.parse;
    const err = Error;
    let listener;
    let initialized = false;
    let active = false;
    let replay = null;
    let queued = null;
    let used = false;
    const names = freeze({inited:"inited",request:"request"});
    const api = freeze({
        EVENT_NAMES: names,
        on(event, callback) {
            if (event !== names.request || listener || typeof callback !== "function" || active)
                throw new err("Unsupported event");
            listener = callback;
        },
        send(event, options) {
            if (event !== names.inited || initialized || active || !options || options.openDevTools === true)
                throw new err("Unsupported init");
            const sources = options.sources;
            if (!sources || keys(sources).length !== 1 || !sources.local)
                throw new err("Only the local source contract is allowed");
            const source = sources.local;
            if (source.type !== "music" || !array(source.actions) || source.actions.length !== 1
                || source.actions[0] !== "musicUrl" || !array(source.qualitys) || source.qualitys.length !== 0)
                throw new err("Unsupported source actions");
            initialized = true;
        },
        request(url, options, callback) {
            if (typeof options === "function" && callback === undefined) {
                callback = options;
                options = {};
            }
            options = options === undefined ? {} : options;
            if (!active || used || typeof url !== "string" || url.length === 0 || url.length > 2048
                || typeof callback !== "function" || !options ||
                keys(options).some(key => key !== "method") ||
                (options.method !== undefined && options.method !== "get" && options.method !== "GET"))
                throw new err("One public GET, without credentials or headers, is supported");
            used = true;
            if (replay === null) {
                queued = {url, callback};
                return () => { queued = null; };
            }
            if (url !== replay.url) throw new err("Request did not match the approved response");
            const result = {statusCode:200, statusMessage:"OK", headers:freeze({}), body:replay.body};
            callback(null, result, replay.body);
            return () => {};
        }
    });
    define(globalThis, "lx", {value:api, writable:false, configurable:false});
    define(globalThis, "window", {value:globalThis, writable:false, configurable:false});
    return freeze({
        invoke(serialized, raw) {
            if (!initialized || !listener || active) throw new err("Missing LX registration");
            active = true;
            replay = raw.length > 0 ? parse(raw) : null;
            return listener(parse(serialized));
        },
        pending() {
            return queued === null ? "" : queued.url;
        },
        ready() {
            return initialized && typeof listener === "function";
        },
        approvedUsed() {
            return used;
        }
    });
})()
"#;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Replay {
    pub url: String,
    pub body: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Launch {
    pub source: String,
    // JSON generated from host-owned Track metadata, never raw user account info.
    pub track: String,
    pub replay: Option<Replay>,
    #[serde(default)]
    pub init_only: bool,
}

#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Outcome {
    Registered,
    Need { url: String },
    Media { url: String },
    Rejected,
}

fn candidate(url: String) -> Result<String, ()> {
    if url.len() <= MAX_URL && url.starts_with("https://") && !url.chars().any(char::is_control) {
        Ok(url)
    } else {
        Err(())
    }
}

pub(super) fn evaluate(launch: Launch) -> Outcome {
    unsafe_evaluate_only_in_worker(launch).unwrap_or(Outcome::Rejected)
}

pub(super) fn source_context(deadline: Instant) -> rquickjs::Result<(Runtime, Context)> {
    let runtime = Runtime::new()?;
    runtime.set_memory_limit(64 * 1024 * 1024);
    runtime.set_max_stack_size(512 * 1024);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let context = Context::full(&runtime)?;
    Ok((runtime, context))
}

fn unsafe_evaluate_only_in_worker(launch: Launch) -> Result<Outcome, ()> {
    if launch.source.len() as u64 > MAX_SCRIPT
        || launch.track.len() > 8 * 1024
        || launch
            .replay
            .as_ref()
            .is_some_and(|r| r.body.len() > MAX_INPUT || r.url.len() > MAX_URL)
    {
        return Err(());
    }
    let deadline = Instant::now() + JS_TIMEOUT;
    let rt = Runtime::new().map_err(|_| ())?;
    rt.set_memory_limit(JS_MEMORY);
    rt.set_max_stack_size(192 * 1024);
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let cx = Context::builder()
        .with::<intrinsic::Eval>()
        .with::<intrinsic::Json>()
        .with::<intrinsic::Promise>()
        .build(&rt)
        .map_err(|_| ())?;
    cx.with(|ctx| -> rquickjs::Result<Outcome> {
        // API closures remain anchored in this Rust Object; a plugin cannot
        // replace the bridge's privileged invoke/pending functions.
        let bridge: Object = ctx.eval(BRIDGE)?;
        let invoke: Function = bridge.get("invoke")?;
        let pending: Function = bridge.get("pending")?;
        let used: Function = bridge.get("approvedUsed")?;
        let ready: Function = bridge.get("ready")?;
        let _: rquickjs::Value = ctx.eval(launch.source)?;
        if launch.init_only {
            let registered: bool = ready.call(())?;
            return Ok(if registered {
                Outcome::Registered
            } else {
                Outcome::Rejected
            });
        }
        let replay = if let Some(Replay { url, body }) = launch.replay.as_ref() {
            let data: serde_json::Value =
                serde_json::from_str(body).map_err(|_| rquickjs::Error::Unknown)?;
            serde_json::to_string(&serde_json::json!({"url":url,"body":data}))
                .map_err(|_| rquickjs::Error::Unknown)?
        } else {
            String::new()
        };
        // Function.call expects a real native Promise for musicUrl.
        let promise: Promise = invoke.call((launch.track, replay))?;
        for _ in 0..MAX_STEPS {
            if Instant::now() >= deadline {
                return Err(rquickjs::Error::WouldBlock);
            }
            if let Some(done) = promise.result::<String>() {
                let url = candidate(done?).map_err(|_| rquickjs::Error::Unknown)?;
                let used: bool = used.call(())?;
                if launch.replay.is_some() != used {
                    return Err(rquickjs::Error::Unknown);
                }
                return Ok(Outcome::Media { url });
            }
            let next_url: String = pending.call(())?;
            if !next_url.is_empty() && launch.replay.is_none() {
                return Ok(Outcome::Need {
                    url: candidate(next_url).map_err(|_| rquickjs::Error::Unknown)?,
                });
            }
            if !ctx.execute_pending_job() {
                return Err(rquickjs::Error::WouldBlock);
            }
        }
        Err(rquickjs::Error::WouldBlock)
    })
    .map_err(|_| ())
}
