//! Static files (stylesheet, script, fonts, logo), built into the binary so a release is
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

const ASSETS: [Asset; 10] = [
    Asset {
        path: "app.css",
        content_type: "text/css; charset=utf-8",
        bytes: include_bytes!("../static/app.css"),
    },
    Asset {
        path: "js/htmx.min.js",
        content_type: "text/javascript; charset=utf-8",
        bytes: include_bytes!("../static/js/htmx.min.js"),
    },
    Asset {
        path: "js/forms.js",
        content_type: "text/javascript; charset=utf-8",
        bytes: include_bytes!("../static/js/forms.js"),
    },
    Asset {
        path: "fonts/lexend-600.woff2",
        content_type: "font/woff2",
        bytes: include_bytes!("../static/fonts/lexend-600.woff2"),
    },
    Asset {
        path: "brand/logo.svg",
        content_type: "image/svg+xml",
        bytes: include_bytes!("../static/brand/logo.svg"),
    },
    Asset {
        path: "brand/logo-dark.svg",
        content_type: "image/svg+xml",
        bytes: include_bytes!("../static/brand/logo-dark.svg"),
    },
    Asset {
        path: "brand/logo-line.svg",
        content_type: "image/svg+xml",
        bytes: include_bytes!("../static/brand/logo-line.svg"),
    },
    Asset {
        path: "brand/favicon.svg",
        content_type: "image/svg+xml",
        bytes: include_bytes!("../static/brand/favicon.svg"),
    },
    Asset {
        path: "brand/favicon-32.png",
        content_type: "image/png",
        bytes: include_bytes!("../static/brand/favicon-32.png"),
    },
    Asset {
        path: "brand/apple-touch-icon.png",
        content_type: "image/png",
        bytes: include_bytes!("../static/brand/apple-touch-icon.png"),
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::ASSETS;

    /// Paths passed to `layout.asset("…")` in the templates.
    fn asset_paths_in(template: &str) -> Vec<&str> {
        template
            .split("asset(\"")
            .skip(1)
            .filter_map(|rest| rest.split_once('"').map(|(path, _)| path))
            .collect()
    }

    #[test]
    fn every_asset_a_template_asks_for_is_served() {
        let templates = [
            include_str!("../templates/base.html"),
            include_str!("../templates/brand.html"),
        ];
        let asked: Vec<&str> = templates.iter().flat_map(|t| asset_paths_in(t)).collect();
        assert_ne!(asked, Vec::<&str>::new());
        for path in asked {
            assert!(
                ASSETS.iter().any(|asset| asset.path == path),
                "{path} is not served"
            );
        }
    }

    const STYLESHEET: &str = include_str!("../static/app.css");

    /// `--name: light-dark(#light, #dark);` declarations of the stylesheet.
    fn colours() -> HashMap<String, (String, String)> {
        STYLESHEET
            .lines()
            .filter_map(|line| {
                let (name, value) = line.trim().split_once(": light-dark(")?;
                let (light, dark) = value.trim_end_matches(");").split_once(", ")?;
                Some((
                    name.trim_start_matches("--").to_owned(),
                    (light.to_owned(), dark.to_owned()),
                ))
            })
            .collect()
    }

    fn luminance(hex: &str) -> f64 {
        let channel = |index: usize| {
            let value = f64::from(u8::from_str_radix(&hex[index..index + 2], 16).unwrap()) / 255.0;
            if value <= 0.039_28 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
    }

    fn contrast(first: &str, second: &str) -> f64 {
        let (a, b) = (luminance(first), luminance(second));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn check(pairs: &[(&str, &str)], minimum: f64) {
        let colours = colours();
        for (foreground, background) in pairs {
            let (fg, bg) = (&colours[*foreground], &colours[*background]);
            for (theme, fg, bg) in [("light", &fg.0, &bg.0), ("dark", &fg.1, &bg.1)] {
                let ratio = contrast(fg, bg);
                assert!(
                    ratio >= minimum,
                    "{foreground} on {background} ({theme}): {ratio:.2} < {minimum}"
                );
            }
        }
    }

    #[test]
    fn text_colours_meet_wcag_aa_in_both_themes() {
        check(
            &[
                ("ink", "bg"),
                ("ink", "card"),
                ("soft", "bg"),
                ("soft", "card"),
                ("accent", "bg"),
                ("accent", "card"),
                ("on-accent", "accent"),
                ("alert-ink", "alert-bg"),
                ("wait-ink", "wait-bg"),
                ("open-ink", "open-bg"),
                ("poll-ink", "poll-bg"),
                ("done-ink", "done-bg"),
            ],
            4.5,
        );
    }

    #[test]
    fn vote_bars_stand_out_from_the_card() {
        check(&[("yes", "card"), ("no", "card")], 3.0);
    }

    #[test]
    fn every_colour_has_a_light_and_a_dark_value() {
        assert!(colours().len() >= 20, "{:?}", colours().keys());
    }
}
