//! Static files (stylesheet, fonts), built into the binary so a release is
//! one image. They are served under `/static/<version>/…`: the path changes
//! with each release, so browsers may cache them for a year.

use axum::extract::Path;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};

use crate::app::APP_VERSION;
use crate::error::AppError;

struct Asset {
    path: &'static str,
    content_type: &'static str,
    bytes: &'static [u8],
}

const ASSETS: [Asset; 4] = [
    Asset {
        path: "app.css",
        content_type: "text/css; charset=utf-8",
        bytes: include_bytes!("../static/app.css"),
    },
    Asset {
        path: "fonts/atkinson-hyperlegible-400.woff2",
        content_type: "font/woff2",
        bytes: include_bytes!("../static/fonts/atkinson-hyperlegible-400.woff2"),
    },
    Asset {
        path: "fonts/atkinson-hyperlegible-700.woff2",
        content_type: "font/woff2",
        bytes: include_bytes!("../static/fonts/atkinson-hyperlegible-700.woff2"),
    },
    Asset {
        path: "fonts/lexend-600.woff2",
        content_type: "font/woff2",
        bytes: include_bytes!("../static/fonts/lexend-600.woff2"),
    },
];

/// `GET /static/{version}/{*path}`: a file of this release; anything else,
/// including another release's version, is not found.
pub(crate) async fn static_file(
    Path((version, path)): Path<(String, String)>,
) -> Result<Response, AppError> {
    if version != APP_VERSION {
        return Err(AppError::NotFound);
    }
    let asset = ASSETS
        .iter()
        .find(|asset| asset.path == path)
        .ok_or(AppError::NotFound)?;
    Ok((
        [
            (CONTENT_TYPE, asset.content_type),
            (CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        asset.bytes,
    )
        .into_response())
}
