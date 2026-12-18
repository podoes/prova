//! Selecting scenarios and running them against a set of nodes.

use std::collections::BTreeMap;
use std::fs::File;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::config::{Config, Lab};
use crate::nodes::Nodes;
use crate::report::{Outcome, Report, ScenarioResult};

/// A scenario ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scenario {
    pub id: String,
    pub lab: String,
    pub run: Vec<String>,
    pub needs: Vec<String>,
    pub timeout_secs: u64,
}

/// Every scenario: declared ones, then set members in discovery order.
pub fn catalog(cfg: &Config, discovered: &[Result<Vec<String>, String>]) -> Vec<Scenario> {
    let mut all: Vec<Scenario> = cfg
        .scenario
        .iter()
        .map(|s| Scenario {
            id: s.id.clone(),
            lab: s.lab.clone(),
            run: s.run.clone(),
            needs: s.needs.clone(),
            timeout_secs: s.timeout_secs,
        })
        .collect();
    for (set, found) in cfg.scenario_set.iter().zip(discovered) {
        for name in found.iter().flatten() {
            all.push(Scenario {
                id: format!("{}{name}", set.prefix),
                lab: set.lab.clone(),
                run: set.run.iter().map(|a| a.replace("{name}", name)).collect(),
                needs: Vec::new(),
                timeout_secs: set.timeout_secs,
            });
        }
    }
    all
}

/// The scenarios `prova run --lab <lab>` runs.
pub fn select(
    cfg: &Config,
    all: &[Scenario],
    lab: &str,
    only: &[String],
) -> Result<Vec<Scenario>, String> {
    let in_lab: Vec<&Scenario> = all.iter().filter(|s| s.lab == lab).collect();
    for id in only {
        if !in_lab.iter().any(|s| &s.id == id) {
            return Err(format!("--only {id} is not a scenario of lab {lab}"));
        }
    }
    let named: Vec<&String> = cfg.feature.iter().flat_map(|f| &f.scenarios).collect();
    Ok(in_lab
        .into_iter()
        .filter(|s| {
            if only.is_empty() {
                named.contains(&&s.id)
            } else {
                only.contains(&s.id)
            }
        })
        .cloned()
        .collect())
}

/// How a process ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    Exit(i32),
    Timeout(u64),
    NoStart(String),
}

impl Ended {
    fn describe(&self) -> String {
        match self {
            Self::Exit(c) => format!("exit {c}"),
            Self::Timeout(s) => format!("timed out after {s}s"),
            Self::NoStart(m) => m.clone(),
        }
    }
}

/// Turn a process ending into a result, taking a feature's `failing` entry into account.
pub fn classify(sid: &str, ended: &Ended, failing: Option<u32>) -> (Outcome, Option<String>) {
    match (ended, failing) {
        (Ended::Exit(0), None) => (Outcome::Pass, None),
        (Ended::Exit(0), Some(_)) => (
            Outcome::Fail,
            Some(format!(
                "scenario {sid} passes now; remove its failing entry"
            )),
        ),
        (_, Some(issue)) => (Outcome::KnownFailing, Some(format!("#{issue}"))),
        (e, None) => (Outcome::Fail, Some(e.describe())),
    }
}

/// Run `argv` in its own process group, output to `log`, killing the group at the deadline.
pub fn run_argv(
    argv: &[String],
    cwd: &Path,
    env: &[(String, String)],
    log: &Path,
    timeout: Duration,
) -> Ended {
    let Some(first) = argv.first() else {
        return Ended::NoStart("empty command".into());
    };
    let program = if first.contains('/') && !Path::new(first).is_absolute() {
        cwd.join(first)
    } else {
        PathBuf::from(first)
    };
    let file = match File::create(log).and_then(|f| f.try_clone().map(|g| (f, g))) {
        Ok(p) => p,
        Err(e) => return Ended::NoStart(format!("{}: {e}", log.display())),
    };
    let mut cmd = Command::new(&program);
    cmd.args(&argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(file.0)
        .stderr(file.1)
        .process_group(0);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Ended::NoStart(format!("cannot start {first}: {e}")),
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ended::Exit(status.code().unwrap_or(-1)),
            Ok(None) if Instant::now() >= deadline => {
                let _ = Command::new("kill")
                    .args(["-s", "KILL", "--", &format!("-{}", child.id())])
                    .status();
                let _ = child.kill();
                let _ = child.wait();
                return Ended::Timeout(timeout.as_secs());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Ended::NoStart(e.to_string()),
        }
    }
}

