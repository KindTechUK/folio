//! Spike S8's bench and probes share the app prototype's own code, so what is
//! measured here is what the prototype runs.

#[path = "../../../app/src-tauri/src/call_capture/align.rs"]
pub mod align;
#[path = "../../../app/src-tauri/src/call_capture/dedup.rs"]
pub mod dedup;
#[path = "../../../app/src-tauri/src/call_capture/echo.rs"]
pub mod echo;
