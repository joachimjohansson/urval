//! Urvals kärna: katalog och importmotor (se docs/SPEC.md i repots rot).
pub mod boxcom;
pub mod cache;
pub mod codes;
pub mod copy;
pub mod db;
pub mod dest;
pub mod dng;
pub mod dropbox;
pub mod exiftool;
pub mod export;
pub mod fetch;
pub mod fields;
pub mod gdrive;
pub mod geo;
pub mod import;
pub mod legacy;
pub mod live;
pub mod look;
pub mod meta;
pub mod oauth;
pub mod onedrive;
pub mod preview;
pub mod profile;
pub mod query;
pub mod rename;
pub mod queue;
pub mod sched;
pub mod sharp;
pub mod social;
pub mod transfer;
pub mod video;
pub mod volume;
pub mod watermark;
pub mod xmp;

/// Samma rusqlite-version som kärnan använder, för appar som håller en katalogkoppling öppen.
pub use rusqlite;
