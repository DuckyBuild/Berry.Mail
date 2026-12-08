use super::ApiError;
use axum::{
    Router,
    extract::Path,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../frontend/dist"]
struct Dashboard;

fn asset(path: &str, mime: &'static str) -> Response {
    let Some(file) = Dashboard::get(path) else {
        return ApiError(StatusCode::NOT_FOUND, "not_found").into_response();
    };
    ([(header::CONTENT_TYPE,mime),(header::CONTENT_SECURITY_POLICY,"default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; connect-src 'self'; img-src 'self'; frame-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'")],file.data.into_owned()).into_response()
}

async fn dashboard() -> Response {
    asset("index.html", "text/html; charset=utf-8")
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/", get(dashboard))
        .route("/dashboard", get(dashboard))
        .route("/dashboard/", get(dashboard))
        .route(
            "/assets/{name}",
            get(|Path(name): Path<String>| async move {
                let mime = if name.ends_with(".js") {
                    "text/javascript; charset=utf-8"
                } else if name.ends_with(".css") {
                    "text/css; charset=utf-8"
                } else if name.ends_with(".woff2") {
                    "font/woff2"
                } else if name == "D2Coding-OFL.txt" {
                    "text/plain; charset=utf-8"
                } else if name.ends_with(".png") {
                    "image/png"
                } else {
                    return ApiError(StatusCode::NOT_FOUND, "not_found").into_response();
                };
                asset(&format!("assets/{name}"), mime)
            }),
        )
}
