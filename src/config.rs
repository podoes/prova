//! The `prova.toml` schema. Every key is documented here and the docs feed `prova schema`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use forgeconf::{ConfigError, ConfigFile, Loader};

/// Everything a project declares in `prova.toml`.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct Config {
    /// Project identity and the source files every change must be mapped for.
    pub project: Project,
    /// The project view scenarios run in: destination name mapped to a source path relative to the repo root.
    #[config(default)]
    pub files: BTreeMap<String, PathBuf>,
    /// Features of the project and how each one is proven.
    #[config(default)]
    pub feature: Vec<Feature>,
    /// Single scenarios.
    #[config(default)]
    pub scenario: Vec<ScenarioDecl>,
    /// Sets of scenarios found by a discovery command.
    #[config(default)]
    pub scenario_set: Vec<ScenarioSet>,
    /// Labs: where scenarios run, by lab name.
    #[config(default)]
    pub lab: BTreeMap<String, Lab>,
}

/// Project identity and source globs.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct Project {
    /// Project name, written to the report.
    pub name: String,
    /// Globs of source files that every change must be mapped to a feature for.
    #[config(default)]
    pub code: Vec<String>,
    /// Globs of files that no feature needs to own.
    #[config(default)]
    pub unmapped: Vec<String>,
    /// GitHub repository (`owner/name`) holding the issues that `unproven` and `failing` entries cite. When set, `prova check` fails for an entry whose issue is closed or missing. Default: not checked.
    #[config(validate = valid_repo)]
    pub issues: Option<String>,
}

/// One user-visible capability and the proof that it works.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct Feature {
    /// Unique id matching [a-z0-9._-]+.
    #[config(validate = valid_id)]
    pub id: String,
    /// One-line description of what the feature does for a user.
    #[allow(dead_code, reason = "read by people and tools, not by prova")]
    pub title: String,
    /// Documentation file for the feature; must exist.
    pub doc: PathBuf,
    /// Globs of the source files that implement the feature.
    #[config(default)]
    pub paths: Vec<String>,
    /// Ids of the scenarios that prove the feature.
    #[config(default)]
    pub scenarios: Vec<String>,
    /// Claims that have no proof yet.
    #[config(default)]
    pub unproven: Vec<Unproven>,
    /// Scenarios that are known to fail: they run and are reported but do not fail the run.
    #[config(default)]
    pub failing: Vec<Failing>,
}

/// A claim with no proof yet, tracked by an issue.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct Unproven {
    /// What is not proven.
    pub what: String,
    /// Number of the issue that tracks it.
    pub issue: u32,
    /// Whether `prova check --release` fails while this entry exists. Default false.
    #[config(default = false)]
    pub blocks_release: bool,
}

/// A scenario with a known failure.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct Failing {
    /// Id of the failing scenario; it must be one of the feature's scenarios.
    pub scenario: String,
    /// Number of the issue that tracks the failure.
    pub issue: u32,
}

/// One scenario: an executable that exits 0 when the behavior holds.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct ScenarioDecl {
    /// Unique id matching [a-z0-9._-]+.
    #[config(validate = valid_id)]
    pub id: String,
    /// Name of the lab the scenario runs in.
    pub lab: String,
    /// Command and arguments; the working directory is the project view.
    pub run: Vec<String>,
    /// Environment variables that must be set, such as secrets. Default none.
    #[config(default)]
    pub needs: Vec<String>,
    /// Seconds before the scenario is killed. Default 600.
    #[config(default = 600)]
    pub timeout_secs: u64,
}

/// A group of scenarios found by running a command.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct ScenarioSet {
    /// Prefix of every scenario id in the set; the id is the prefix followed by the discovered name.
    #[config(validate = valid_id)]
    pub prefix: String,
    /// Name of the lab the scenarios run in.
    pub lab: String,
    /// Command that prints one scenario name per line.
    pub discover: Vec<String>,
    /// Command and arguments; `{name}` is replaced in every element.
    pub run: Vec<String>,
    /// Seconds before a scenario is killed. Default 600.
    #[config(default = 600)]
    pub timeout_secs: u64,
}

