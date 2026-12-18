//! Existing machines reached over SSH.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use anyhow::{Result, bail};

use super::{check_node_names, write_private};
use crate::config::SshLab;
use crate::nodes::{Node, Nodes};

/// Write the key and known hosts, check that every node answers, and describe the nodes.
pub fn up(lab_name: &str, lab: &SshLab, out: &Path) -> Result<Nodes> {
    check_node_names(lab_name, lab.nodes.keys())?;
    let Ok(mut key) = std::env::var(&lab.key_env) else {
        bail!("lab {lab_name}: env {} is not set", lab.key_env);
    };
    if !key.ends_with('\n') {
        key.push('\n');
    }
    let dir = out.join("lab");
    std::fs::create_dir_all(&dir)?;
    let key_path = dir.join("key");
    write_private(&key_path, &key)?;
    let known = dir.join("known_hosts");
    let hosts: String = lab
        .nodes
        .values()
        .map(|n| match n.ssh_port {
            22 => format!("{} {}\n", n.host, n.host_key),
            port => format!("[{}]:{port} {}\n", n.host, n.host_key),
        })
        .collect();
    std::fs::write(&known, hosts)?;

    let ssh_opts: Vec<String> = [
        "-i".to_string(),
        key_path.display().to_string(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        format!("UserKnownHostsFile={}", known.display()),
        "-o".into(),
        "StrictHostKeyChecking=yes".into(),
    ]
    .to_vec();

    let mut nodes = BTreeMap::new();
    for (name, n) in &lab.nodes {
        let o = Command::new("ssh")
            .args(&ssh_opts)
            .args([
                "-o",
                "ConnectTimeout=30",
                "-p",
                &n.ssh_port.to_string(),
                &format!("{}@{}", n.user, n.host),
                "true",
            ])
            .output()?;
        if !o.status.success() {
            let line = String::from_utf8_lossy(&o.stderr)
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            bail!("node {name}: ssh failed: {line}");
        }
        nodes.insert(
            name.clone(),
            Node {
                user: n.user.clone(),
                host: n.host.clone(),
                ssh_port: n.ssh_port,
                ip: n.ip.clone(),
                ports: BTreeMap::new(),
            },
        );
    }
    Ok(Nodes { ssh_opts, nodes })
}
