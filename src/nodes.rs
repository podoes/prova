//! The nodes contract: what every scenario learns about the machines of its lab.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The content of `$PROVA_NODES`.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Nodes {
    /// Arguments for `ssh` that reach every node.
    pub ssh_opts: Vec<String>,
    /// Nodes by name.
    pub nodes: BTreeMap<String, Node>,
}

/// One machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    /// Login user.
    pub user: String,
    /// Address to connect to.
    pub host: String,
    /// SSH port on `host`.
    pub ssh_port: u16,
    /// Address other machines use.
    pub ip: String,
    /// Guest port to reachable port, for remapped ports only.
    #[serde(default)]
    pub ports: BTreeMap<String, u16>,
}

fn env_name(node: &str) -> String {
    node.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

impl Nodes {
    /// The environment variables that describe the nodes.
    pub fn env(&self) -> Vec<(String, String)> {
        let mut out = vec![("PROVA_SSH_OPTS".to_string(), self.ssh_opts.join(" "))];
        for (name, n) in &self.nodes {
            let up = env_name(name);
            out.push((format!("PROVA_NODE_{up}_HOST"), n.host.clone()));
            out.push((format!("PROVA_NODE_{up}_USER"), n.user.clone()));
            out.push((format!("PROVA_NODE_{up}_SSH_PORT"), n.ssh_port.to_string()));
            out.push((format!("PROVA_NODE_{up}_IP"), n.ip.clone()));
            for (guest, port) in &n.ports {
                out.push((format!("PROVA_NODE_{up}_PORT_{guest}"), port.to_string()));
            }
            out.push((
                format!("PROVA_SSH_{up}"),
                format!(
                    "ssh {} -p {} {}@{}",
                    self.ssh_opts.join(" "),
                    n.ssh_port,
                    n.user,
                    n.host
                ),
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_names_follow_the_contract() {
        let mut nodes = Nodes {
            ssh_opts: vec!["-i".into(), "/k".into()],
            nodes: BTreeMap::new(),
        };
        nodes.nodes.insert(
            "web-1".into(),
            Node {
                user: "root".into(),
                host: "127.0.0.1".into(),
                ssh_port: 2222,
                ip: "10.0.2.15".into(),
                ports: BTreeMap::from([("8080".to_string(), 41234)]),
            },
        );
        let env: BTreeMap<_, _> = nodes.env().into_iter().collect();
        assert_eq!(env["PROVA_NODE_WEB_1_PORT_8080"], "41234");
        assert_eq!(env["PROVA_SSH_WEB_1"], "ssh -i /k -p 2222 root@127.0.0.1");
        assert_eq!(env["PROVA_SSH_OPTS"], "-i /k");
    }
}
