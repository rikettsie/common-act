//! Subjects: what co-owners propose, discuss and decide (`decisions.md`,
//! « Subjects »). This module covers proposing a subject, seeing it, and
//! the start of its lifecycle: `pending` → `open` by one CS member, or
//! `withdrawn` by its author.

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};

use crate::app::AppState;

pub(crate) mod attachments;
pub(crate) mod comments;
pub(crate) mod create;
pub mod digest;
pub(crate) mod edit;
pub(crate) mod ending;
pub(crate) mod handoff;
pub(crate) mod history;
pub(crate) mod list;
pub mod notify;
pub(crate) mod outside;
pub(crate) mod participants;
pub(crate) mod permalink;
pub(crate) mod rich_text;
pub(crate) mod syndic_access;
pub(crate) mod syndic_link;
pub mod syndic_notify;
pub(crate) mod tags;
pub(crate) mod timeline;
pub(crate) mod view;
pub(crate) mod workflow;

/// The subject routes.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/subjects", get(list::subject_list))
        .route(
            "/subjects/new",
            get(create::new_subject_form).post(create::create_subject),
        )
        .route("/subjects/{subject_id}", get(view::subject_page))
        .route(
            "/subjects/{subject_id}/comments",
            post(comments::add_comment)
                .layer(DefaultBodyLimit::max(attachments::MAX_REQUEST_BYTES)),
        )
        .route(
            "/subjects/{subject_id}/comments/{comment_id}/edit",
            get(comments::edit_comment_form).post(comments::edit_comment),
        )
        .route(
            "/subjects/{subject_id}/comments/{comment_id}/delete",
            post(comments::delete_comment),
        )
        .route(
            "/subjects/{subject_id}/comments/{comment_id}/hide",
            post(comments::hide_comment),
        )
        .route(
            "/subjects/{subject_id}/syndic-response",
            post(comments::record_syndic_response),
        )
        .route(
            "/subjects/{subject_id}/edit",
            get(edit::edit_subject_form).post(edit::edit_subject),
        )
        .route(
            "/subjects/{subject_id}/validate",
            post(workflow::validate_subject),
        )
        .route(
            "/subjects/{subject_id}/withdraw",
            post(workflow::withdraw_subject),
        )
        .route("/files/{file_id}", get(attachments::download))
        .route(
            "/files/{file_id}/delete",
            post(attachments::delete_attachment),
        )
        .route("/subjects/{subject_id}/close", post(ending::close_subject))
        .route(
            "/subjects/{subject_id}/permalink",
            post(permalink::manage_permalink),
        )
        .route("/p/{token}", get(permalink::permalink_page))
        .route("/subjects/{subject_id}/handoff", post(handoff::hand_over))
        .route(
            "/subjects/{subject_id}/handoff/past",
            get(handoff::past_handoff_form).post(handoff::record_past_handoff),
        )
        .route(
            "/subjects/{subject_id}/outside-decision",
            get(outside::record_form).post(outside::record),
        )
        .route(
            "/subjects/{subject_id}/outside-decision/done",
            get(outside::done_form).post(outside::record_done),
        )
        .route(
            "/subjects/{subject_id}/show-to-syndic",
            post(syndic_access::show_to_syndic),
        )
        .route(
            "/subjects/{subject_id}/syndic-thread",
            post(syndic_access::post_to_syndic_thread)
                .layer(DefaultBodyLimit::max(attachments::MAX_REQUEST_BYTES)),
        )
        .route(
            "/subjects/{subject_id}/syndic-step",
            post(syndic_access::syndic_step),
        )
        .route(
            "/subjects/{subject_id}/syndic-status",
            post(handoff::record_for_syndic),
        )
        .route(
            "/syndic/{token}",
            get(syndic_link::syndic_link_page).post(syndic_link::syndic_link_step),
        )
        .route(
            "/subjects/{subject_id}/reopen",
            post(ending::reopen_subject),
        )
        .route(
            "/subjects/{subject_id}/abandon",
            post(ending::propose_abandonment),
        )
        .route(
            "/subjects/{subject_id}/abandon/vote",
            post(ending::decide_abandonment),
        )
        .route(
            "/subjects/{subject_id}/participants",
            post(participants::add_participants),
        )
        .route("/subjects/{subject_id}/tags", post(tags::add_tag))
        .route(
            "/subjects/{subject_id}/tags/{tag_id}/remove",
            post(tags::remove_tag),
        )
}
