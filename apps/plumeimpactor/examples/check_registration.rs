use plume_core::{AnisetteConfiguration, auth::anisette_data::AnisetteData};
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    // Explicit test directory. Never load the real account store or access a device.
    let dir = PathBuf::from(std::env::args_os().nth(1).ok_or("missing test directory")?);
    if !dir.is_dir() || dir.join("accounts.json").exists() || dir.join("keys").exists() {
        return Err("use a separate test directory".into());
    }
    let cfg = AnisetteConfiguration::default().set_configuration_path(dir);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let first = rt.block_on(AnisetteData::new(cfg.clone()))?;
    for key in [
        "X-Apple-I-MD-M",
        "X-Apple-I-MD",
        "X-Apple-I-MD-RINFO",
        "X-Mme-Client-Info",
    ] {
        if first.get_header(key)?.is_empty() {
            return Err("empty Anisette field".into());
        }
    }
    println!("New registration and service headers OK");
    let cached = rt.block_on(AnisetteData::new(cfg))?;
    if first.get_header("X-Mme-Device-Id")? != cached.get_header("X-Mme-Device-Id")? {
        return Err("cache reuse failed".into());
    }
    println!("Saved cache accepted a second time");
    Ok(())
}
