//! `prova check`: the feature map against the repo. Pure over its input so tests need no repo.

use std::collections::{BTreeMap, BTreeSet};

use globset::{Glob, GlobMatcher};

use crate::config::Config;

/// Everything `check` looks at.
pub struct Input<'a> {
    /// The parsed config.
    pub cfg: &'a Config,
    /// Discovery result for each `[[scenario_set]]`, in order: names, or the first stderr line.
    pub discovered: &'a [Result<Vec<String>, String>],
    /// Tracked files of the repo, relative to its root.
    pub files: &'a [String],
    /// Files changed against the base revision, when `--changed` is given.
    pub changed: Option<&'a [String]>,
    /// Whether `--release` is given.
    pub release: bool,
}

fn matcher(glob: &str) -> Option<GlobMatcher> {
    globset::GlobBuilder::new(glob)
        .literal_separator(true)
        .build()
        .ok()
        .map(|g: Glob| g.compile_matcher())
}

fn matches_any(globs: &[String], file: &str) -> bool {
    globs
        .iter()
        .filter_map(|g| matcher(g))
        .any(|m| m.is_match(file))
}

/// All scenario ids that exist: declared ones and discovered set members.
pub fn known_ids(cfg: &Config, discovered: &[Result<Vec<String>, String>]) -> BTreeSet<String> {
    let mut ids: BTreeSet<String> = cfg.scenario.iter().map(|s| s.id.clone()).collect();
    for (set, found) in cfg.scenario_set.iter().zip(discovered) {
        if let Ok(names) = found {
            ids.extend(names.iter().map(|n| format!("{}{n}", set.prefix)));
        }
    }
    ids
}

