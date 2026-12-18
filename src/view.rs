//! The project view: the directory scenarios run in.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::config::Config;

/// The `[files]` entries as absolute sources by destination, plus `prova.toml`.
pub fn sources(cfg: &Config, root: &Path, config_path: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    for (dest, src) in &cfg.files {
        let abs = root.join(src);
        if !abs.exists() {
            bail!("files.{dest}: {} does not exist", src.display());
        }
        out.push((dest.clone(), abs));
    }
    out.push(("prova.toml".to_string(), config_path.to_path_buf()));
    Ok(out)
}

/// Build `dir` as symlinks to the sources, replacing whatever was there.
pub fn build(cfg: &Config, root: &Path, config_path: &Path, dir: &Path) -> Result<()> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).with_context(|| dir.display().to_string())?;
    }
    std::fs::create_dir_all(dir)?;
    for (dest, src) in sources(cfg, root, config_path)? {
        let link = dir.join(&dest);
        if let Some(parent) = link.parent() {
            std::fs::create_dir_all(parent)?;
        }
        symlink(&src, &link).with_context(|| format!("link {}", link.display()))?;
    }
    Ok(())
}
