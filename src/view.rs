//! The project view: the directory scenarios run in.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::config::Config;

/// The `[files]` entries as absolute sources by destination, plus `prova.toml`.
/// A missing source is an error when `strict` and is left out otherwise (`check` and `list` run before build output exists).
pub fn sources(
    cfg: &Config,
    root: &Path,
    config_path: &Path,
    strict: bool,
) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    for (dest, src) in &cfg.files {
        let abs = root.join(src);
        if !abs.exists() {
            if strict {
                bail!("files.{dest}: {} does not exist", src.display());
            }
            continue;
        }
        out.push((dest.clone(), abs));
    }
    out.push(("prova.toml".to_string(), config_path.to_path_buf()));
    Ok(out)
}

/// Build `dir` as symlinks to the sources, replacing whatever was there.
pub fn build(
    cfg: &Config,
    root: &Path,
    config_path: &Path,
    dir: &Path,
    strict: bool,
) -> Result<()> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).with_context(|| dir.display().to_string())?;
    }
    std::fs::create_dir_all(dir)?;
    for (dest, src) in sources(cfg, root, config_path, strict)? {
        let link = dir.join(&dest);
        if let Some(parent) = link.parent() {
            std::fs::create_dir_all(parent)?;
        }
        symlink(&src, &link).with_context(|| format!("link {}", link.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use forgeconf::{FileFormat, from_str};

    #[test]
    fn missing_sources_fail_only_when_strict() {
        let dir = std::env::temp_dir().join(format!("prova-view-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("prova.toml"), "").unwrap();
        let cfg = from_str::<Config>(
            "[project]\nname = \"p\"\n[files]\nbin = \"target/none\"\n",
            FileFormat::Toml,
        )
        .unwrap();
        let view = dir.join("view");
        let err = build(&cfg, &dir, &dir.join("prova.toml"), &view, true).unwrap_err();
        assert_eq!(err.to_string(), "files.bin: target/none does not exist");
        build(&cfg, &dir, &dir.join("prova.toml"), &view, false).unwrap();
        assert!(view.join("prova.toml").exists() && !view.join("bin").exists());
    }
}
