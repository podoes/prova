//! prova: prove features end to end.

mod check;
mod config;
mod lab;
mod nodes;
mod report;
mod run;
mod view;

use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use config::{Config, Provider};
use report::Report;

const HELP: &str = "\
prova: prove features end to end

usage:
  prova check [--config f] [--changed <git rev>] [--release] [--no-issues]
  prova list [--config f] [--lab l]
  prova run --lab <l> [--config f] [--only <id>]... [--require-secrets] [--out <dir>] [--interactive]
  prova report <out dir>
  prova schema [--json-schema]

every command accepts --json: config errors are then printed as JSON on stdout.
exit codes: 0 ok, 1 failed check or run, 2 usage or config error";

/// A usage or config problem: exit code 2.
#[derive(Debug)]
struct Usage(String);

impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Usage {}

fn usage<T>(msg: impl Into<String>) -> Result<T> {
    Err(Usage(msg.into()).into())
}

struct Args(Vec<String>);

impl Args {
    fn value(&mut self, name: &str) -> Result<Option<String>> {
        let Some(i) = self.0.iter().position(|a| a == name) else {
            return Ok(None);
        };
        if i + 1 >= self.0.len() {
            return usage(format!("{name} needs a value"));
        }
        let v = self.0.remove(i + 1);
        self.0.remove(i);
        Ok(Some(v))
    }

    fn values(&mut self, name: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        while let Some(v) = self.value(name)? {
            out.push(v);
        }
        Ok(out)
    }

    fn flag(&mut self, name: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|a| a != name);
        self.0.len() != before
    }

    fn finish(self) -> Result<Vec<String>> {
        if let Some(bad) = self.0.iter().find(|a| a.starts_with("--")) {
            return usage(format!("unknown flag {bad}"));
        }
        Ok(self.0)
    }
}

struct Loaded {
    cfg: Config,
    path: PathBuf,
    root: PathBuf,
}

