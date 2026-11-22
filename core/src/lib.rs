//! Fotourvals kärna: katalog och importmotor (se docs/SPEC.md i repots rot).
pub mod cache;
pub mod copy;
pub mod db;
pub mod exiftool;
pub mod export;
pub mod fields;
pub mod import;
pub mod meta;
pub mod preview;
pub mod profile;
pub mod query;
pub mod rename;
pub mod sched;
pub mod video;
pub mod volume;
pub mod xmp;

/// Samma rusqlite-version som kärnan använder, för appar som håller en katalogkoppling öppen.
pub use rusqlite;
