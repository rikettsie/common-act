//! Common Act: a web application that helps the co-owners of a French
//! condominium decide together and follow their decisions through.

pub mod admin;
pub mod app;
pub(crate) mod assets;
pub mod auth;
pub mod config;
pub(crate) mod contacts;
pub(crate) mod cs;
pub mod database;
pub(crate) mod decisions;
pub mod domain;
pub mod error;
pub mod feedback;
pub(crate) mod gdpr;
pub mod healthcheck;
pub mod history;
pub mod household;
pub mod invitations;
pub mod jobs;
pub(crate) mod layout;
pub mod links;
pub mod lots;
pub mod mail;
pub mod monitoring;
pub(crate) mod platform;
pub(crate) mod polls;
pub(crate) mod privacy;
pub mod routing;
pub mod security;
pub(crate) mod settings;
pub mod shutdown;
pub mod storage;
pub mod subjects;
pub mod telemetry;
