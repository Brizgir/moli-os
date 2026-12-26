//! The house's scenes (`moli_scenes`): anyone of the house reads them (they
//! are commanded like any device, `scenes:maison`); only a person makes,
//! renames or removes one, by saving the lights as they are.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Extension, Json, Router};
use moli_core::DeviceId;
use moli_runtime::Hub;
use moli_scenes::{Book, Data, Refused, Rhythm, Scene};
use serde::Deserialize;
use serde_json::json;

use crate::caller::Caller;
use crate::session::Sessions;

#[derive(Clone)]
struct Shelf(Option<Book>);

pub(crate) fn routes(book: Option<Book>) -> Router<Hub> {
    Router::new()
        .route("/api/scenes", get(list).post(create))
        .route("/api/scenes/{id}", put(change).delete(remove))
        .route("/api/rhythm", put(rhythm))
        .layer(Extension(Shelf(book)))
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn absent() -> Response {
    error(
        StatusCode::NOT_FOUND,
        &moli_i18n::tr!("serveur.scenes.absentes"),
    )
}

fn unknown() -> Response {
    error(
        StatusCode::NOT_FOUND,
        &moli_i18n::tr!("serveur.scenes.inconnue"),
    )
}

/// The scenes, for a person.
#[allow(clippy::result_large_err)]
fn persons(
    shelf: Shelf,
    humans: &Sessions,
    headers: &HeaderMap,
    caller: &Caller,
) -> Result<Book, Response> {
    let book = shelf.0.ok_or_else(absent)?;
    if !humans.is_human(headers, &caller.key) {
        return Err(error(
            StatusCode::FORBIDDEN,
            &moli_i18n::tr!("serveur.scenes.humain"),
        ));
    }
    Ok(book)
}

async fn list(Extension(shelf): Extension<Shelf>) -> Response {
    shelf
        .0
        .map_or_else(absent, |book| Json(&*book.data()).into_response())
}

/// What a person says of a scene. With `lights`: these ones, as they are now.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wish {
    name: Option<String>,
    icon: Option<String>,
    lights: Option<Vec<DeviceId>>,
}

#[allow(clippy::result_large_err)]
fn steps(hub: &Hub, lights: &[DeviceId]) -> Result<Vec<moli_scenes::Step>, Response> {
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
    moli_scenes::capture(hub, lights).map_err(|why| {
        let message = match why {
            Refused::NotALight(id) => {
                moli_i18n::tr!("serveur.scenes.pas_une_lumiere", appareil = name(&id))
            }
            Refused::Protected(id) => {
                moli_i18n::tr!("serveur.scenes.protegee", appareil = name(&id))
            }
        };
        error(StatusCode::UNPROCESSABLE_ENTITY, &message)
    })
}

/// A free id for this name.
fn id_for(name: &str, data: &Data) -> String {
    let base: String = crate::people::slug(name).chars().take(28).collect();
    let base = base.trim_end_matches('-');
    let free = |id: &str| {
        ![moli_scenes::NONE, "next", "previous"].contains(&id)
            && !data.scenes.iter().any(|s| s.id == id)
    };
    if free(base) {
        return base.to_owned();
    }
    (2..=data.scenes.len() + 2)
        .map(|n| format!("{base}-{n}"))
        .find(|id| free(id))
        .unwrap_or_default()
}

async fn create(
    State(hub): State<Hub>,
    Extension(shelf): Extension<Shelf>,
    Extension(humans): Extension<Arc<Sessions>>,
    caller: Caller,
    headers: HeaderMap,
    Json(wish): Json<Wish>,
) -> Response {
    let book = match persons(shelf, &humans, &headers, &caller) {
        Ok(book) => book,
        Err(refusal) => return refusal,
    };
    let lights = match steps(&hub, wish.lights.as_deref().unwrap_or_default()) {
        Ok(lights) => lights,
        Err(refusal) => return refusal,
    };
    let name = wish.name.unwrap_or_default().trim().to_owned();
    save(book, move |data| {
        data.scenes.push(Scene {
            id: id_for(&name, data),
            name,
            icon: wish.icon,
            cycle: false,
            lights,
        });
        Ok(())
    })
    .await
}

async fn change(
    State(hub): State<Hub>,
    Extension(shelf): Extension<Shelf>,
    Extension(humans): Extension<Arc<Sessions>>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    Json(wish): Json<Wish>,
) -> Response {
    let book = match persons(shelf, &humans, &headers, &caller) {
        Ok(book) => book,
        Err(refusal) => return refusal,
    };
    if !book.data().scenes.iter().any(|s| s.id == id) {
        return unknown();
    }
    let lights = match wish.lights.as_deref() {
        None => None,
        Some(wanted) => match steps(&hub, wanted) {
            Ok(lights) => Some(lights),
            Err(refusal) => return refusal,
        },
    };
    save(book, move |data| {
        if let Some(scene) = data.scenes.iter_mut().find(|s| s.id == id) {
            if let Some(name) = wish.name {
                name.trim().clone_into(&mut scene.name);
            }
            if wish.icon.is_some() {
                scene.icon = wish.icon;
            }
            if let Some(lights) = lights {
                scene.lights = lights;
            }
        }
        Ok(())
    })
    .await
}

async fn remove(
    Extension(shelf): Extension<Shelf>,
    Extension(humans): Extension<Arc<Sessions>>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
) -> Response {
    let book = match persons(shelf, &humans, &headers, &caller) {
        Ok(book) => book,
        Err(refusal) => return refusal,
    };
    if !book.data().scenes.iter().any(|s| s.id == id) {
        return unknown();
    }
    save(book, move |data| {
        data.scenes.retain(|s| s.id != id);
        Ok(())
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Follow {
    /// The lights that follow the day; none: no rhythm.
    lights: Vec<DeviceId>,
}

async fn rhythm(
    State(hub): State<Hub>,
    Extension(shelf): Extension<Shelf>,
    Extension(humans): Extension<Arc<Sessions>>,
    caller: Caller,
    headers: HeaderMap,
    Json(follow): Json<Follow>,
) -> Response {
    let book = match persons(shelf, &humans, &headers, &caller) {
        Ok(book) => book,
        Err(refusal) => return refusal,
    };
    if let Err(refusal) = steps(&hub, &follow.lights) {
        return refusal;
    }
    save(book, move |data| {
        let curve = data
            .rhythm
            .take()
            .map_or_else(moli_scenes::rhythm::default_curve, |r| r.curve);
        data.rhythm = (!follow.lights.is_empty()).then(|| Rhythm {
            lights: follow.lights.iter().map(ToString::to_string).collect(),
            curve,
        });
        Ok(())
    })
    .await
}

async fn save(
    book: Book,
    change: impl FnOnce(&mut Data) -> Result<(), String> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(move || book.update(change)).await {
        Ok(Ok(data)) => Json(&*data).into_response(),
        Ok(Err(Ok(why))) => error(StatusCode::UNPROCESSABLE_ENTITY, &why),
        Ok(Err(Err(e))) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}")),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}