fn load(args: &mut Args, json: bool) -> Result<Loaded> {
    let path = PathBuf::from(
        args.value("--config")?
            .unwrap_or_else(|| "prova.toml".into()),
    );
    match config::load(&path) {
        Ok(cfg) => {
            let path = path.canonicalize()?;
            let root = path.parent().map(Path::to_path_buf).unwrap_or_default();
            Ok(Loaded { cfg, path, root })
        }
        Err(err) => {
            if json {
                println!("{}", err.to_json());
            } else {
                eprintln!("{err}");
            }
            Err(Usage(String::new()).into())
        }
    }
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .context("run git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn discover(cfg: &Config, view: &Path) -> Vec<Result<Vec<String>, String>> {
    cfg.scenario_set
        .iter()
        .map(|set| {
            let Some((program, rest)) = set.discover.split_first() else {
                return Err("empty discover command".to_string());
            };
            let out = Command::new(program)
                .args(rest)
                .current_dir(view)
                .output()
                .map_err(|e| format!("{program}: {e}"))?;
            if !out.status.success() {
                let line = String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string();
                return Err(if line.is_empty() {
                    format!("exit {}", out.status.code().unwrap_or(-1))
                } else {
                    line
                });
            }
            Ok(String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect())
        })
        .collect()
}

/// Asks `gh` for an issue's state. The repository comes from `project.issues`.
fn gh_issue_state(l: &Loaded, n: u32) -> Result<check::Issue, String> {
    let slug = l.cfg.project.issues.as_deref().unwrap_or_default();
    let out = Command::new("gh")
        .args(["api", &format!("repos/{slug}/issues/{n}"), "--jq", ".state"])
        .current_dir(&l.root)
        .output()
        .map_err(|e| format!("cannot run gh: {e}"))?;
    if out.status.success() {
        return match String::from_utf8_lossy(&out.stdout).trim() {
            "open" => Ok(check::Issue::Open),
            "closed" => Ok(check::Issue::Closed),
            other => Err(format!("unexpected issue state {other:?}")),
        };
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    if stderr.contains("HTTP 404") {
        return Ok(check::Issue::NotFound);
    }
    Err(format!(
        "gh api failed: {}",
        stderr.lines().next().unwrap_or("no output").trim()
    ))
}

fn with_temp_view<T>(l: &Loaded, f: impl FnOnce(&Path) -> T) -> Result<T> {
    let dir = std::env::temp_dir().join(format!("prova-view-{}", std::process::id()));
    view::build(&l.cfg, &l.root, &l.path, &dir, false)?;
    let r = f(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(r)
}

fn cmd_check(mut args: Args, json: bool) -> Result<u8> {
    let changed_rev = args.value("--changed")?;
    let release = args.flag("--release");
    let no_issues = args.flag("--no-issues");
    let l = load(&mut args, json)?;
    args.finish()?;
    let discovered = with_temp_view(&l, |v| discover(&l.cfg, v))?;
    let files: Vec<String> = git(
        &l.root,
        &["ls-files", "--cached", "--others", "--exclude-standard"],
    )?
    .lines()
    .map(String::from)
    .collect();
    let changed: Option<Vec<String>> = match changed_rev {
        Some(rev) => Some(
            git(
                &l.root,
                &[
                    "diff",
                    "--name-only",
                    "--relative",
                    &format!("{rev}...HEAD"),
                ],
            )?
            .lines()
            .map(String::from)
            .collect(),
        ),
        None => None,
    };
    let lookup = |n| gh_issue_state(&l, n);
    let errors = check::check(&check::Input {
        cfg: &l.cfg,
        discovered: &discovered,
        files: &files,
        changed: changed.as_deref(),
        release,
        issues: (!no_issues).then_some(&lookup as check::Lookup<'_>),
    });
    for e in &errors {
        println!("{e}");
    }
    Ok(u8::from(!errors.is_empty()))
}

fn cmd_list(mut args: Args, json: bool) -> Result<u8> {
    let lab = args.value("--lab")?;
    let l = load(&mut args, json)?;
    args.finish()?;
    let discovered = with_temp_view(&l, |v| discover(&l.cfg, v))?;
    for s in run::catalog(&l.cfg, &discovered) {
        if lab.as_ref().is_none_or(|x| *x == s.lab) {
            println!("{}\t{}\t{}", s.id, s.lab, s.needs.join(","));
        }
    }
    Ok(0)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn take_lock() -> Result<File> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    let dir = PathBuf::from(home).join(".cache/prova");
    std::fs::create_dir_all(&dir)?;
    let file = File::options()
        .create(true)
        .append(true)
        .open(dir.join("run.lock"))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            eprintln!("waiting for another prova run (~/.cache/prova/run.lock)");
            file.lock()?;
        }
        Err(TryLockError::Error(e)) => return Err(e.into()),
    }
    Ok(file)
}

#[derive(Deserialize)]
struct Plan {
    lab: String,
    only: Vec<String>,
    require_secrets: bool,
    env: BTreeMap<String, String>,
    commit: String,
    run_id: String,
    started_at: String,
}

fn print_report(r: &Report) -> u8 {
    u8::from(r.failed())
}

fn cmd_run_inside(mut args: Args, json: bool) -> Result<u8> {
    let plan_path = args
        .value("--plan")?
        .context("--plan is required")
        .map_err(|e| Usage(e.to_string()))?;
    let nodes_path = PathBuf::from(
        args.value("--nodes")?
            .context("--nodes is required")
            .map_err(|e| Usage(e.to_string()))?,
    );
    let out = PathBuf::from(
        args.value("--out")?
            .context("--out is required")
            .map_err(|e| Usage(e.to_string()))?,
    );
    let l = load(&mut args, json)?;
    args.finish()?;
    let plan: Plan = serde_json::from_str(&std::fs::read_to_string(&plan_path)?)?;
    let nodes: nodes::Nodes = serde_json::from_str(&std::fs::read_to_string(&nodes_path)?)?;
    let Some(lab) = l.cfg.lab.get(&plan.lab) else {
        return usage(format!("unknown lab {}", plan.lab));
    };
    let view = std::env::current_dir()?;
    std::fs::create_dir_all(&out)?;
    let discovered = discover(&l.cfg, &view);
    let all = run::catalog(&l.cfg, &discovered);
    let selected = match run::select(&l.cfg, &all, &plan.lab, &plan.only) {
        Ok(s) => s,
        Err(e) => return usage(e),
    };
    let x = run::Exec {
        cfg: &l.cfg,
        lab_name: &plan.lab,
        lab,
        view: &view,
        out: &out,
        nodes: &nodes,
        nodes_file: &nodes_path,
        extra: &plan.env,
        repo: None,
        require_secrets: plan.require_secrets,
        commit: plan.commit.clone(),
        run_id: plan.run_id.clone(),
        started_at: plan.started_at.clone(),
    };
    Ok(print_report(&run::run_lab(&x, &selected)?))
}

fn cmd_run(mut args: Args, json: bool) -> Result<u8> {
    if args.flag("--inside") {
        return cmd_run_inside(args, json);
    }
    let lab_name = args.value("--lab")?;
    let only = args.values("--only")?;
    let require_secrets = args.flag("--require-secrets");
    let interactive = args.flag("--interactive");
    let out_arg = args.value("--out")?;
    let l = load(&mut args, json)?;
    args.finish()?;
    let Some(lab_name) = lab_name else {
        return usage("--lab is required");
    };
    let Some(lab) = l.cfg.lab.get(&lab_name) else {
        return usage(format!("unknown lab {lab_name}"));
    };
    if interactive && !matches!(lab.provider, Provider::Nixos(_)) {
        return usage("--interactive is only for nixos labs");
    }
    let started = now_secs();
    let started_at = report::rfc3339(started);
    let run_id = std::env::var("GITHUB_RUN_ID").unwrap_or_else(|_| started.to_string());
    let commit = git(&l.root, &["rev-parse", "HEAD"])
        .map_or_else(|_| "unknown".into(), |s| s.trim().to_string());

    let _lock = take_lock()?;
    let out = PathBuf::from(out_arg.unwrap_or_else(|| format!("target/prova/{lab_name}")));
    if out.exists() {
        std::fs::remove_dir_all(&out)?;
    }
    std::fs::create_dir_all(&out)?;
    let out = out.canonicalize()?;
    let view_dir = out.join("view");
    view::build(&l.cfg, &l.root, &l.path, &view_dir, true).map_err(into_usage)?;
    let discovered = discover(&l.cfg, &view_dir);
    for (set, found) in l.cfg.scenario_set.iter().zip(&discovered) {
        if let Err(e) = found {
            bail!("scenario set {}: discover failed: {e}", set.prefix);
        }
    }
    let all = run::catalog(&l.cfg, &discovered);
    let selected = match run::select(&l.cfg, &all, &lab_name, &only) {
        Ok(s) => s,
        Err(e) => return usage(e),
    };

    let report = match &lab.provider {
        Provider::Nixos(nixos) => {
            let env: BTreeMap<String, String> = selected
                .iter()
                .flat_map(|s| s.needs.iter())
                .filter_map(|n| std::env::var(n).ok().map(|v| (n.clone(), v)))
                .collect();
            let ids: Vec<String> = selected.iter().map(|s| s.id.clone()).collect();
            let plan = lab::nixos::Plan {
                lab_name: &lab_name,
                only: &ids,
                require_secrets,
                env,
                commit: &commit,
                run_id: &run_id,
                started_at: &started_at,
            };
            let r = lab::nixos::run(
                &l.cfg,
                lab,
                nixos,
                &l.root,
                &l.path,
                &out,
                &plan,
                interactive,
            )?;
            for line in r.lines() {
                println!("{line}");
            }
            r
        }
        provider => {
            let (nodes, _guard): (nodes::Nodes, Option<lab::Guard>) = match provider {
                Provider::Local => (nodes::Nodes::default(), None),
                Provider::Ssh(s) => (lab::ssh::up(&lab_name, s, &out).map_err(into_usage)?, None),
                Provider::CloudImage(c) => {
                    let (n, g) =
                        lab::cloud_image::up(&lab_name, c, &out, &run_id).map_err(into_usage)?;
                    (n, Some(g))
                }
                Provider::Nixos(_) => unreachable!("handled above"),
            };
            let lab_dir = out.join("lab");
            std::fs::create_dir_all(&lab_dir)?;
            let nodes_file = lab_dir.join("nodes.json");
            std::fs::write(&nodes_file, serde_json::to_string_pretty(&nodes)?)?;
            let extra = BTreeMap::new();
            let x = run::Exec {
                cfg: &l.cfg,
                lab_name: &lab_name,
                lab,
                view: &view_dir,
                out: &out,
                nodes: &nodes,
                nodes_file: &nodes_file,
                extra: &extra,
                repo: Some(&l.root),
                require_secrets,
                commit: commit.clone(),
                run_id: run_id.clone(),
                started_at: started_at.clone(),
            };
            run::run_lab(&x, &selected)?
        }
    };
    Ok(print_report(&report))
}

/// Provider setup errors that describe a bad lab configuration exit 2.
fn into_usage(e: anyhow::Error) -> anyhow::Error {
    let m = e.to_string();
    if m.contains("needs a writable /dev/kvm")
        || m.contains("is not set")
        || m.contains("reserved")
        || m.contains("sha512 mismatch")
        || m.contains("exactly one node")
        || m.contains(" does not exist")
    {
        Usage(m).into()
    } else {
        e
    }
}

fn cmd_report(args: Args) -> Result<u8> {
    let rest = args.finish()?;
    let [dir] = rest.as_slice() else {
        return usage("usage: prova report <out dir>");
    };
    print!("{}", Report::read(Path::new(dir))?.markdown());
    Ok(0)
}

fn cmd_schema(mut args: Args) -> Result<u8> {
    let json_schema = args.flag("--json-schema");
    args.finish()?;
    if json_schema {
        println!("{}", forgeconf::json_schema::<Config>().trim_end());
    } else {
        print!("{}", forgeconf::schema::<Config>());
    }
    Ok(0)
}

fn dispatch() -> Result<u8> {
    let mut all: Vec<String> = std::env::args().skip(1).collect();
    let mut args = Args(Vec::new());
    if all.is_empty() || all.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(u8::from(all.is_empty()) * 2);
    }
    let cmd = all.remove(0);
    args.0 = all;
    let json = args.flag("--json");
    match cmd.as_str() {
        "check" => cmd_check(args, json),
        "list" => cmd_list(args, json),
        "run" => cmd_run(args, json),
        "report" => cmd_report(args),
        "schema" => cmd_schema(args),
        other => usage(format!("unknown command {other}\n\n{HELP}")),
    }
}

fn main() -> ExitCode {
    match dispatch() {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            if let Some(Usage(msg)) = e.downcast_ref::<Usage>() {
                if !msg.is_empty() {
                    eprintln!("{msg}");
                }
                return ExitCode::from(2);
            }
            eprintln!("error: {e:#}");
            ExitCode::from(1)
        }
    }
}
