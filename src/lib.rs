#![forbid(unsafe_code)]

pub mod app;
#[cfg(all(target_os = "linux", feature = "scsi-audio"))]
mod audio;
pub mod cli;
pub mod doctor;
pub mod event;
pub mod flight_recorder;
pub mod flight_runtime;
pub mod generated;
pub mod ingestion;
pub mod model;
pub mod recording;
pub mod render;
pub mod source;
pub mod terminal;
pub mod trigger;
pub mod view;
