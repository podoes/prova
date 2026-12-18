//! One cloud-image VM started with QEMU and configured through NoCloud.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use super::{Guard, check_node_names, free_port, require_kvm};
use crate::config::{CloudImageLab, ImageNode};
use crate::nodes::{Node, Nodes};

struct Vm {
    child: Child,
    stop: Arc<AtomicBool>,
}

impl Drop for Vm {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn cache_dir() -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".cache/prova"))
}

fn fetch_image(node: &ImageNode) -> Result<PathBuf> {
    let dir = cache_dir()?.join("images");
    std::fs::create_dir_all(&dir)?;
    let name: String = node.sha512.chars().take(16).collect();
    let path = dir.join(format!("{name}.qcow2"));
    if !path.exists() {
        let part = dir.join(format!("{name}.part"));
        let st = Command::new("curl")
            .args(["-fsSL", "-o"])
            .arg(&part)
            .arg(&node.image_url)
            .status()
            .context("run curl")?;
        if !st.success() {
            bail!("image {}: download failed", node.image_url);
        }
        std::fs::rename(&part, &path)?;
    }
    let sum = Command::new("sha512sum")
        .arg(&path)
        .output()
        .context("run sha512sum")?;
    let got = String::from_utf8_lossy(&sum.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    if !got.eq_ignore_ascii_case(&node.sha512) {
        let _ = std::fs::remove_file(&path);
        bail!("image {}: sha512 mismatch", node.image_url);
    }
    Ok(path)
}

fn serve_nocloud(user_data: String, meta_data: String, stop: Arc<AtomicBool>) -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            let path = line.split_whitespace().nth(1).unwrap_or("");
            let (status, body) = match path {
                "/meta-data" => ("200 OK", meta_data.as_str()),
                "/user-data" => ("200 OK", user_data.as_str()),
                _ => ("404 Not Found", ""),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    Ok(port)
}

/// Start the VM and wait until cloud-init has finished and SSH works.
pub fn up(lab_name: &str, lab: &CloudImageLab, out: &Path, run_id: &str) -> Result<(Nodes, Guard)> {
    check_node_names(lab_name, lab.nodes.keys())?;
    if lab.nodes.len() != 1 {
        bail!("lab {lab_name}: cloud-image labs have exactly one node");
    }
    require_kvm(lab_name)?;
    let (name, node) = lab.nodes.iter().next().context("no node")?;
    let base = fetch_image(node)?;
    let dir = out.join("lab");
    std::fs::create_dir_all(&dir)?;
    let overlay = dir.join(format!("{name}.qcow2"));
    let st = Command::new("qemu-img")
        .args(["create", "-f", "qcow2", "-F", "qcow2", "-b"])
        .arg(&base)
        .arg(&overlay)
        .arg(format!("{}G", node.disk_gb))
        .stdout(Stdio::null())
        .status()
        .context("run qemu-img")?;
    if !st.success() {
        bail!("qemu-img create failed");
    }
    let key = dir.join("key");
    let _ = std::fs::remove_file(&key);
    let _ = std::fs::remove_file(dir.join("key.pub"));
    let st = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .status()
        .context("run ssh-keygen")?;
    if !st.success() {
        bail!("ssh-keygen failed");
    }
    let pubkey = std::fs::read_to_string(dir.join("key.pub"))?
        .trim()
        .to_string();

    let stop = Arc::new(AtomicBool::new(false));
    let meta = format!("instance-id: prova-{run_id}\nlocal-hostname: {name}\n");
    let user = format!(
        "#cloud-config\ndisable_root: false\nssh_pwauth: false\nusers:\n  - name: root\n    ssh_authorized_keys: [{pubkey}]\n"
    );
    let nocloud = serve_nocloud(user, meta, stop.clone())?;

    let ssh_port = free_port()?;
    let mut hostfwd = format!("hostfwd=tcp:127.0.0.1:{ssh_port}-:22");
    let mut ports = BTreeMap::new();
    for guest in &node.forward {
        let host = free_port()?;
        hostfwd.push_str(&format!(",hostfwd=tcp:127.0.0.1:{host}-:{guest}"));
        ports.insert(guest.to_string(), host);
    }
    let console = std::fs::File::create(dir.join(format!("{name}.qemu.log")))?;
    let child = Command::new("qemu-system-x86_64")
        .args([
            "-enable-kvm",
            "-cpu",
            "host",
            "-m",
            &node.memory_mb.to_string(),
            "-smp",
            &node.cpus.to_string(),
        ])
        .arg("-drive")
        .arg(format!("file={},if=virtio", overlay.display()))
        .arg("-nic")
        .arg(format!("user,model=virtio,{hostfwd}"))
        .arg("-smbios")
        .arg(format!(
            "type=1,serial=ds=nocloud;s=http://10.0.2.2:{nocloud}/"
        ))
        .args(["-display", "none", "-serial"])
        .arg(format!(
            "file:{}",
            dir.join(format!("{name}.console")).display()
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::from(console.try_clone()?))
        .stderr(Stdio::from(console))
        .spawn()
        .context("start qemu-system-x86_64")?;
    let mut vm = Vm { child, stop };

    let opts: Vec<String> = [
        "-i",
        &key.display().to_string(),
        "-o",
        "BatchMode=yes",
        "-o",
        "UserKnownHostsFile=/dev/null",
        "-o",
        "StrictHostKeyChecking=no",
    ]
    .map(String::from)
    .to_vec();
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        let ok = Command::new("ssh")
            .args(&opts)
            .args([
                "-o",
                "ConnectTimeout=5",
                "-p",
                &ssh_port.to_string(),
                "root@127.0.0.1",
                "cloud-init",
                "status",
                "--wait",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            break;
        }
        if let Ok(Some(status)) = vm.child.try_wait() {
            let tail: String =
                std::fs::read_to_string(dir.join(format!("{name}.qemu.log"))).unwrap_or_default();
            bail!(
                "node {name}: qemu exited with {status}: {}",
                tail.lines().last().unwrap_or("")
            );
        }
        if Instant::now() >= deadline {
            bail!(
                "node {name}: cloud-init did not finish within 300s; see {}",
                dir.join(format!("{name}.console")).display()
            );
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    let nodes = Nodes {
        ssh_opts: opts,
        nodes: BTreeMap::from([(
            name.clone(),
            Node {
                user: "root".into(),
                host: "127.0.0.1".into(),
                ssh_port,
                ip: "10.0.2.15".into(),
                ports,
            },
        )]),
    };
    Ok((nodes, Box::new(vm)))
}