/// A place where scenarios run.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct Lab {
    /// Environment for setup, scenarios and teardown. Default none.
    #[config(default)]
    pub env: BTreeMap<String, String>,
    /// Command run once before the scenarios; it may append KEY=VALUE lines to the file in `$PROVA_ENV_OUT`.
    pub setup: Option<Vec<String>>,
    /// Command run once after the scenarios, even when they fail.
    pub teardown: Option<Vec<String>>,
    /// Seconds before setup is killed. Default 1800.
    #[config(default = 1800)]
    pub setup_timeout_secs: u64,
    /// How nodes are provided: a table `nixos`, `cloud-image` or `ssh`, or the string "local".
    pub provider: Provider,
}

/// The kind of lab.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(rename_all = "kebab-case")]
pub enum Provider {
    /// NixOS virtual machines driven by the NixOS test driver; needs /dev/kvm.
    Nixos(NixosLab),
    /// One cloud-image virtual machine started with QEMU; needs /dev/kvm.
    CloudImage(CloudImageLab),
    /// Existing machines reached over SSH.
    Ssh(SshLab),
    /// No nodes; scenarios run on the host.
    Local,
}

/// A NixOS test-driver lab.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct NixosLab {
    /// Nix file taking `{ pkgs, args }` and returning `{ nodes = { <name> = <module>; }; driver ? <module>; }`.
    pub nodes: PathBuf,
    /// The nixpkgs tarball to build the lab from.
    pub nixpkgs: Nixpkgs,
    /// Repo-relative paths handed to the nodes file as store paths, by name. Default none.
    #[config(default)]
    pub nix_args: BTreeMap<String, PathBuf>,
    /// nixpkgs attribute names added to the runner VM. Default none.
    #[config(default)]
    pub packages: Vec<String>,
    /// Memory of the runner VM in MB. Default 1024.
    #[config(default = 1024)]
    pub driver_memory_mb: u32,
}

/// A pinned nixpkgs tarball.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct Nixpkgs {
    /// Tarball URL.
    pub url: String,
    /// Hash printed by `nix-prefetch-url --unpack <url>`.
    pub sha256: String,
}

/// A cloud-image lab.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct CloudImageLab {
    /// Exactly one node, by name.
    pub nodes: BTreeMap<String, ImageNode>,
}

/// A cloud-image machine.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct ImageNode {
    /// URL of the qcow2 image.
    pub image_url: String,
    /// SHA-512 of the image, in hex.
    pub sha512: String,
    /// Memory in MB. Default 2048.
    #[config(default = 2048)]
    pub memory_mb: u32,
    /// Virtual CPUs. Default 2.
    #[config(default = 2)]
    pub cpus: u32,
    /// Disk size in GB. Default 10.
    #[config(default = 10)]
    pub disk_gb: u32,
    /// Guest TCP ports forwarded to free host ports. Default none.
    #[config(default)]
    pub forward: Vec<u16>,
}

/// An SSH lab over existing machines.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct SshLab {
    /// Name of the environment variable that holds the private key text.
    pub key_env: String,
    /// Machines by node name.
    pub nodes: BTreeMap<String, SshNode>,
}

/// An existing machine.
#[derive(Debug, Clone, forgeconf::Config)]
#[config(deny_unknown_fields)]
pub struct SshNode {
    /// Login user.
    pub user: String,
    /// Host name or address to connect to.
    pub host: String,
    /// SSH port. Default 22.
    #[config(default = 22)]
    pub ssh_port: u16,
    /// Address other machines use to reach this node.
    pub ip: String,
    /// The host's public key: `<type> <base64>`.
    pub host_key: String,
}

#[allow(clippy::ptr_arg, reason = "forgeconf passes &FieldType")]
fn valid_repo(s: &Option<String>) -> Result<(), ConfigError> {
    let Some(s) = s else { return Ok(()) };
    let part = |p: &str| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    match s.split_once('/') {
        Some((o, r)) if part(o) && part(r) => Ok(()),
        _ => Err(ConfigError::invalid("must be owner/name")),
    }
}

