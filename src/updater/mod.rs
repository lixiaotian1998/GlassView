pub mod apply;
pub mod manifest;
pub mod verify;
pub mod winhttp;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/lixiaotian1998/GlassView/releases/latest/download/latest.json";

/// OS build number from `ntdll!RtlGetVersion` (the only version API not subject to the
/// compatibility manifest). Returns 0 when unavailable.
pub fn windows_build_number() -> u32 {
    #[repr(C)]
    struct OsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd: [u16; 128],
    }
    unsafe {
        let Ok(ntdll) =
            windows::Win32::System::LibraryLoader::GetModuleHandleW(windows::core::w!("ntdll.dll"))
        else {
            return 0;
        };
        let Some(proc) = windows::Win32::System::LibraryLoader::GetProcAddress(
            ntdll,
            windows::core::s!("RtlGetVersion"),
        ) else {
            return 0;
        };
        let rtl_get_version: unsafe extern "system" fn(*mut OsVersionInfoW) -> i32 =
            std::mem::transmute(proc);
        let mut info: OsVersionInfoW = std::mem::zeroed();
        info.size = std::mem::size_of::<OsVersionInfoW>() as u32;
        if rtl_get_version(&mut info) == 0 {
            info.build
        } else {
            0
        }
    }
}
