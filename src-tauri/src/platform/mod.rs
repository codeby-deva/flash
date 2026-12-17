//! Desktop input and system state. Only macOS is ported so far; other
//! systems compile, but every input reports that it isn't available yet.

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::*;

#[cfg(not(target_os = "macos"))]
mod other;
#[cfg(not(target_os = "macos"))]
pub use other::*;