/// Run every check and return the error lines.
pub fn check(input: &Input<'_>) -> Vec<String> {
    let cfg = input.cfg;
    let mut errors = Vec::new();

    let mut seen = BTreeSet::new();
    for f in &cfg.feature {
        if !seen.insert(f.id.clone()) {
            errors.push(format!("duplicate feature id {}", f.id));
        }
    }
    let mut seen = BTreeSet::new();
    let mut dup = |id: &str, errors: &mut Vec<String>| {
        if !seen.insert(id.to_string()) {
            errors.push(format!("duplicate scenario id {id}"));
        }
    };
    for s in &cfg.scenario {
        dup(&s.id, &mut errors);
    }
    for (set, found) in cfg.scenario_set.iter().zip(input.discovered) {
        if let Ok(names) = found {
            for n in names {
                dup(&format!("{}{n}", set.prefix), &mut errors);
            }
        }
    }

    let known = known_ids(cfg, input.discovered);
    let failed_prefixes: Vec<&str> = cfg
        .scenario_set
        .iter()
        .zip(input.discovered)
        .filter(|(_, found)| found.is_err())
        .map(|(set, _)| set.prefix.as_str())
        .collect();

    for (set, found) in cfg.scenario_set.iter().zip(input.discovered) {
        if let Err(msg) = found {
            errors.push(format!(
                "scenario set {}: discover failed: {msg}",
                set.prefix
            ));
        }
        if !cfg.lab.contains_key(&set.lab) {
            errors.push(format!("scenario {}: unknown lab {}", set.prefix, set.lab));
        }
    }
    for s in &cfg.scenario {
        if !cfg.lab.contains_key(&s.lab) {
            errors.push(format!("scenario {}: unknown lab {}", s.id, s.lab));
        }
    }

    let mut owned: BTreeMap<&str, ()> = BTreeMap::new();
    for f in &cfg.feature {
        for sid in &f.scenarios {
            owned.insert(sid, ());
            if !known.contains(sid) && !failed_prefixes.iter().any(|p| sid.starts_with(p)) {
                errors.push(format!("feature {}: unknown scenario {sid}", f.id));
            }
        }
    }
    for s in &cfg.scenario {
        if !owned.contains_key(s.id.as_str()) {
            errors.push(format!("scenario {} is in no feature", s.id));
        }
    }

    for f in &cfg.feature {
        if f.scenarios.is_empty() && f.unproven.is_empty() {
            errors.push(format!(
                "feature {}: no scenario and no unproven entry",
                f.id
            ));
        }
        for g in &f.paths {
            let hit = matcher(g).is_some_and(|m| input.files.iter().any(|p| m.is_match(p)));
            if !hit {
                errors.push(format!("feature {}: path glob {g} matches no file", f.id));
            }
        }
        let doc = f.doc.to_string_lossy();
        if !input.files.iter().any(|p| *p == doc) {
            errors.push(format!("feature {}: doc {doc} does not exist", f.id));
        }
        for fl in &f.failing {
            if !f.scenarios.contains(&fl.scenario) {
                errors.push(format!(
                    "feature {}: failing {} is not one of its scenarios",
                    f.id, fl.scenario
                ));
            }
        }
    }

    if let Some(changed) = input.changed {
        let all_paths: Vec<String> = cfg
            .feature
            .iter()
            .flat_map(|f| f.paths.iter().cloned())
            .collect();
        for file in changed {
            if matches_any(&cfg.project.code, file)
                && !matches_any(&all_paths, file)
                && !matches_any(&cfg.project.unmapped, file)
            {
                errors.push(format!(
                    "changed file {file} belongs to no feature in prova.toml"
                ));
            }
        }
    }

    if input.release {
        for f in &cfg.feature {
            for u in f.unproven.iter().filter(|u| u.blocks_release) {
                errors.push(format!(
                    "release blocked: feature {}: {} (#{})",
                    f.id, u.what, u.issue
                ));
            }
            for fl in &f.failing {
                errors.push(format!(
                    "release blocked: feature {}: scenario {} is failing (#{})",
                    f.id, fl.scenario, fl.issue
                ));
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use forgeconf::{FileFormat, from_str};

    const HEAD: &str = "[project]\nname = \"p\"\ncode = [\"src/**\"]\nunmapped = [\"src/gen/**\"]\n[lab.l]\nprovider = \"local\"\n";

    fn cfg(extra: &str) -> Config {
        from_str::<Config>(&format!("{HEAD}{extra}"), FileFormat::Toml).unwrap()
    }

    fn run(
        extra: &str,
        discovered: &[Result<Vec<String>, String>],
        changed: Option<&[String]>,
        release: bool,
    ) -> Vec<String> {
        let c = cfg(extra);
        let files: Vec<String> = ["src/a.rs", "src/gen/x.rs", "src/b.rs", "docs/a.md"]
            .map(String::from)
            .to_vec();
        check(&Input {
            cfg: &c,
            discovered,
            files: &files,
            changed,
            release,
        })
    }

    const OK: &str = "[[feature]]\nid = \"f\"\ntitle = \"t\"\ndoc = \"docs/a.md\"\npaths = [\"src/a.rs\"]\nscenarios = [\"s\"]\n[[scenario]]\nid = \"s\"\nlab = \"l\"\nrun = [\"true\"]\n";

    #[test]
    fn clean_config_has_no_errors() {
        assert_eq!(run(OK, &[], None, false), Vec::<String>::new());
    }

    #[test]
    fn duplicate_ids() {
        let e = run(
            &format!(
                "{OK}[[feature]]\nid = \"f\"\ntitle = \"t\"\ndoc = \"docs/a.md\"\nscenarios = [\"s\"]\n[[scenario]]\nid = \"s\"\nlab = \"l\"\nrun = [\"true\"]\n"
            ),
            &[],
            None,
            false,
        );
        assert!(e.contains(&"duplicate feature id f".to_string()), "{e:?}");
        assert!(e.contains(&"duplicate scenario id s".to_string()), "{e:?}");
    }

    #[test]
    fn duplicate_between_scenario_and_set_member() {
        let e = run(
            &format!(
                "{OK}[[scenario_set]]\nprefix = \"s\"\nlab = \"l\"\ndiscover = [\"true\"]\nrun = [\"true\"]\n"
            ),
            &[Ok(vec![String::new()])],
            None,
            false,
        );
        assert!(e.contains(&"duplicate scenario id s".to_string()), "{e:?}");
    }

    #[test]
    fn unknown_scenario_in_feature() {
        let e = run(
            &OK.replace("[\"s\"]", "[\"s\", \"bogus\"]"),
            &[],
            None,
            false,
        );
        assert_eq!(e, vec!["feature f: unknown scenario bogus"]);
    }

    #[test]
    fn scenario_in_no_feature() {
        let e = run(
            &format!("{OK}[[scenario]]\nid = \"orphan\"\nlab = \"l\"\nrun = [\"true\"]\n"),
            &[],
            None,
            false,
        );
        assert_eq!(e, vec!["scenario orphan is in no feature"]);
    }

    #[test]
    fn set_members_need_no_feature() {
        let e = run(
            &format!(
                "{OK}[[scenario_set]]\nprefix = \"t.\"\nlab = \"l\"\ndiscover = [\"true\"]\nrun = [\"true\"]\n"
            ),
            &[Ok(vec!["x".into()])],
            None,
            false,
        );
        assert_eq!(e, Vec::<String>::new());
    }

    #[test]
    fn feature_without_proof() {
        let e = run(
            "[[feature]]\nid = \"g\"\ntitle = \"t\"\ndoc = \"docs/a.md\"\n",
            &[],
            None,
            false,
        );
        assert_eq!(e, vec!["feature g: no scenario and no unproven entry"]);
    }

    #[test]
    fn path_glob_matching_nothing() {
        let e = run(&OK.replace("src/a.rs", "src/none/**"), &[], None, false);
        assert_eq!(e, vec!["feature f: path glob src/none/** matches no file"]);
    }

    #[test]
    fn missing_doc() {
        let e = run(&OK.replace("docs/a.md", "docs/none.md"), &[], None, false);
        assert_eq!(e, vec!["feature f: doc docs/none.md does not exist"]);
    }

    #[test]
    fn failing_must_be_own_scenario() {
        let e = run(
            &format!("{OK}[[feature.failing]]\nscenario = \"other\"\nissue = 1\n")
                .replace("[[feature.failing]]", "\n[[feature.failing]]"),
            &[],
            None,
            false,
        );
        assert_eq!(
            e,
            vec!["feature f: failing other is not one of its scenarios"]
        );
    }

    #[test]
    fn unknown_lab_for_scenario_and_set() {
        let e = run(
            &OK.replace("lab = \"l\"", "lab = \"nope\"")
                .replace("[[scenario]]", "[[scenario_set]]\nprefix = \"z.\"\nlab = \"nope2\"\ndiscover = [\"true\"]\nrun = [\"true\"]\n[[scenario]]"),
            &[Ok(vec![])],
            None,
            false,
        );
        assert!(
            e.contains(&"scenario s: unknown lab nope".to_string()),
            "{e:?}"
        );
        assert!(
            e.contains(&"scenario z.: unknown lab nope2".to_string()),
            "{e:?}"
        );
    }

    #[test]
    fn discover_failure_is_reported_once() {
        let e = run(
            &format!(
                "{OK}[[scenario_set]]\nprefix = \"t.\"\nlab = \"l\"\ndiscover = [\"false\"]\nrun = [\"true\"]\n"
            ),
            &[Err("boom".into())],
            None,
            false,
        );
        assert_eq!(e, vec!["scenario set t.: discover failed: boom"]);
    }

    #[test]
    fn changed_file_must_be_owned() {
        let changed = ["src/a.rs", "src/b.rs", "src/gen/x.rs", "README.md"].map(String::from);
        let e = run(OK, &[], Some(&changed), false);
        assert_eq!(
            e,
            vec!["changed file src/b.rs belongs to no feature in prova.toml"]
        );
    }

    #[test]
    fn release_blocks() {
        let extra = format!(
            "{OK}[[feature.unproven]]\nwhat = \"w\"\nissue = 7\nblocks_release = true\n[[feature.unproven]]\nwhat = \"soft\"\nissue = 8\n[[feature.failing]]\nscenario = \"s\"\nissue = 9\n"
        );
        let e = run(&extra, &[], None, true);
        assert_eq!(
            e,
            vec![
                "release blocked: feature f: w (#7)",
                "release blocked: feature f: scenario s is failing (#9)"
            ]
        );
    }
}
