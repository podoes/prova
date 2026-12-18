//! NixOS test-driver labs: project nodes plus a runner VM named `prova` that runs the scenarios.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::json;

use super::{require_kvm, write_private};
use crate::config::{Config, Lab, NixosLab};
use crate::report::Report;
use crate::view;

const LAB_NIX: &str = include_str!("../../nix/lab.nix");
const DRIVER_PY: &str = include_str!("../../nix/driver.py");

/// What the runner VM is told to run.
pub struct Plan<'a> {
    pub lab_name: &'a str,
    pub only: &'a [String],
    pub require_secrets: bool,
    pub env: BTreeMap<String, String>,
    pub commit: &'a str,
    pub run_id: &'a str,
    pub started_at: &'a str,
}

/// Build the driver, run it, and collect the report the runner VM wrote.
#[allow(clippy::too_many_arguments)]
pub fn run(
    cfg: &Config,
    lab: &Lab,
    nixos: &NixosLab,
    root: &Path,
    config_path: &Path,
    out: &Path,
    plan: &Plan<'_>,
    interactive: bool,
) -> Result<Report> {
    let lab_name = plan.lab_name;
    require_kvm(lab_name)?;
    let dir = out.join("lab");
    std::fs::create_dir_all(&dir)?;

    let abs = |p: &Path| root.join(p).display().to_string();
    let files: BTreeMap<String, String> = view::sources(cfg, root, config_path, true)?
        .into_iter()
        .map(|(dest, src)| (dest, src.display().to_string()))
        .collect();
    let nix_args: BTreeMap<String, String> = nixos
        .nix_args
        .iter()
        .map(|(k, p)| (k.clone(), abs(p)))
        .collect();
    for (k, p) in &nix_args {
        if !Path::new(p).exists() {
            bail!("lab {lab_name}: nix_args.{k}: {p} does not exist");
        }
    }
    let config = json!({
        "lab": lab_name,
        "nodes_file": abs(&nixos.nodes),
        "nixpkgs": { "url": nixos.nixpkgs.url, "sha256": nixos.nixpkgs.sha256 },
        "nix_args": nix_args,
        "packages": nixos.packages,
        "driver_memory_mb": nixos.driver_memory_mb,
        "files": files,
        "prova_bin": std::env::current_exe()?.display().to_string(),
        "setup": lab.setup,
        "teardown": lab.teardown,
    });
    std::fs::write(
        dir.join("config.json"),
        serde_json::to_string_pretty(&config)?,
    )?;
    std::fs::write(dir.join("lab.nix"), LAB_NIX)?;
    std::fs::write(dir.join("driver.py"), DRIVER_PY)?;
    let plan_json = json!({
        "lab": plan.lab_name,
        "only": plan.only,
        "require_secrets": plan.require_secrets,
        "env": plan.env,
        "commit": plan.commit,
        "run_id": plan.run_id,
        "started_at": plan.started_at,
    });
    write_private(&dir.join("plan.json"), &serde_json::to_string(&plan_json)?)?;

    let attr = if interactive {
        "driverInteractive"
    } else {
        "driver"
    };
    let result = dir.join("result");
    let st = Command::new("nix-build")
        .arg(dir.join("lab.nix"))
        .args(["-A", attr, "-o"])
        .arg(&result)
        .status()
        .context("run nix-build")?;
    if !st.success() {
        bail!("nix-build of the lab driver failed");
    }
    let vm_dir = out.join("vm");
    let _ = std::fs::remove_dir_all(&vm_dir);
    std::fs::create_dir_all(&vm_dir)?;
    let driver = result.join("bin/nixos-test-driver");
    // The driver keeps its shared exchange directory in XDG_RUNTIME_DIR and reuses what it finds there.
    let scratch = std::env::temp_dir().join(format!("prova-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch)?;
    let st = Command::new(&driver)
        .env("XDG_RUNTIME_DIR", &scratch)
        .arg("--output_directory")
        .arg(&vm_dir)
        .env("PROVA_LAB_DIR", &dir)
        .status()
        .with_context(|| driver.display().to_string())?;
    let _ = st;
    let _ = std::fs::remove_dir_all(&scratch);
    let prova_out = vm_dir.join("prova-out");
    if prova_out.is_dir() {
        copy_dir(&prova_out, out)?;
    }
    if !out.join("report.json").exists() {
        bail!("the driver produced no report; see {}", vm_dir.display());
    }
    Report::read(out)
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            std::fs::create_dir_all(&dest)?;
            copy_dir(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(())
}