#[allow(clippy::ptr_arg, reason = "forgeconf passes &FieldType")]
fn valid_id(s: &String) -> Result<(), ConfigError> {
    let ok = !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        });
    if ok {
        Ok(())
    } else {
        Err(ConfigError::invalid("must match [a-z0-9._-]+"))
    }
}

/// Load and validate a `prova.toml`.
pub fn load(path: &Path) -> Result<Config, ConfigError> {
    Loader::<Config>::new().file(ConfigFile::new(path)).load()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_text(text: &str) -> Result<Config, ConfigError> {
        let dir =
            std::env::temp_dir().join(format!("prova-cfg-{}-{}", std::process::id(), text.len()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("prova.toml");
        std::fs::write(&path, text).unwrap();
        load(&path)
    }

    fn json(err: &ConfigError) -> serde_json::Value {
        serde_json::from_str(&err.to_json()).unwrap()
    }

    const BASE: &str = "[project]\nname = \"x\"\n";

    #[test]
    fn hello_example_loads() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/hello/prova.toml");
        load(&path).unwrap();
    }

    #[test]
    fn misspelled_key_has_a_fix() {
        let err = load_text(&format!(
            "{BASE}[[scenario]]\nid = \"a\"\nlab = \"l\"\nrun = [\"true\"]\ntimeout_sec = 5\n"
        ))
        .unwrap_err();
        let v = json(&err);
        let entries = v.as_array().unwrap();
        assert_eq!(entries.len(), 1, "{v}");
        assert!(
            entries[0]["path"].as_str().unwrap().contains("timeout_sec"),
            "{v}"
        );
        assert_eq!(entries[0]["fix"]["with"], "timeout_secs", "{v}");
    }

    #[test]
    fn unknown_key_under_provider() {
        let err = load_text(&format!(
            "{BASE}[lab.vm.provider.nixos]\nnodes = \"n.nix\"\nkey_env = \"X\"\nnixpkgs = {{ url = \"u\", sha256 = \"s\" }}\n"
        ))
        .unwrap_err();
        assert!(err.to_string().contains("key_env"), "{err}");
    }

    #[test]
    fn unknown_provider_lists_choices() {
        // forgeconf lists the variants valid for the form used: units for a string, tables for a table.
        let err = load_text(&format!("{BASE}[lab.vm]\nprovider = \"docker\"\n")).unwrap_err();
        assert_eq!(json(&err)[0]["expected"], serde_json::json!(["local"]));
        let err = load_text(&format!("{BASE}[lab.vm.provider.docker]\nx = 1\n")).unwrap_err();
        let expected = json(&err)[0]["expected"].to_string();
        for name in ["nixos", "cloud-image", "ssh"] {
            assert!(expected.contains(name), "{expected}");
        }
    }

    #[test]
    fn bad_id_is_rejected() {
        let err = load_text(&format!(
            "{BASE}[[feature]]\nid = \"Bad Id\"\ntitle = \"t\"\ndoc = \"d\"\n"
        ))
        .unwrap_err();
        assert!(err.to_string().contains("must match [a-z0-9._-]+"), "{err}");
    }

    #[test]
    fn environment_does_not_override_the_file() {
        let dir = std::env::temp_dir().join(format!("prova-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("prova.toml");
        std::fs::write(&path, BASE).unwrap();
        let cfg = Loader::<Config>::new()
            .file(ConfigFile::new(&path))
            .env_vars([("PROJECT_NAME", "other"), ("NAME", "other")])
            .load()
            .unwrap();
        assert_eq!(cfg.project.name, "x");
    }

    #[test]
    fn committed_schema_is_current() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("prova.schema.json");
        let committed = std::fs::read_to_string(path).unwrap_or_default();
        assert_eq!(
            committed.trim_end(),
            forgeconf::json_schema::<Config>().trim_end(),
            "prova.schema.json is stale; run: cargo run -- schema --json-schema > prova.schema.json"
        );
    }
}
