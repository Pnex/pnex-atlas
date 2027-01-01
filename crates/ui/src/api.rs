//! Requests to the APIs: this server (same origin) or another one.

use dioxus::prelude::*;
use serde_json::Value;

/// Requests in flight: the gerbe turns behind the logo while it is above 0 (as in PNeX, `state/ui.rs`).
pub static IN_FLIGHT: GlobalSignal<u32> = GlobalSignal::new(|| 0);

/// Counts one request for its lifetime. Outside the Dioxus runtime it counts nothing: writing a global signal there panics.
pub struct InFlight(bool);

impl InFlight {
    pub fn start() -> Self {
        let live = dioxus::core::Runtime::try_current().is_some();
        if live {
            *IN_FLIGHT.write() += 1;
        }
        Self(live)
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        if self.0 && dioxus::core::Runtime::try_current().is_some() {
            let mut n = IN_FLIGHT.write();
            *n = n.saturating_sub(1);
        }
    }
}

/// The origin of the page, or the local `serve` outside a browser.
pub fn origin() -> String {
    #[cfg(target_arch = "wasm32")]
    if let Some(o) = web_sys::window().and_then(|w| w.location().origin().ok()) {
        return o;
    }
    "http://127.0.0.1:4001".into()
}

/// The browser, for a bug report.
pub fn browser() -> String {
    #[cfg(target_arch = "wasm32")]
    if let Some(b) = web_sys::window().and_then(|w| w.navigator().user_agent().ok()) {
        return b;
    }
    "?".into()
}

fn now_ms() -> f64 {
    #[cfg(target_arch = "wasm32")]
    return web_sys::window().and_then(|w| w.performance()).map_or(0.0, |p| p.now());
    #[cfg(not(target_arch = "wasm32"))]
    0.0
}

/// One response: the HTTP status, the JSON body and the time in ms.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: Value,
    pub ms: f64,
}

/// The JSON body. A proxy gives an HTML page when the server does not answer: the status says more than the JSON error.
async fn json(r: reqwest::Response) -> Result<Value, String> {
    let status = r.status();
    r.json().await.map_err(|e| if status.is_server_error() { format!("HTTP {status}") } else { e.to_string() })
}

/// GET `base` + `path`, where `path` starts with `/`. A Pelias error (status 400) still has a JSON body.
pub async fn get(base: &str, path: &str) -> Result<Response, String> {
    let _busy = InFlight::start();
    let t = now_ms();
    let r = reqwest::get(format!("{}{path}", base.trim_end_matches('/'))).await.map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let body = json(r).await?;
    Ok(Response { status, body, ms: now_ms() - t })
}

/// POST the JSON text `body` to `base` + `path`. A VROOM or ORS error still has a JSON body.
pub async fn post(base: &str, path: &str, body: String) -> Result<Response, String> {
    let _busy = InFlight::start();
    let t = now_ms();
    let r = reqwest::Client::new()
        .post(format!("{}{path}", base.trim_end_matches('/')))
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let body = json(r).await?;
    Ok(Response { status, body, ms: now_ms() - t })
}
