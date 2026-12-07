//! Typed bridge to the backend.
//!
//! Everything crosses the boundary as JSON text (`JSON.parse` /
//! `JSON.stringify`), so the wire format is exactly the `serde_json` one the
//! contract tests pin down (`None` → `null`, maps → objects).
//!
//! Without `window.__TAURI__` a debug build routes calls to the simulated
//! backend of [`crate::mock`], at the same JSON boundary; a release build
//! reports the backend as unavailable.

use std::cell::RefCell;

use dbd_core::assets::{ImageKind, image_url as core_image_url};
use dbd_core::ipc::{CommandError, thumb_key};
use dbd_core::{MapEntry, MapSource};
use js_sys::{Function, JSON, Object, Promise, Reflect, Uint8Array};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::logbook;

thread_local! {
    static IMAGE_ORIGIN: RefCell<String> = const { RefCell::new(String::new()) };
}

fn tauri() -> Option<JsValue> {
    let window = web_sys::window()?;
    let root = Reflect::get(&window, &JsValue::from_str("__TAURI__")).ok()?;
    (!root.is_undefined() && !root.is_null()).then_some(root)
}

fn function(root: &JsValue, path: &[&str]) -> Result<Function, CommandError> {
    let mut value = root.clone();
    for key in path {
        value = Reflect::get(&value, &JsValue::from_str(key))
            .map_err(|_| CommandError::internal(format!("missing __TAURI__.{}", path.join("."))))?;
    }
    value
        .dyn_into::<Function>()
        .map_err(|_| CommandError::internal(format!("__TAURI__.{} is not a function", path.join("."))))
}

fn to_js(value: &Value) -> Result<JsValue, CommandError> {
    JSON::parse(&value.to_string()).map_err(|_| CommandError::internal("unserialisable argument"))
}

fn from_js(value: &JsValue) -> Result<Value, CommandError> {
    if value.is_undefined() || value.is_null() {
        return Ok(Value::Null);
    }
    let text = JSON::stringify(value)
        .ok()
        .and_then(|s| s.as_string())
        .ok_or_else(|| CommandError::internal("unreadable backend value"))?;
    serde_json::from_str(&text).map_err(CommandError::internal)
}

/// A rejected invoke carries a serialised [`CommandError`], or a plain string
/// when Tauri itself refused the call (unknown command, bad arguments).
fn error_from_js(value: &JsValue) -> CommandError {
    if let Some(text) = value.as_string() {
        return serde_json::from_str(&text).unwrap_or(CommandError::Internal { detail: text });
    }
    match from_js(value) {
        Ok(json) => serde_json::from_value(json.clone()).unwrap_or_else(|_| CommandError::Internal {
            detail: json.to_string(),
        }),
        Err(e) => e,
    }
}

async fn settle(promise: Result<JsValue, JsValue>) -> Result<Value, CommandError> {
    let promise: Promise = promise
        .map_err(|e| error_from_js(&e))?
        .dyn_into()
        .map_err(|_| CommandError::internal("invoke did not return a promise"))?;
    match JsFuture::from(promise).await {
        Ok(value) => from_js(&value),
        Err(e) => Err(error_from_js(&e)),
    }
}

async fn transport(cmd: &str, args: Option<Value>) -> Result<Value, CommandError> {
    let Some(root) = tauri() else {
        return fallback(cmd, args).await;
    };
    let invoke = function(&root, &["core", "invoke"])?;
    let promise = match args {
        None => invoke.call1(&JsValue::NULL, &JsValue::from_str(cmd)),
        Some(args) => {
            let payload = to_js(&serde_json::json!({ "args": args }))?;
            invoke.call2(&JsValue::NULL, &JsValue::from_str(cmd), &payload)
        }
    };
    settle(promise).await
}

#[cfg(debug_assertions)]
async fn fallback(cmd: &str, args: Option<Value>) -> Result<Value, CommandError> {
    crate::mock::call(cmd, args).await
}

#[cfg(not(debug_assertions))]
#[expect(clippy::unused_async, reason = "same signature as the debug fallback")]
async fn fallback(_cmd: &str, _args: Option<Value>) -> Result<Value, CommandError> {
    Err(CommandError::internal("the Tauri backend is unavailable"))
}

fn decode<R: DeserializeOwned>(cmd: &str, value: Value) -> Result<R, CommandError> {
    serde_json::from_value(value).map_err(|e| {
        logbook::log(format!("ipc::{cmd}::decode {e}"));
        CommandError::internal(format!("unexpected answer to {cmd}: {e}"))
    })
}

fn logged<R>(cmd: &str, result: Result<R, CommandError>) -> Result<R, CommandError> {
    if let Err(e) = &result {
        logbook::log(format!("ipc::{cmd}::error {e}"));
    }
    result
}

/// Calls a command without argument.
pub async fn invoke<R: DeserializeOwned>(cmd: &str) -> Result<R, CommandError> {
    let result = match transport(cmd, None).await {
        Ok(value) => decode(cmd, value),
        Err(e) => Err(e),
    };
    logged(cmd, result)
}

