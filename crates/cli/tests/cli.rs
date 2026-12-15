//! End-to-end tests: run the real `fusionpc-cli` binary against scratch directories.
//!
//! Test code may start the binary and remove its own scratch directory; the product lints that
//! keep those two actions behind one door each do not apply here.
#![allow(clippy::disallowed_methods, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new() -> Sandbox {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("fusionpc-cli-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create sandbox");
        Sandbox { dir }
    }

    fn write(&self, rel: &str, bytes: usize) -> PathBuf {
        let path = self.dir.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, vec![b'x'; bytes]).expect("write");
        path
    }

    fn exists(&self, rel: &str) -> bool {
        self.dir.join(rel).exists()
    }

    /// Writes a catalog with the given rules and returns its path.
    fn catalog(&self, rules: Value) -> PathBuf {
        let path = self.dir.join("catalog.json");
        let text = json!({
            "version": 1,
            "protected_paths": [r"C:\Windows\System32"],
            "rules": rules,
        });
        std::fs::write(&path, text.to_string()).expect("write catalog");
        path
    }

    /// Runs `fusionpc-cli` with `%ROOT%` pointing at the sandbox and `%SystemRoot%` at a fake
    /// `windows` folder inside it, with no terminal attached.
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_fusionpc-cli"))
            .args(args)
            .env("ROOT", &self.dir)
            .env("SystemRoot", self.dir.join("windows"))
            .env("LOCALAPPDATA", self.dir.join("localappdata"))
            // Saved exclusions live under %APPDATA%; keep the tests away from the real ones.
            .env("APPDATA", self.dir.join("appdata"))
            .env("ProgramData", self.dir.join("programdata"))
            // No events in the real Application log from a test.
            .env("FUSIONPC_NO_EVENTS", "1")
            .env("FUSIONPC_SANDBOX", "1")
            .stdin(Stdio::null())
            .output()
            .expect("run fusionpc")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rule(id: &str, target: Value, selected: bool, extra: Value) -> Value {
    let mut r = json!({
        "id": id, "name": id, "category": "system-temp", "description": "d",
        "risk": "safe", "default_selected": selected, "scope": "user",
        "regenerates": true, "source": "windows-convention", "verified": false,
        "targets": [target],
    });
    if let (Some(base), Some(more)) = (r.as_object_mut(), extra.as_object()) {
        base.extend(more.clone());
    }
    r
}

fn glob(pattern: &str) -> Value {
    json!({"type": "glob", "path": pattern})
}

