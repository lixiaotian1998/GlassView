pub mod apply;
pub mod manifest;
pub mod verify;
pub mod winhttp;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/lixiaotian1998/GlassView/releases/latest/download/latest.json";