/// Calls a command with its single `args` argument.
pub async fn invoke_with<A: Serialize, R: DeserializeOwned>(cmd: &str, args: &A) -> Result<R, CommandError> {
    let result = match serde_json::to_value(args) {
        Ok(args) => match transport(cmd, Some(args)).await {
            Ok(value) => decode(cmd, value),
            Err(e) => Err(e),
        },
        Err(e) => Err(CommandError::internal(e)),
    };
    logged(cmd, result)
}

/// Calls a command whose body is raw bytes, with extra request headers.
pub async fn invoke_raw<R: DeserializeOwned>(
    cmd: &str,
    body: &[u8],
    headers: &[(&str, String)],
) -> Result<R, CommandError> {
    let result = match tauri() {
        Some(root) => {
            let sent = async {
                let invoke = function(&root, &["core", "invoke"])?;
                let header_map = Object::new();
                for (name, value) in headers {
                    Reflect::set(&header_map, &JsValue::from_str(name), &JsValue::from_str(value))
                        .map_err(|_| CommandError::internal("header"))?;
                }
                let options = Object::new();
                Reflect::set(&options, &JsValue::from_str("headers"), &header_map)
                    .map_err(|_| CommandError::internal("options"))?;
                let bytes = Uint8Array::from(body);
                settle(invoke.call3(&JsValue::NULL, &JsValue::from_str(cmd), &bytes, &options)).await
            };
            sent.await
        }
        None => raw_fallback(cmd, body, headers).await,
    };
    logged(cmd, result.and_then(|v| decode(cmd, v)))
}

#[cfg(debug_assertions)]
async fn raw_fallback(cmd: &str, body: &[u8], headers: &[(&str, String)]) -> Result<Value, CommandError> {
    crate::mock::call_raw(cmd, body, headers).await
}

#[cfg(not(debug_assertions))]
#[expect(clippy::unused_async, reason = "same signature as the debug fallback")]
async fn raw_fallback(_cmd: &str, _body: &[u8], _headers: &[(&str, String)]) -> Result<Value, CommandError> {
    Err(CommandError::internal("the Tauri backend is unavailable"))
}

/// Subscribes to a backend event for the lifetime of the window. Resolves once
/// the subscription is active, so a snapshot fetched afterwards cannot miss an
/// update.
pub async fn listen<T: DeserializeOwned + 'static>(
    event: &'static str,
    handler: impl Fn(T) + 'static,
) -> Result<(), CommandError> {
    let deliver = move |payload: Value| match serde_json::from_value::<T>(payload) {
        Ok(value) => handler(value),
        Err(e) => logbook::log(format!("ipc::event::{event}::decode {e}")),
    };
    let Some(root) = tauri() else {
        return listen_fallback(event, Box::new(deliver));
    };
    let listen = function(&root, &["event", "listen"])?;
    let callback = Closure::<dyn Fn(JsValue)>::new(move |e: JsValue| {
        let payload = Reflect::get(&e, &JsValue::from_str("payload")).unwrap_or(JsValue::NULL);
        match from_js(&payload) {
            Ok(value) => deliver(value),
            Err(err) => logbook::log(format!("ipc::event::{event} {err}")),
        }
    });
    let promise = listen.call2(&JsValue::NULL, &JsValue::from_str(event), callback.as_ref());
    // Window-lifetime subscription: the closure must outlive this call.
    callback.forget();
    settle(promise).await.map(|_| ())
}

#[cfg(debug_assertions)]
#[expect(clippy::unnecessary_wraps, reason = "same signature as the Tauri path")]
fn listen_fallback(event: &'static str, handler: Box<dyn Fn(Value)>) -> Result<(), CommandError> {
    crate::mock::listen(event, handler);
    Ok(())
}

#[cfg(not(debug_assertions))]
fn listen_fallback(_event: &'static str, _handler: Box<dyn Fn(Value)>) -> Result<(), CommandError> {
    Err(CommandError::internal("the Tauri backend is unavailable"))
}

/// Origin of the image scheme, from `app_info`.
pub fn set_image_origin(origin: &str) {
    IMAGE_ORIGIN.with(|o| origin.clone_into(&mut o.borrow_mut()));
}

pub fn image_url(kind: ImageKind, key: &str, version: Option<u64>) -> String {
    #[cfg(debug_assertions)]
    if tauri().is_none() {
        return crate::mock::image_url(key);
    }
    IMAGE_ORIGIN.with(|o| core_image_url(&o.borrow(), kind, key, version))
}

fn custom_version(entry: &MapEntry, version: u64) -> Option<u64> {
    (entry.source == MapSource::Custom).then_some(version)
}

/// Gallery thumbnail of an entry.
pub fn thumb_url(entry: &MapEntry, version: u64) -> String {
    image_url(ImageKind::Thumb, &thumb_key(entry), custom_version(entry, version))
}

/// Full-size image of an entry, the fallback when its thumbnail fails.
pub fn full_url(entry: &MapEntry, version: u64) -> String {
    let kind = match entry.source {
        MapSource::Photo => ImageKind::Photo,
        MapSource::Custom => ImageKind::Custom,
    };
    image_url(kind, &entry.path, custom_version(entry, version))
}