/// What a run needs besides the scenarios.
pub struct Exec<'a> {
    pub cfg: &'a Config,
    pub lab_name: &'a str,
    pub lab: &'a Lab,
    pub view: &'a Path,
    pub out: &'a Path,
    pub nodes: &'a Nodes,
    pub nodes_file: &'a Path,
    /// Variables set for every process: the repo, plan secrets.
    pub extra: &'a BTreeMap<String, String>,
    pub repo: Option<&'a Path>,
    pub require_secrets: bool,
    pub commit: String,
    pub run_id: String,
    pub started_at: String,
}

fn failing_issue(cfg: &Config, sid: &str) -> Option<u32> {
    cfg.feature
        .iter()
        .flat_map(|f| &f.failing)
        .find(|f| f.scenario == sid)
        .map(|f| f.issue)
}

fn parse_env_out(path: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.to_string()))
        .collect()
}

/// Run setup, the scenarios and teardown against already-running nodes.
pub fn run_lab(x: &Exec<'_>, selected: &[Scenario]) -> Result<Report> {
    let lab_dir = x.out.join("lab");
    std::fs::create_dir_all(&lab_dir)?;
    let env_out = lab_dir.join("env-out");
    File::create(&env_out)?;

    let mut env: Vec<(String, String)> = x.nodes.env();
    env.push(("PROVA_NODES".into(), x.nodes_file.display().to_string()));
    env.push(("PROVA_LAB".into(), x.lab_name.into()));
    env.push(("PROVA_RUN_ID".into(), x.run_id.clone()));
    env.push(("PROVA_ENV_OUT".into(), env_out.display().to_string()));
    if let Some(repo) = x.repo {
        env.push(("PROVA_REPO".into(), repo.display().to_string()));
    }
    env.extend(x.lab.env.iter().map(|(k, v)| (k.clone(), v.clone())));
    env.extend(x.extra.iter().map(|(k, v)| (k.clone(), v.clone())));

    let mut results = Vec::new();
    let mut setup_error = None;
    if let Some(argv) = &x.lab.setup {
        let t = Instant::now();
        let ended = run_argv(
            argv,
            x.view,
            &env,
            &lab_dir.join("setup.log"),
            Duration::from_secs(x.lab.setup_timeout_secs),
        );
        println!(
            "setup: {} ({:.1}s)",
            ended.describe(),
            t.elapsed().as_secs_f64()
        );
        if ended != Ended::Exit(0) {
            setup_error = Some(format!("setup failed: {}", ended.describe()));
        }
        env.extend(parse_env_out(&env_out));
    }

    for s in selected {
        let t = Instant::now();
        let (result, error) = if let Some(err) = &setup_error {
            (Outcome::Fail, Some(err.clone()))
        } else if let Some(missing) = s
            .needs
            .iter()
            .find(|n| !x.extra.contains_key(*n) && std::env::var_os(n).is_none())
        {
            let o = if x.require_secrets {
                Outcome::Fail
            } else {
                Outcome::Skipped
            };
            (o, Some(format!("missing secret {missing}")))
        } else {
            let dir = x.out.join(&s.id);
            std::fs::create_dir_all(&dir)?;
            let mut senv = env.clone();
            senv.push(("PROVA_SCENARIO".into(), s.id.clone()));
            senv.push(("PROVA_ARTIFACTS".into(), dir.display().to_string()));
            let ended = run_argv(
                &s.run,
                x.view,
                &senv,
                &dir.join("output.log"),
                Duration::from_secs(s.timeout_secs),
            );
            classify(&s.id, &ended, failing_issue(x.cfg, &s.id))
        };
        let seconds = t.elapsed().as_secs_f64();
        let r = ScenarioResult {
            id: s.id.clone(),
            result,
            seconds,
            error,
        };
        let line = Report {
            results: vec![r.clone()],
            ..report_head(x)
        }
        .lines()
        .remove(0);
        println!("{line}");
        results.push(r);
    }

    if let Some(argv) = &x.lab.teardown {
        let t = Instant::now();
        let ended = run_argv(
            argv,
            x.view,
            &env,
            &lab_dir.join("teardown.log"),
            Duration::from_secs(600),
        );
        println!(
            "teardown: {} ({:.1}s)",
            ended.describe(),
            t.elapsed().as_secs_f64()
        );
        if ended != Ended::Exit(0) {
            results.push(ScenarioResult {
                id: "teardown".into(),
                result: Outcome::Fail,
                seconds: t.elapsed().as_secs_f64(),
                error: Some(ended.describe()),
            });
        }
    }

    let report = Report {
        results,
        ..report_head(x)
    };
    report.write(x.out).context("write report")?;
    Ok(report)
}

