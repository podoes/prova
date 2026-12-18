//! Providers: where scenarios get their nodes.

use std::net::TcpListener;
use std::path::Path;

use anyhow::{Result, bail};

pub mod cloud_image;
pub mod nixos;
pub mod ssh;

/// Dropping the guard brings the nodes down.
pub type Guard = Box<dyn std::any::Any>;

/// Fail unless `/dev/kvm` is writable.
pub fn require_kvm(lab: &str) -> Result<()> {
    if std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .is_err()
    {
        bail!("lab {lab} needs a writable /dev/kvm");
    }
    Ok(())
}

/// The node name `prova` belongs to the runner VM of nixos labs.
pub fn check_node_names<'a>(lab: &str, names: impl IntoIterator<Item = &'a String>) -> Result<()> {
    if names.into_iter().any(|n| n == "prova") {
        bail!("lab {lab}: node name prova is reserved");
    }
    Ok(())
}

/// A currently free TCP port on loopback.
pub fn free_port() -> Result<u16> {
    Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

/// Write `text` to `path` readable by the owner only.
pub fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(text.as_bytes())?;
    Ok(())
}
