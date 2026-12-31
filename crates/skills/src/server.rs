//! `/api/skills` and `/api/skill`.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    extract::{Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;

use crate::inventory::{Skill, inventory};

struct App {
    home: PathBuf,
    /// The last listing. `/api/skill` looks up ids in it.
    skills: Mutex<Vec<Skill>>,
}

#[derive(Serialize)]
struct Row<'a> {
    id: usize,
    #[serde(flatten)]
    skill: &'a Skill,
}

/// In the extensions of a request whose Host the server around this router has checked itself.
#[derive(Clone)]
pub struct HostChecked;

/// The skills endpoints for the current user's home folder.
pub fn router() -> Router {
    router_for(std::env::home_dir().expect("no home folder"))
}

/// The skills endpoints for the skills under `home`.
pub fn router_for(home: PathBuf) -> Router {
    Router::new()
        .route("/api/skills", get(all))
        .route("/api/skill", get(one))
        .route_layer(middleware::from_fn(local_only))
        .with_state(Arc::new(App {
            home,
            skills: Mutex::default(),
        }))
}

/// The Host check stops a web page from reaching this through DNS rebinding.
/// The port is not known here, so any port passes.
async fn local_only(headers: HeaderMap, request: Request, next: Next) -> Response {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let local = host
        .and_then(|h| h.split_once(':'))
        .is_some_and(|(name, port)| {
            (name == "127.0.0.1" || name == "localhost") && port.parse::<u16>().is_ok()
        });
    if !local && request.extensions().get::<HostChecked>().is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

async fn all(State(app): State<Arc<App>>) -> Response {
    let scan = tokio::task::spawn_blocking(move || {
        let found = inventory(&app.home);
        let rows: Vec<Row> = found
            .iter()
            .enumerate()
            .map(|(id, skill)| Row { id, skill })
            .collect();
        let body = serde_json::to_string(&rows);
        *app.skills.lock().unwrap_or_else(|e| e.into_inner()) = found;
        body
    });
    match scan.await {
        Ok(Ok(body)) => (
            [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
            body,
        )
            .into_response(),
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Looked up by id, never by path, so only listed SKILL.md files can be read.
async fn one(State(app): State<Arc<App>>, Query(query): Query<Vec<(String, String)>>) -> Response {
    let id = query
        .iter()
        .find(|(key, _)| key == "id")
        .map(|(_, value)| value);
    let file = id.and_then(|id| {
        // Only the exact decimal form, like a JavaScript array index.
        let index: usize = id.parse().ok().filter(|n: &usize| n.to_string() == *id)?;
        let skills = app.skills.lock().unwrap_or_else(|e| e.into_inner());
        skills.get(index).map(|s| s.file.clone())
    });
    match file.map(std::fs::read) {
        Some(Ok(text)) => {
            ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}