fn report_head(x: &Exec<'_>) -> Report {
    Report {
        project: x.cfg.project.name.clone(),
        lab: x.lab_name.to_string(),
        commit: x.commit.clone(),
        run_id: x.run_id.clone(),
        started_at: x.started_at.clone(),
        results: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use forgeconf::{FileFormat, from_str};

    fn cfg(extra: &str) -> Config {
        from_str::<Config>(
            &format!("[project]\nname = \"p\"\n[lab.l]\nprovider = \"local\"\n{extra}"),
            FileFormat::Toml,
        )
        .unwrap()
    }

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("prova-run-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn exec_with<'a>(
        c: &'a Config,
        t: &'a Tmp,
        nodes: &'a Nodes,
        extra: &'a BTreeMap<String, String>,
        require: bool,
    ) -> Exec<'a> {
        Exec {
            cfg: c,
            lab_name: "l",
            lab: &c.lab["l"],
            view: &t.0,
            out: &t.0,
            nodes,
            nodes_file: &t.0,
            extra,
            repo: None,
            require_secrets: require,
            commit: "c".into(),
            run_id: "1".into(),
            started_at: "t".into(),
        }
    }

    fn scenario_toml(id: &str, script: &str, extra: &str) -> String {
        format!(
            "[[scenario]]\nid = \"{id}\"\nlab = \"l\"\nrun = [\"sh\", \"-c\", {script:?}]\ntimeout_secs = 1\n{extra}"
        )
    }

    fn run_one(c: &Config, t: &Tmp, require: bool) -> ScenarioResult {
        let nodes = Nodes::default();
        let extra = BTreeMap::new();
        let all = catalog(c, &[]);
        let x = exec_with(c, t, &nodes, &extra, require);
        run_lab(&x, &all).unwrap().results.remove(0)
    }

    #[test]
    fn classification() {
        assert_eq!(classify("s", &Ended::Exit(0), None), (Outcome::Pass, None));
        assert_eq!(
            classify("s", &Ended::Exit(3), None),
            (Outcome::Fail, Some("exit 3".into()))
        );
        assert_eq!(
            classify("s", &Ended::Exit(3), Some(9)),
            (Outcome::KnownFailing, Some("#9".into()))
        );
        assert_eq!(
            classify("s", &Ended::Exit(0), Some(9)),
            (
                Outcome::Fail,
                Some("scenario s passes now; remove its failing entry".into())
            )
        );
        assert_eq!(
            classify("s", &Ended::Timeout(5), None),
            (Outcome::Fail, Some("timed out after 5s".into()))
        );
    }

    #[test]
    fn passing_and_failing_scenarios() {
        let t = Tmp::new("pf");
        let c = cfg(&scenario_toml("ok", "exit 0", ""));
        assert_eq!(run_one(&c, &t, false).result, Outcome::Pass);
        let c = cfg(&scenario_toml("bad", "echo boom; exit 4", ""));
        let r = run_one(&c, &t, false);
        assert_eq!(
            (r.result, r.error.as_deref()),
            (Outcome::Fail, Some("exit 4"))
        );
        assert!(
            std::fs::read_to_string(t.0.join("bad/output.log"))
                .unwrap()
                .contains("boom")
        );
    }

    #[test]
    fn known_failing_and_passes_now() {
        let t = Tmp::new("kf");
        let feat = "[[feature]]\nid = \"f\"\ntitle = \"t\"\ndoc = \"d\"\nscenarios = [\"s\"]\n[[feature.failing]]\nscenario = \"s\"\nissue = 5\n";
        let c = cfg(&format!("{}{feat}", scenario_toml("s", "exit 1", "")));
        let r = run_one(&c, &t, false);
        assert_eq!(
            (r.result, r.error.as_deref()),
            (Outcome::KnownFailing, Some("#5"))
        );
        let c = cfg(&format!("{}{feat}", scenario_toml("s", "exit 0", "")));
        let r = run_one(&c, &t, false);
        assert_eq!(r.result, Outcome::Fail);
        assert_eq!(
            r.error.as_deref(),
            Some("scenario s passes now; remove its failing entry")
        );
    }

    #[test]
    fn missing_secret_skips_or_fails() {
        let t = Tmp::new("ms");
        let c = cfg(&scenario_toml(
            "s",
            "exit 0",
            "needs = [\"PROVA_TEST_UNSET_SECRET\"]\n",
        ));
        let r = run_one(&c, &t, false);
        assert_eq!(
            (r.result, r.error.as_deref()),
            (
                Outcome::Skipped,
                Some("missing secret PROVA_TEST_UNSET_SECRET")
            )
        );
        let r = run_one(&c, &t, true);
        assert_eq!(
            (r.result, r.error.as_deref()),
            (
                Outcome::Fail,
                Some("missing secret PROVA_TEST_UNSET_SECRET")
            )
        );
    }

    #[test]
    fn timeout_kills_the_group() {
        let t = Tmp::new("to");
        let c = cfg(&scenario_toml("s", "sleep 30 & wait", ""));
        let start = Instant::now();
        let r = run_one(&c, &t, false);
        assert_eq!(
            (r.result, r.error.as_deref()),
            (Outcome::Fail, Some("timed out after 1s"))
        );
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn setup_failure_fails_everything_and_still_tears_down() {
        let t = Tmp::new("sf");
        let marker = t.0.join("torn");
        let mut c = cfg(&scenario_toml("s", "exit 0", ""));
        let lab = c.lab.get_mut("l").unwrap();
        lab.setup = Some(vec!["sh".into(), "-c".into(), "exit 7".into()]);
        lab.teardown = Some(vec![
            "sh".into(),
            "-c".into(),
            format!("touch {}", marker.display()),
        ]);
        let r = run_one(&c, &t, false);
        assert_eq!(
            (r.result, r.error.as_deref()),
            (Outcome::Fail, Some("setup failed: exit 7"))
        );
        assert!(marker.exists());
    }

    #[test]
    fn setup_env_reaches_scenarios() {
        let t = Tmp::new("se");
        let c = cfg(&scenario_toml("s", "test \"$FROM_SETUP\" = yes", "")).clone();
        let mut c = c;
        c.lab.get_mut("l").unwrap().setup = Some(vec![
            "sh".into(),
            "-c".into(),
            "echo FROM_SETUP=yes >> \"$PROVA_ENV_OUT\"".into(),
        ]);
        assert_eq!(run_one(&c, &t, false).result, Outcome::Pass);
    }

    #[test]
    fn selection_follows_features_and_only() {
        let c = cfg(&format!(
            "{}{}[[feature]]\nid = \"f\"\ntitle = \"t\"\ndoc = \"d\"\nscenarios = [\"a\"]\n",
            scenario_toml("a", "true", ""),
            scenario_toml("b", "true", "")
        ));
        let all = catalog(&c, &[]);
        let ids = |v: Vec<Scenario>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(ids(select(&c, &all, "l", &[]).unwrap()), vec!["a"]);
        assert_eq!(
            ids(select(&c, &all, "l", &["b".to_string()]).unwrap()),
            vec!["b"]
        );
        assert_eq!(
            select(&c, &all, "l", &["zz".to_string()]).unwrap_err(),
            "--only zz is not a scenario of lab l"
        );
    }
}
