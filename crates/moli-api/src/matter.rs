//! « Alexa et les autres assistants »: Moli as a Matter bridge
//! (`moli_matter`). Anyone of the house reads its state; only a person
//! chooses what it carries, and only a person sees the pairing code, which
//! lets an assistant in.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use moli_core::DeviceId;
use moli_matter::{Bridge, Refused};
use moli_runtime::Hub;
use serde::Deserialize;
use serde_json::json;

use crate::caller::Caller;
use crate::session::Sessions;

#[derive(Clone)]
struct Gate(Option<Bridge>);

pub(crate) fn routes(bridge: Option<Bridge>) -> Router<Hub> {
    Router::new()
        .route("/api/matter", get(status).put(set))
        .route("/api/matter/pair", post(pair))
        .route("/api/matter/forget", post(forget))
        .layer(Extension(Gate(bridge)))
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn absent() -> Response {
    error(
        StatusCode::NOT_FOUND,
        &moli_i18n::tr!("serveur.matter.absent"),
    )
}

/// The bridge, for a person.
#[allow(clippy::result_large_err)]
fn persons(
    gate: Gate,
    humans: &Sessions,
    headers: &HeaderMap,
    caller: &Caller,
) -> Result<Bridge, Response> {
    let bridge = gate.0.ok_or_else(absent)?;
    if !humans.is_human(headers, &caller.key) {
        return Err(error(
            StatusCode::FORBIDDEN,
            &moli_i18n::tr!("serveur.matter.humain"),
        ));
    }
    Ok(bridge)
}

async fn status(
    Extension(gate): Extension<Gate>,
    Extension(humans): Extension<Arc<Sessions>>,
    caller: Caller,
    headers: HeaderMap,
) -> Response {
    let Some(bridge) = gate.0 else {
        return absent();
    };
    Json(bridge.status(humans.is_human(&headers, &caller.key))).into_response()
}

#[derive(Deserialize)]
struct Change {
    enabled: Option<bool>,
    devices: Option<BTreeSet<DeviceId>>,
}

async fn set(
    State(hub): State<Hub>,
    Extension(gate): Extension<Gate>,
    Extension(humans): Extension<Arc<Sessions>>,
    caller: Caller,
    headers: HeaderMap,
    Json(change): Json<Change>,
) -> Response {
    let bridge = match persons(gate, &humans, &headers, &caller) {
        Ok(bridge) => bridge,
        Err(refusal) => return refusal,
    };
    let to = bridge.clone();
    let done = tokio::task::spawn_blocking(move || to.set(change.enabled, change.devices)).await;
    answer(&hub, &bridge, done)
}

/// Fifteen minutes to give the code to an assistant.
async fn pair(
    Extension(gate): Extension<Gate>,
    Extension(humans): Extension<Arc<Sessions>>,
    caller: Caller,
    headers: HeaderMap,
) -> Response {
    match persons(gate, &humans, &headers, &caller) {
        Ok(bridge) => {
            bridge.pair();
            StatusCode::ACCEPTED.into_response()
        }
        Err(refusal) => refusal,
    }
}

async fn forget(
    State(hub): State<Hub>,
    Extension(gate): Extension<Gate>,
    Extension(humans): Extension<Arc<Sessions>>,
    caller: Caller,
    headers: HeaderMap,
) -> Response {
    let bridge = match persons(gate, &humans, &headers, &caller) {
        Ok(bridge) => bridge,
        Err(refusal) => return refusal,
    };
    let to = bridge.clone();
    let done = tokio::task::spawn_blocking(move || to.forget()).await;
    answer(&hub, &bridge, done)
}

fn answer(
    hub: &Hub,
    bridge: &Bridge,
    done: Result<Result<(), Refused>, tokio::task::JoinError>,
) -> Response {
    let name = |id: &DeviceId| {
        hub.device(id).map_or_else(
            || id.to_string(),
            |v| {
                v.label
                    .name
                    .unwrap_or_else(|| v.device.native_name.to_string())
            },
        )
    };
    match done {
        Ok(Ok(())) => Json(bridge.status(true)).into_response(),
        Ok(Err(Refused::NoVault)) => error(
            StatusCode::CONFLICT,
            &moli_i18n::tr!("serveur.matter.sans_coffre"),
        ),
        Ok(Err(Refused::NotOffered(id))) => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &moli_i18n::tr!("serveur.matter.pas_propose", appareil = name(&id)),
        ),
        Ok(Err(Refused::Protected(id))) => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &moli_i18n::tr!("serveur.matter.protege", appareil = name(&id)),
        ),
        Ok(Err(Refused::Failed(e))) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}")),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}
