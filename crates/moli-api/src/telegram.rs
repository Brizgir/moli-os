//! « Messages sur Telegram »: the bot set up from the dashboard
//! (`moli_telegram::Setup`). Anyone of the house reads its state; only a
//! person gives the token, and only a person sees the link that adds a
//! conversation. The token is never sent back.

use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use moli_runtime::Hub;
use moli_telegram::{Refused, Setup};
use serde::Deserialize;
use serde_json::json;

use crate::caller::Caller;
use crate::session::Sessions;

#[derive(Clone)]
struct Gate(Option<Setup>);

pub(crate) fn routes(setup: Option<Setup>) -> Router<Hub> {
    Router::new()
        .route("/api/telegram", get(status))
        .route("/api/telegram/token", put(token))
        .route("/api/telegram/pair", post(pair))
        .route("/api/telegram/forget", post(forget))
        .layer(Extension(Gate(setup)))
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn absent() -> Response {
    error(
        StatusCode::NOT_FOUND,
        &moli_i18n::tr!("serveur.telegram.absent"),
    )
}

/// The setup, for a person.
#[allow(clippy::result_large_err)]
fn persons(
    gate: Gate,
    humans: &Sessions,
    headers: &HeaderMap,
    caller: &Caller,
) -> Result<Setup, Response> {
    let setup = gate.0.ok_or_else(absent)?;
    if !humans.is_human(headers, &caller.key) {
        return Err(error(
            StatusCode::FORBIDDEN,
            &moli_i18n::tr!("serveur.telegram.humain"),
        ));
    }
    Ok(setup)
}

async fn status(
    Extension(gate): Extension<Gate>,
    Extension(humans): Extension<Arc<Sessions>>,
    caller: Caller,
    headers: HeaderMap,
) -> Response {
    let Some(setup) = gate.0 else {
        return absent();
    };
    Json(setup.status(humans.is_human(&headers, &caller.key))).into_response()
}

#[derive(Deserialize)]
struct Token {
    token: String,
}

async fn token(
    Extension(gate): Extension<Gate>,
    Extension(humans): Extension<Arc<Sessions>>,
    caller: Caller,
    headers: HeaderMap,
    Json(given): Json<Token>,
) -> Response {
    let setup = match persons(gate, &humans, &headers, &caller) {
        Ok(setup) => setup,
        Err(refusal) => return refusal,
    };
    let done = setup.set_token(&given.token).await;
    if done.is_ok() {
        tracing::info!("telegram token filed from the dashboard");
    }
    answer(&setup, done)
}

async fn pair(
    Extension(gate): Extension<Gate>,
    Extension(humans): Extension<Arc<Sessions>>,
    caller: Caller,
    headers: HeaderMap,
) -> Response {
    match persons(gate, &humans, &headers, &caller) {
        Ok(setup) => answer(&setup, setup.pair()),
        Err(refusal) => refusal,
    }
}

async fn forget(
    Extension(gate): Extension<Gate>,
    Extension(humans): Extension<Arc<Sessions>>,
    caller: Caller,
    headers: HeaderMap,
) -> Response {
    let setup = match persons(gate, &humans, &headers, &caller) {
        Ok(setup) => setup,
        Err(refusal) => return refusal,
    };
    let done = setup.forget().await;
    answer(&setup, done)
}

fn answer(setup: &Setup, done: Result<(), Refused>) -> Response {
    match done {
        Ok(()) => Json(setup.status(true)).into_response(),
        Err(Refused::NoVault) => error(
            StatusCode::CONFLICT,
            &moli_i18n::tr!("serveur.telegram.sans_coffre"),
        ),
        Err(Refused::BadToken) => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &moli_i18n::tr!("serveur.telegram.jeton_invalide"),
        ),
        Err(Refused::NoBot) => error(
            StatusCode::CONFLICT,
            &moli_i18n::tr!("serveur.telegram.pas_de_bot"),
        ),
        Err(Refused::Full) => error(
            StatusCode::CONFLICT,
            &moli_i18n::tr!("serveur.telegram.complet"),
        ),
        Err(Refused::Failed(e)) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}
