#[cfg(target_os = "windows")]
pub mod win32;
#[cfg(target_os = "windows")]
pub use win32::Win32Backend as HostBackend;

#[cfg(target_os = "macos")]
pub mod macos_stub;
#[cfg(target_os = "macos")]
pub use macos_stub::MacOsStubBackend as HostBackend;

#[cfg(target_os = "linux")]
pub mod linux_stub;
#[cfg(target_os = "linux")]
pub use linux_stub::LinuxStubBackend as HostBackend;

/// Constructs the active OS backend cleanly across unit-struct stubs and stateful desktop backends.
#[allow(clippy::default_constructed_unit_structs)]
pub fn create_host_backend() -> HostBackend {
    HostBackend::default()
}