fn code(out: &Output) -> i32 {
    out.status.code().expect("exit code")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn path_arg(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// A sandbox with three file rules: `junk` and `svc` preselected, `optional` not.
fn standard_sandbox() -> (Sandbox, PathBuf) {
    let sb = Sandbox::new();
    sb.write("junk/a.bin", 100);
    sb.write("junk/keep.bin", 50);
    sb.write("junk/sub/b.bin", 25);
    sb.write("optional/c.bin", 10);
    sb.write("svc/d.bin", 10);
    let catalog = sb.catalog(json!([
        rule("junk", glob(r"%ROOT%\junk\**"), true, json!({})),
        rule("optional", glob(r"%ROOT%\optional\**"), false, json!({})),
        rule(
            "svc",
            glob(r"%ROOT%\svc\**"),
            true,
            json!({"requires_stopped_services": ["wuauserv"]})
        ),
    ]));
    (sb, catalog)
}

#[test]
fn clean_without_a_terminal_and_without_force_refuses_and_deletes_nothing() {
    let (sb, catalog) = standard_sandbox();
    let out = sb.run(&["clean", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 2, "{}{}", stdout(&out), stderr(&out));
    assert!(stderr(&out).contains("--force"), "{}", stderr(&out));
    assert!(
        stdout(&out).is_empty(),
        "nothing should be reviewed or printed: {}",
        stdout(&out)
    );
    assert!(sb.exists("junk/a.bin") && sb.exists("junk/sub/b.bin") && sb.exists("svc/d.bin"));
}

#[test]
fn dry_run_shows_the_review_and_deletes_nothing() {
    let (sb, catalog) = standard_sandbox();
    let out = sb.run(&["clean", "--dry-run", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("dry run"), "{text}");
    assert!(text.contains("junk"), "{text}");
    assert!(text.contains("175 B"), "junk is 100+50+25 bytes: {text}");
    assert!(text.contains("Held back"), "{text}");
    // The sandbox has no sc.exe, so the service manager cannot be used and the rule is honest
    // about it at review time.
    assert!(
        text.contains("svc: cannot control the wuauserv service"),
        "{text}"
    );
    assert!(!text.contains("optional"), "not preselected: {text}");
    assert!(sb.exists("junk/a.bin") && sb.exists("junk/keep.bin") && sb.exists("svc/d.bin"));
}

#[test]
fn dry_run_wins_over_force() {
    let (sb, catalog) = standard_sandbox();
    let out = sb.run(&[
        "clean",
        "--dry-run",
        "--force",
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert_eq!(code(&out), 0);
    assert!(sb.exists("junk/a.bin"));
}

#[test]
fn force_cleans_the_preselected_rules_and_holds_back_the_rest() {
    let (sb, catalog) = standard_sandbox();
    let out = sb.run(&["clean", "--force", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("Freed 175 B from 3 items"), "{text}");
    assert!(!sb.exists("junk/a.bin") && !sb.exists("junk/keep.bin") && !sb.exists("junk/sub"));
    assert!(sb.exists("junk"), "the rule's directory itself stays");
    assert!(sb.exists("optional/c.bin"), "not preselected");
    assert!(sb.exists("svc/d.bin"), "needs a service stopped");
    assert!(
        text.contains("svc: cannot control the wuauserv service"),
        "{text}"
    );
    // Held-back items are decided at review time. They must not be passed on to the real run (and
    // counted in the prompt's total) only to be refused again there.
    assert!(!text.contains("Held back at the last check"), "{text}");
}

#[test]
fn a_real_clean_is_written_to_the_history_and_a_dry_run_is_not() {
    let (sb, catalog) = standard_sandbox();
    let history = sb.dir.join("appdata").join("FusionPC").join("runs.jsonl");
    let out = sb.run(&["clean", "--dry-run", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert!(!history.exists(), "a preview is not a run");
    let out = sb.run(&["clean", "--force", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let text = std::fs::read_to_string(&history).expect("history written");
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(
        text.contains("\"source\":\"cli\"") && text.contains("\"freed\":175"),
        "{text}"
    );
    let shown = sb.run(&["history"]);
    assert_eq!(code(&shown), 0, "{}", stderr(&shown));
    assert!(
        stdout(&shown).contains("cleaned") && stdout(&shown).contains("175 B"),
        "{}",
        stdout(&shown)
    );
    let json = sb.run(&["history", "--json"]);
    let value: Value = serde_json::from_slice(&json.stdout).expect("json");
    assert_eq!(value.as_array().map(Vec::len), Some(1));
    let cleared = sb.run(&["history", "--clear", "--force"]);
    assert_eq!(code(&cleared), 0, "{}", stderr(&cleared));
    assert!(!history.exists());
}

#[test]
fn every_removal_is_in_the_audit_log_and_a_dry_run_adds_nothing() {
    let (sb, catalog) = standard_sandbox();
    let log = sb
        .dir
        .join("programdata")
        .join("FusionPC")
        .join("audit")
        .join("audit.jsonl");
    let out = sb.run(&["clean", "--dry-run", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert!(
        !log.exists(),
        "a preview changes nothing, so nothing is logged"
    );
    let out = sb.run(&["clean", "--force", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let text = std::fs::read_to_string(&log).expect("audit log written");
    let entries: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("one JSON object per line"))
        .collect();
    let deletes: Vec<&Value> = entries.iter().filter(|e| e["action"] == "delete").collect();
    assert!(!deletes.is_empty(), "{text}");
    for entry in &deletes {
        assert_eq!(entry["kind"], "file");
        assert!(entry["time"].as_u64().is_some_and(|t| t > 0));
        assert!(
            entry["detail"]
                .as_str()
                .is_some_and(|d| d.contains("removed")),
            "{entry}"
        );
    }
}

#[test]
fn rule_flag_cleans_only_that_rule_even_if_not_preselected() {
    let (sb, catalog) = standard_sandbox();
    let out = sb.run(&[
        "clean",
        "--force",
        "--rule",
        "optional",
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(!sb.exists("optional/c.bin"));
    assert!(sb.exists("junk/a.bin"), "other rules are left alone");
}

#[test]
fn exclude_protects_a_file_and_the_folders_around_it() {
    let (sb, catalog) = standard_sandbox();
    let keep = sb.dir.join("junk").join("keep.bin");
    let out = sb.run(&[
        "clean",
        "--force",
        "--exclude",
        &path_arg(&keep),
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert!(sb.exists("junk/keep.bin"), "excluded");
    assert!(
        !sb.exists("junk/a.bin") && !sb.exists("junk/sub"),
        "the rest is cleaned"
    );
}

#[test]
fn a_relative_exclude_path_is_resolved_against_the_current_directory() {
    let (sb, catalog) = standard_sandbox();
    let out = Command::new(env!("CARGO_BIN_EXE_fusionpc-cli"))
        .args([
            "clean",
            "--force",
            "--exclude",
            "junk",
            "--catalog",
            &path_arg(&catalog),
        ])
        .current_dir(&sb.dir)
        .env("ROOT", &sb.dir)
        // Never the real %SystemRoot%: the "svc" rule would go to the real service manager.
        .env("SystemRoot", sb.dir.join("windows"))
        .env("LOCALAPPDATA", sb.dir.join("localappdata"))
        .env("APPDATA", sb.dir.join("appdata"))
        .env("ProgramData", sb.dir.join("programdata"))
        // No events in the real Application log from a test.
        .env("FUSIONPC_NO_EVENTS", "1")
        .env("FUSIONPC_SANDBOX", "1")
        .stdin(Stdio::null())
        .output()
        .expect("run");
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert!(
        sb.exists("junk/a.bin"),
        "`junk` relative to the cwd is the sandbox's junk folder"
    );
}

#[test]
fn json_without_force_is_a_dry_run() {
    let (sb, catalog) = standard_sandbox();
    let out = sb.run(&["clean", "--json", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let value: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(value["dry_run"], json!(true));
    assert_eq!(value["clean"]["dry_run"], json!(true));
    assert!(
        value["clean"]["outcomes"]
            .as_array()
            .is_some_and(|o| !o.is_empty())
    );
    assert!(sb.exists("junk/a.bin") && sb.exists("junk/sub/b.bin"));
}

#[test]
fn json_with_force_cleans_and_reports() {
    let (sb, catalog) = standard_sandbox();
    let out = sb.run(&[
        "clean",
        "--json",
        "--force",
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let value: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(value["dry_run"], json!(false));
    assert!(!sb.exists("junk/a.bin"));
    let outcomes = value["clean"]["outcomes"].as_array().expect("outcomes");
    assert!(outcomes.iter().all(|o| o["freed"].is_u64()));
}

#[test]
fn an_unknown_rule_id_is_refused_with_exit_code_2() {
    let (sb, catalog) = standard_sandbox();
    let out = sb.run(&[
        "clean",
        "--force",
        "--rule",
        "nope",
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert_eq!(code(&out), 2);
    assert!(stderr(&out).contains("nope"), "{}", stderr(&out));
    assert!(sb.exists("junk/a.bin"));
}

#[test]
fn a_broken_catalog_is_an_error_not_a_crash() {
    let sb = Sandbox::new();
    let path = sb.dir.join("bad.json");
    std::fs::write(&path, "{ not json").expect("write");
    let out = sb.run(&["clean", "--dry-run", "--catalog", &path_arg(&path)]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("catalog"), "{}", stderr(&out));
    assert!(!stderr(&out).contains("panicked"), "{}", stderr(&out));
}

#[test]
fn a_catalog_that_breaks_the_safety_rules_is_refused() {
    let sb = Sandbox::new();
    sb.write("x/a.bin", 1);
    // Medium risk must never be preselected.
    let catalog = sb.catalog(json!([rule(
        "risky",
        glob(r"%ROOT%\x\**"),
        true,
        json!({"risk": "medium"})
    )]));
    let out = sb.run(&["clean", "--force", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 1);
    assert!(
        stderr(&out).contains("must not be preselected"),
        "{}",
        stderr(&out)
    );
    assert!(sb.exists("x/a.bin"));
}

#[test]
fn a_dry_run_plans_commands_with_an_absolute_path_and_runs_nothing() {
    let sb = Sandbox::new();
    sb.write("windows/System32/dism.exe", 1);
    let catalog = sb.catalog(json!([rule(
        "dism",
        json!({"type": "command", "command": ["dism.exe", "/Online", "/Cleanup-Image", "/StartComponentCleanup"]}),
        false,
        json!({})
    )]));
    let out = sb.run(&[
        "clean",
        "--dry-run",
        "--rule",
        "dism",
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("none are run"), "{text}");
    assert!(
        text.contains(r"windows\System32\dism.exe /Online /Cleanup-Image /StartComponentCleanup"),
        "{text}"
    );
}

fn elevated() -> bool {
    fusionpc_win::is_elevated() == Some(true)
}

#[test]
fn rules_that_need_administrator_rights_say_so() {
    let sb = Sandbox::new();
    sb.write("windows/System32/dism.exe", 1);
    let catalog = sb.catalog(json!([rule(
        "dism",
        json!({"type": "command", "command": ["dism.exe", "/Online", "/Cleanup-Image", "/StartComponentCleanup"]}),
        false,
        json!({"requires_elevation": true})
    )]));
    let out = sb.run(&[
        "clean",
        "--dry-run",
        "--rule",
        "dism",
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    if elevated() {
        assert!(text.contains("(needs administrator)"), "{text}");
    } else {
        assert!(
            text.contains("dism: held back: needs administrator rights"),
            "{text}"
        );
        assert!(text.contains("administrator terminal"), "{text}");
    }
}

#[test]
fn a_command_that_cannot_start_is_reported_and_exits_with_1() {
    // The sandbox's "dism.exe" is a one-byte file, so Windows cannot start it. This proves the
    // real run goes through %SystemRoot% (the sandbox) and reports a failure instead of crashing.
    let sb = Sandbox::new();
    sb.write("windows/System32/dism.exe", 1);
    let catalog = sb.catalog(json!([rule(
        "dism",
        json!({"type": "command", "command": ["dism.exe", "/Online", "/Cleanup-Image", "/StartComponentCleanup"]}),
        false,
        json!({})
    )]));
    let out = sb.run(&[
        "clean",
        "--force",
        "--rule",
        "dism",
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert_eq!(code(&out), 1, "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("dism: failed:"), "{text}");
    assert!(text.contains("could not run"), "{text}");
}

#[test]
fn a_medium_risk_command_is_not_run_when_the_restore_point_cannot_be_made() {
    // The sandbox is not the real Windows, so no restore point can be made; hibernation must not
    // change without one.
    let sb = Sandbox::new();
    let catalog = sb.catalog(json!([rule(
        "hiber",
        json!({"type": "command", "command": ["fusionpc", "hibernate", "off"]}),
        false,
        json!({"risk": "medium"})
    )]));
    let out = sb.run(&[
        "clean",
        "--force",
        "--rule",
        "hiber",
        "--catalog",
        &path_arg(&catalog),
    ]);
    let text = stdout(&out);
    assert_eq!(code(&out), 1, "{text}{}", stderr(&out));
    assert!(text.contains("hiber: not run:"), "{text}");
    assert!(text.contains("--no-restore-point"), "{text}");

    // Going without a restore point is a deliberate choice; the action is then tried (and refused
    // here, outside the real Windows).
    let out = sb.run(&[
        "clean",
        "--force",
        "--no-restore-point",
        "--rule",
        "hiber",
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert!(stdout(&out).contains("hiber: failed:"), "{}", stdout(&out));
}

#[test]
fn saved_exclusions_are_listed_protect_files_and_can_be_removed() {
    let (sb, catalog) = standard_sandbox();
    let keep = sb.dir.join("junk").join("keep.bin");
    let out = sb.run(&["exclude", "add", &path_arg(&keep)]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert!(stdout(&out).contains("Excluded"), "{}", stdout(&out));
    let again = sb.run(&["exclude", "add", &path_arg(&keep).to_uppercase()]);
    assert!(
        stdout(&again).contains("Already excluded"),
        "{}",
        stdout(&again)
    );
    let listed = sb.run(&["exclude", "list"]);
    assert_eq!(stdout(&listed).lines().count(), 1, "{}", stdout(&listed));

    let out = sb.run(&["clean", "--force", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert!(
        sb.exists("junk/keep.bin"),
        "a saved exclusion protects the file"
    );
    assert!(!sb.exists("junk/a.bin"), "the rest is cleaned");

    let scan = sb.run(&["scan", "--json", "--catalog", &path_arg(&catalog)]);
    assert!(
        stdout(&scan).contains("UserExcluded"),
        "the scan skips the excluded file: {}",
        stdout(&scan)
    );

    let removed = sb.run(&["exclude", "remove", &path_arg(&keep)]);
    assert!(
        stdout(&removed).contains("No longer excluded"),
        "{}",
        stdout(&removed)
    );
    assert!(stdout(&sb.run(&["exclude", "list"])).contains("No exclusions"));
}

#[test]
fn a_damaged_exclusions_file_stops_the_clean_before_anything_is_deleted() {
    let (sb, catalog) = standard_sandbox();
    sb.write("appdata/FusionPC/exclusions.json", 0);
    std::fs::write(
        sb.dir.join("appdata/FusionPC/exclusions.json"),
        "{ not json",
    )
    .expect("write");
    for args in [
        vec!["clean", "--force", "--catalog", &path_arg(&catalog)],
        vec!["scan", "--catalog", &path_arg(&catalog)],
        vec!["exclude", "list"],
    ] {
        let out = sb.run(&args);
        assert_eq!(code(&out), 1, "{args:?}: {}{}", stdout(&out), stderr(&out));
        assert!(
            stderr(&out).contains("damaged"),
            "{args:?}: {}",
            stderr(&out)
        );
    }
    assert!(
        sb.exists("junk/a.bin") && sb.exists("junk/keep.bin"),
        "nothing was deleted"
    );
}

#[test]
fn a_command_that_is_not_allowed_is_held_back_in_the_plan() {
    let sb = Sandbox::new();
    let catalog = sb.catalog(json!([rule(
        "evil",
        json!({"type": "command", "command": ["cmd.exe", "/c", "echo", "hi"]}),
        false,
        json!({})
    )]));
    let out = sb.run(&[
        "clean",
        "--dry-run",
        "--rule",
        "evil",
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert_eq!(code(&out), 0);
    assert!(stdout(&out).contains("held back"), "{}", stdout(&out));
    assert!(
        stdout(&out).contains("not on the allowlist"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn scan_still_reports_sizes_and_deletes_nothing() {
    let (sb, catalog) = standard_sandbox();
    let out = sb.run(&["scan", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(
        stdout(&out).contains("total reclaimable"),
        "{}",
        stdout(&out)
    );
    assert!(sb.exists("junk/a.bin"));
}

#[cfg(windows)]
#[test]
fn a_file_in_use_gives_exit_code_1_and_the_rest_is_still_cleaned() {
    use std::os::windows::fs::OpenOptionsExt;
    let (sb, catalog) = standard_sandbox();
    // Hold one file open with no sharing, so Windows refuses to delete it.
    let _handle = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(sb.dir.join("junk").join("a.bin"))
        .expect("open exclusively");
    let out = sb.run(&["clean", "--force", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 1, "{}{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("in use by another program"), "{text}");
    assert!(sb.exists("junk/a.bin"), "the locked file stays");
    assert!(
        !sb.exists("junk/keep.bin") && !sb.exists("junk/sub"),
        "everything else is cleaned"
    );
}

#[test]
fn high_risk_command_plans_need_the_flag() {
    let sb = Sandbox::new();
    let catalog = sb.catalog(json!([rule(
        "old-windows",
        json!({"type": "command", "command": ["fusionpc", "disk-cleanup", "Previous Installations"]}),
        false,
        json!({"risk": "high"})
    )]));
    let plain = sb.run(&[
        "clean",
        "--dry-run",
        "--rule",
        "old-windows",
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert!(
        stdout(&plain).contains("needs --confirm-high-risk"),
        "{}",
        stdout(&plain)
    );
    let confirmed = sb.run(&[
        "clean",
        "--dry-run",
        "--confirm-high-risk",
        "--rule",
        "old-windows",
        "--catalog",
        &path_arg(&catalog),
    ]);
    let text = stdout(&confirmed);
    assert!(
        text.contains(r#"fusionpc disk-cleanup "Previous Installations""#),
        "{text}"
    );
    assert!(text.contains("create a restore point first"), "{text}");
}

#[test]
fn without_a_catalog_file_the_built_in_catalog_is_used() {
    // Run from a folder that has no config/ next to it, as an installed copy would be.
    let sb = Sandbox::new();
    let out = sb.run(&["scan", "--json"]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let value: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert!(value.get("rules").is_some(), "{value}");
    let out = sb.run(&["clean", "--dry-run"]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
}

#[test]
fn a_real_clean_leaves_nothing_the_test_cannot_remove() {
    // The audit folder's permissions let only administrators delete from it. Set on a sandbox's
    // pretend ProgramData, they left every test's folder behind in %TEMP% for good.
    let dir = {
        let (sb, catalog) = standard_sandbox();
        let out = sb.run(&["clean", "--force", "--catalog", &path_arg(&catalog)]);
        assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
        assert!(
            sb.exists("programdata/FusionPC/audit/audit.jsonl"),
            "the clean is in the sandbox's audit log"
        );
        sb.dir.clone()
    };
    assert!(!dir.exists(), "{} was left behind", dir.display());
}

#[test]
fn project_build_folders_are_cleaned_only_when_chosen_and_only_with_their_proof() {
    let sb = Sandbox::new();
    sb.write(r"repos\app\Cargo.toml", 1);
    sb.write(r"repos\app\src\main.rs", 1);
    sb.write(r"repos\app\target\CACHEDIR.TAG", 1);
    sb.write(r"repos\app\target\debug\app.exe", 100);
    sb.write(r"repos\notes\Cargo.toml", 1);
    sb.write(r"repos\notes\target\plan.txt", 1);
    let target = json!({
        "type": "project_output", "under": r"%ROOT%\repos", "folder": "target",
        "beside": ["Cargo.toml"], "inside": ["CACHEDIR.TAG"],
    });
    let catalog = sb.catalog(json!([rule(
        "builds",
        target,
        false,
        json!({"risk": "medium", "category": "developer"})
    )]));

    // Not preselected: a plain clean leaves it.
    let out = sb.run(&["clean", "--force", "--catalog", &path_arg(&catalog)]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert!(sb.exists(r"repos\app\target\debug\app.exe"));

    let out = sb.run(&[
        "clean",
        "--force",
        "--rule",
        "builds",
        "--catalog",
        &path_arg(&catalog),
    ]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert!(
        !sb.exists(r"repos\app\target"),
        "the build folder is gone: {}",
        stdout(&out)
    );
    assert!(sb.exists(r"repos\app\src\main.rs"), "the project stays");
    assert!(sb.exists(r"repos\app\Cargo.toml"));
    assert!(
        sb.exists(r"repos\notes\target\plan.txt"),
        "a target folder Cargo did not make stays"
    );
}
