//! VeloGuardOS hardware plan (veloguard-hwplan): what this machine needs from
//! the driver and firmware packages on the disc — offline, from sysfs, the
//! kernel's module index and pacman's local database. The installer keeps only
//! that; the installed system uses the same plan when hardware changes.
//! (c) VeloGuardOS — IVELINYTBG1

pub mod glob;
pub mod kmod;
pub mod pacdb;
pub mod plan;
pub mod probe;

#[cfg(test)]
pub(crate) fn tmpdir(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!("{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}
