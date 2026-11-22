//! Fotourvals kärna: katalog och importmotor (steg 1 i docs/SPEC.md i spike-viewer).
pub mod cache;
pub mod copy;
pub mod db;
pub mod import;
pub mod meta;
pub mod preview;
pub mod query;
pub mod sched;
pub mod volume;

/// Samma rusqlite-version som kärnan använder, för appar som håller en katalogkoppling öppen.
pub use rusqlite;
