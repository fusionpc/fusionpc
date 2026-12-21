//! End-to-end tests for the utility commands (`space`, `duplicates`, `startup`, `programs`,
//! `uninstall`, `leftovers`, `registry`, `disk`, `drivers`, `health`, `system`, `tweaks`).
//!
//! Two kinds of run, and neither ever changes this PC:
//! - **Sandboxed**: `SystemRoot` and `APPDATA` point into a scratch folder, so no Windows program can
//!   be found and nothing is saved in the real profile. Used for everything that could change state.
//! - **Read-only on the real PC**: only commands that never write (`list`, `scan`, `--json` reports).
//!   Their output is checked for shape, not for what is on the machine running the tests.
//!
//! Test code may start the binary and remove its own scratch folder; the product lints that keep
//! those behind one door each do not apply here.
#![allow(clippy::disallowed_methods, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::Value;

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new() -> Sandbox {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("fusionpc-tools-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create sandbox");
        Sandbox { dir }
    }

    fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, bytes).expect("write");
        path
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fusionpc-cli"));
        command
            .args(args)
            // Every folder FusionPC writes to, so no test writes to the person's own. An empty
            // %LOCALAPPDATA% also hides winget (in WindowsApps there): no real install can start.
            .env("APPDATA", self.dir.join("appdata"))
            .env("LOCALAPPDATA", self.dir.join("localappdata"))
            .env("ProgramData", self.dir.join("programdata"))
            // The profile too: its AppData is never searched for duplicates, and the real one
            // holds this sandbox (under %TEMP%).
            .env("USERPROFILE", self.dir.join("profile"))
            // No events in the real Application log from a test.
            .env("FUSIONPC_NO_EVENTS", "1")
            // Nor the PC's machine-wide backups, found through Windows and not these folders.
            .env("FUSIONPC_SANDBOX", "1")
            .stdin(Stdio::null());
        command
    }

    /// Windows programs cannot be found (`SystemRoot` and `LOCALAPPDATA` are empty folders), so
    /// nothing real can run.
    fn sandboxed(&self, args: &[&str]) -> Output {
        self.command(args)
            .env("SystemRoot", self.dir.join("windows"))
            .output()
            .expect("run fusionpc")
    }

    /// The real `SystemRoot`, for read-only commands only.
    fn read_only(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run fusionpc")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn code(out: &Output) -> i32 {
    out.status.code().expect("exit code")
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn errors(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("not JSON ({e}): {}", text(out)))
}

fn arg(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

// ----- space -----

#[test]
fn space_lists_the_biggest_folders_and_files() {
    let sb = Sandbox::new();
    sb.write("big/a.bin", &vec![1u8; 5000]);
    sb.write("big/deep/b.bin", &vec![1u8; 3000]);
    sb.write("small/c.bin", &[1u8; 10]);
    let out = sb.sandboxed(&["space", &arg(&sb.dir), "--top", "5"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let shown = text(&out);
    let big = shown.find("big").expect("big listed");
    let small = shown.find("small").expect("small listed");
    assert!(big < small, "largest first: {shown}");
    assert!(
        shown.contains("Largest files:") && shown.contains("a.bin"),
        "{shown}"
    );
}

#[test]
fn space_json_has_the_report_fields() {
    let sb = Sandbox::new();
    sb.write("x/y.bin", &[1u8; 100]);
    let out = sb.sandboxed(&["space", &arg(&sb.dir), "--json"]);
    assert_eq!(code(&out), 0);
    let report = json(&out);
    assert_eq!(report["total"], 100);
    assert!(report["entries"].is_array() && report["largest"].is_array());
}

#[test]
fn space_of_a_missing_folder_says_so_and_still_succeeds() {
    let sb = Sandbox::new();
    let out = sb.sandboxed(&["space", &arg(&sb.dir.join("nope"))]);
    assert_eq!(code(&out), 0);
    assert!(text(&out).contains("could not be read"), "{}", text(&out));
}

// ----- duplicates -----

#[test]
fn duplicates_are_listed_with_one_copy_kept_and_nothing_is_removed_without_the_flag() {
    let sb = Sandbox::new();
    let a = sb.write("a/one.bin", b"identical contents here");
    let b = sb.write("b/two.bin", b"identical contents here");
    sb.write("c/other.bin", b"something different!!!");
    let out = sb.sandboxed(&["duplicates", &arg(&sb.dir), "--min-size-kb", "0"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let shown = text(&out);
    assert!(shown.contains("keep") && shown.contains("extra"), "{shown}");
    assert!(shown.contains("--remove"), "{shown}");
    assert!(a.exists() && b.exists(), "listing never removes");
}

#[test]
fn the_keep_option_and_protected_folders_choose_which_copy_is_marked_to_keep() {
    let sb = Sandbox::new();
    sb.write("long/deeper/path/one.bin", b"identical contents here");
    sb.write("b/two.bin", b"identical contents here");
    let kept_line = |out: &Output| -> String {
        text(out)
            .lines()
            .find(|l| l.trim_start().starts_with("keep"))
            .expect("a keep line")
            .to_string()
    };
    let out = sb.sandboxed(&[
        "duplicates",
        &arg(&sb.dir),
        "--min-size-kb",
        "0",
        "--keep",
        "shortest",
    ]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(kept_line(&out).contains("two.bin"), "{}", text(&out));
    let protect = arg(&sb.dir.join("long"));
    let out = sb.sandboxed(&[
        "duplicates",
        &arg(&sb.dir),
        "--min-size-kb",
        "0",
        "--keep",
        "shortest",
        "--protect",
        &protect,
    ]);
    assert!(kept_line(&out).contains("one.bin"), "{}", text(&out));
    let bad = sb.sandboxed(&["duplicates", &arg(&sb.dir), "--keep", "random"]);
    assert_ne!(code(&bad), 0);
}

#[test]
fn removing_duplicates_without_a_terminal_or_force_is_refused() {
    let sb = Sandbox::new();
    let a = sb.write("a/one.bin", b"identical contents here");
    let b = sb.write("b/two.bin", b"identical contents here");
    let out = sb.sandboxed(&[
        "duplicates",
        &arg(&sb.dir),
        "--min-size-kb",
        "0",
        "--remove",
    ]);
    assert_eq!(code(&out), 1);
    assert!(errors(&out).contains("--force"), "{}", errors(&out));
    assert!(a.exists() && b.exists());
}

#[test]
fn duplicates_json_reports_groups_and_a_search_needs_a_folder() {
    let sb = Sandbox::new();
    sb.write("a.bin", b"same same same same");
    sb.write("b.bin", b"same same same same");
    let out = sb.sandboxed(&["duplicates", &arg(&sb.dir), "--min-size-kb", "0", "--json"]);
    let report = json(&out);
    assert_eq!(report["groups"].as_array().map(Vec::len), Some(1));
    let none = sb.sandboxed(&["duplicates"]);
    assert_eq!(code(&none), 2, "clap rejects a missing folder");
}

// ----- startup -----

#[test]
fn startup_list_runs_and_unknown_items_are_errors() {
    let sb = Sandbox::new();
    let list = sb.read_only(&["startup", "list"]);
    assert_eq!(code(&list), 0, "{}", errors(&list));
    let missing = sb.read_only(&["startup", "disable", "no-such-startup-item-7f3a9c"]);
    assert_eq!(code(&missing), 1);
    assert!(
        errors(&missing).contains("no startup item"),
        "{}",
        errors(&missing)
    );
    let remove = sb.read_only(&[
        "startup",
        "remove",
        "no-such-startup-item-7f3a9c",
        "--force",
    ]);
    assert_eq!(code(&remove), 1);
}

#[test]
fn removed_startup_items_are_listed_and_one_for_every_account_is_never_put_back_from_your_folder() {
    let sb = Sandbox::new();
    let none = sb.read_only(&["startup", "removed"]);
    assert_eq!(code(&none), 0, "{}", errors(&none));
    assert!(
        text(&none).contains("No removed startup item"),
        "{}",
        text(&none)
    );
    // A copy of an item for every account in the person's own folder, where any program can
    // write: FusionPC never keeps one there, so it is neither listed nor put back.
    sb.write(
        "appdata/FusionPC/startup-removed.json",
        br#"[{"entry":{"name":"FusionPCPlanted","command":"C:\\evil.exe","source":"MachineRegistry","enabled":true},"run":{"kind":1,"data":[]},"approved":null,"when":0}]"#,
    );
    let listed = sb.read_only(&["startup", "removed"]);
    assert_eq!(code(&listed), 0, "{}", errors(&listed));
    assert!(
        !text(&listed).contains("FusionPCPlanted"),
        "{}",
        text(&listed)
    );
    let back = sb.read_only(&["startup", "put-back", "FusionPCPlanted", "--force"]);
    assert_eq!(code(&back), 1);
    assert!(
        errors(&back).contains("no removed startup item"),
        "{}",
        errors(&back)
    );
}

#[test]
fn extension_entries_list_runs_and_one_for_every_account_is_never_put_back_from_your_folder() {
    let sb = Sandbox::new();
    let list = sb.read_only(&["extension-entries", "list", "--json"]);
    assert_eq!(code(&list), 0, "{}", errors(&list));
    assert!(json(&list).is_array());
    // Copies of entries for every account live outside the sandbox, so this PC may list some.
    let before = sb.read_only(&["extension-entries", "removed"]);
    assert_eq!(code(&before), 0, "{}", errors(&before));
    sb.write(
        "appdata/FusionPC/extension-entries-removed.json",
        br#"[{"entry":{"browser":"Edge","id":"fusionpcplantedidfusionpcplanted","hive":"LocalMachine","view":"Native","key":"Software\\Microsoft\\Edge\\Extensions","value":null,"source":"https://example.com","policy":false},"values":[],"when":0}]"#,
    );
    let listed = sb.read_only(&["extension-entries", "removed"]);
    assert!(
        !text(&listed).contains("fusionpcplanted"),
        "{}",
        text(&listed)
    );
    let back = sb.read_only(&[
        "extension-entries",
        "put-back",
        "fusionpcplantedidfusionpcplanted",
        "--force",
    ]);
    assert_eq!(code(&back), 1);
    assert!(errors(&back).contains("no entry"), "{}", errors(&back));
}

// ----- programs, uninstall, leftovers -----

#[test]
fn programs_json_is_a_list_of_programs() {
    let sb = Sandbox::new();
    let out = sb.read_only(&["programs", "--json"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let list = json(&out);
    for program in list.as_array().expect("a list") {
        assert!(
            program["name"].is_string() && program["uninstall"].is_string()
                || program["quiet_uninstall"].is_string()
        );
    }
}

#[test]
fn uninstalling_or_cleaning_up_after_a_program_that_is_not_there_is_an_error_or_nothing() {
    let sb = Sandbox::new();
    let uninstall = sb.read_only(&["uninstall", "No Such Program 7f3a9c", "--force"]);
    assert_eq!(code(&uninstall), 1);
    assert!(
        errors(&uninstall).contains("no installed program"),
        "{}",
        errors(&uninstall)
    );
    let leftovers = sb.read_only(&["leftovers", "No Such Program 7f3a9c"]);
    assert_eq!(code(&leftovers), 0);
    assert!(
        text(&leftovers).contains("Nothing named"),
        "{}",
        text(&leftovers)
    );
    // The command the app's review gives a terminal opened as administrator parses, and finds
    // and removes nothing here either.
    let detailed = sb.read_only(&[
        "leftovers",
        "No Such Program 7f3a9c",
        "--remove",
        "--publisher",
        "Nobody 7f3a9c",
        "--installed",
        "20260101",
        "--location",
        r"C:\Program Files\No Such Program 7f3a9c",
    ]);
    assert_eq!(code(&detailed), 0, "{}", errors(&detailed));
    assert!(
        text(&detailed).contains("Nothing named"),
        "{}",
        text(&detailed)
    );
}

// ----- registry -----

#[test]
fn a_registry_scan_reports_and_fixing_needs_a_confirmation() {
    let sb = Sandbox::new();
    let scan = sb.read_only(&["registry", "scan"]);
    assert_eq!(code(&scan), 0, "{}", errors(&scan));
    let shown = text(&scan);
    assert!(
        shown.contains("No dead entries") || shown.contains("dead entr"),
        "{shown}"
    );
    // Fixing without a terminal and without --force must refuse before changing anything. (If the
    // PC has no dead entries, or only ones marked "check first", there is nothing to confirm, and
    // it says so.)
    let fix = sb.read_only(&["registry", "fix"]);
    if shown.contains("No dead entries") || text(&fix).contains("Nothing low-risk to remove") {
        assert_eq!(code(&fix), 0, "{}", errors(&fix));
    } else {
        assert_eq!(code(&fix), 1);
        assert!(errors(&fix).contains("--force"), "{}", errors(&fix));
    }
    assert!(
        !sb.dir.join("appdata").exists(),
        "no backup folder was created by a refused fix"
    );
}

#[test]
fn registry_backups_start_empty_and_restoring_nothing_is_an_error() {
    let sb = Sandbox::new();
    let backups = sb.sandboxed(&["registry", "backups"]);
    assert_eq!(code(&backups), 0);
    assert!(text(&backups).contains("No backups yet"));
    let restore = sb.sandboxed(&["registry", "restore"]);
    assert_eq!(code(&restore), 1);
    assert!(
        errors(&restore).contains("no backup"),
        "{}",
        errors(&restore)
    );
}

#[test]
fn restoring_a_damaged_backup_fails_cleanly() {
    let sb = Sandbox::new();
    let file = sb.write("bad.json", b"{ not a backup");
    let out = sb.sandboxed(&["registry", "restore", &arg(&file)]);
    assert_eq!(code(&out), 1);
    assert!(!errors(&out).is_empty());
}

// ----- privacy -----

#[test]
fn privacy_lists_the_history_items_and_clearing_needs_a_confirmation_and_a_known_name() {
    let sb = Sandbox::new();
    let list = sb.read_only(&["privacy", "list"]);
    assert_eq!(code(&list), 0, "{}", errors(&list));
    for id in ["run-history", "typed-paths", "recent-documents-list"] {
        assert!(text(&list).contains(id), "{id} in {}", text(&list));
    }
    let nothing = sb.sandboxed(&["privacy", "clear"]);
    assert_eq!(code(&nothing), 1);
    assert!(
        errors(&nothing).contains("name the lists"),
        "{}",
        errors(&nothing)
    );
    let refused = sb.sandboxed(&["privacy", "clear", "run-history"]);
    assert_eq!(code(&refused), 1);
    assert!(errors(&refused).contains("--force"), "{}", errors(&refused));
    assert!(
        !sb.dir.join("appdata").exists(),
        "no backup was made by a refused clear"
    );
}

#[test]
fn privacy_backups_start_empty_and_restoring_nothing_is_an_error() {
    let sb = Sandbox::new();
    let backups = sb.sandboxed(&["privacy", "backups"]);
    assert_eq!(code(&backups), 0);
    assert!(text(&backups).contains("No backups yet"));
    let restore = sb.sandboxed(&["privacy", "restore"]);
    assert_eq!(code(&restore), 1);
    assert!(
        errors(&restore).contains("no backup"),
        "{}",
        errors(&restore)
    );
}

// ----- your own rules -----

#[test]
fn your_own_rules_are_added_listed_used_by_scan_and_clean_and_removed() {
    let sb = Sandbox::new();
    let folder = sb.dir.join("mess").join("temp");
    sb.write("mess/temp/old.tmp", b"0123456789");
    sb.write("mess/temp/keep.txt", b"0123456789");
    let catalog = sb.write(
        "catalog.json",
        br#"{"version":1,"protected_paths":["C:\\Windows\\System32"],"rules":[]}"#,
    );
    let add = sb.sandboxed(&[
        "rules",
        "add",
        "--name",
        "My temp files",
        "--folder",
        &arg(&folder),
        "--pattern",
        "*.tmp",
    ]);
    assert_eq!(code(&add), 0, "{}{}", text(&add), errors(&add));
    let list = sb.sandboxed(&["rules", "list"]);
    assert!(
        text(&list).contains("My temp files") && text(&list).contains("*.tmp"),
        "{}",
        text(&list)
    );

    // It is found by the scan, but never preselected, so a plain clean leaves it alone.
    let scan = sb.sandboxed(&["scan", "--json", "--catalog", &arg(&catalog)]);
    assert!(
        text(&scan).contains("custom-my-temp-files-1"),
        "{}",
        text(&scan)
    );
    let plain = sb.sandboxed(&["clean", "--force", "--catalog", &arg(&catalog)]);
    assert_eq!(code(&plain), 0, "{}", errors(&plain));
    assert!(
        folder.join("old.tmp").exists(),
        "not preselected, so not cleaned"
    );

    let named = sb.sandboxed(&[
        "clean",
        "--force",
        "--rule",
        "custom-my-temp-files-1",
        "--catalog",
        &arg(&catalog),
    ]);
    assert_eq!(code(&named), 0, "{}{}", text(&named), errors(&named));
    assert!(
        !folder.join("old.tmp").exists(),
        "the named rule cleaned it"
    );
    assert!(folder.join("keep.txt").exists(), "only the pattern matched");

    let remove = sb.sandboxed(&["rules", "remove", "1"]);
    assert_eq!(code(&remove), 0);
    assert!(text(&sb.sandboxed(&["rules", "list"])).contains("No rules of your own"));
}

#[test]
fn dangerous_rules_are_refused_when_added_and_a_damaged_file_stops_scans() {
    let sb = Sandbox::new();
    for folder in ["C:\\", "C:\\Windows", "relative\\path"] {
        let out = sb.sandboxed(&["rules", "add", "--name", "x", "--folder", folder]);
        assert_eq!(code(&out), 1, "{folder}");
    }
    assert!(!sb.dir.join("appdata").exists(), "nothing was saved");
    sb.write("appdata/FusionPC/custom-rules.json", b"{ not json");
    let catalog = sb.write(
        "catalog.json",
        br#"{"version":1,"protected_paths":["C:\\Windows\\System32"],"rules":[]}"#,
    );
    let scan = sb.sandboxed(&["scan", "--catalog", &arg(&catalog)]);
    assert_eq!(code(&scan), 1);
    assert!(errors(&scan).contains("damaged"), "{}", errors(&scan));
}

// ----- disk -----

#[test]
fn disk_list_shows_drives_and_bad_drive_names_never_reach_a_program() {
    let sb = Sandbox::new();
    let list = sb.read_only(&["disk", "list"]);
    assert_eq!(code(&list), 0);
    assert!(text(&list).contains(":\\"), "{}", text(&list));
    for bad in ["C:\\Users", "..", "X"] {
        let out = sb.sandboxed(&["disk", "optimize", bad]);
        assert_eq!(code(&out), 1, "{bad}");
        assert!(
            errors(&out).contains("not a drive"),
            "{bad}: {}",
            errors(&out)
        );
    }
}

#[test]
fn wiping_free_space_needs_a_confirmation_and_never_starts_in_the_sandbox() {
    let sb = Sandbox::new();
    let refused = sb.sandboxed(&["disk", "wipe", "C:"]);
    assert_eq!(code(&refused), 1);
    assert!(errors(&refused).contains("--force"), "{}", errors(&refused));
    // With --force the sandbox is still not the real Windows, so nothing is wiped.
    let forced = sb.sandboxed(&["disk", "wipe", "C:", "--force"]);
    assert_eq!(code(&forced), 1);
    assert!(
        errors(&forced).contains("not the real Windows folder"),
        "{}",
        errors(&forced)
    );
}

// ----- drivers, health, system -----

#[test]
fn drivers_health_and_system_reports_have_their_documented_shape() {
    let sb = Sandbox::new();
    let drivers = sb.read_only(&["drivers", "--json"]);
    assert_eq!(code(&drivers), 0, "{}", errors(&drivers));
    let report = json(&drivers);
    assert!(report["drivers"].is_array() && report["total"].is_number());

    let health = sb.read_only(&["health", "--json"]);
    assert_eq!(code(&health), 0, "{}", errors(&health));
    let report = json(&health);
    assert!(report["findings"].is_array() && report["fine"].is_array());

    let system = sb.read_only(&["system", "--json"]);
    assert_eq!(code(&system), 0);
    let info = json(&system);
    assert!(info["platform"]["native"].is_string() && info["name"].is_string());
}

#[test]
fn the_quick_score_reads_every_area_and_leaves_the_slow_parts_unmeasured() {
    let sb = Sandbox::new();
    let out = sb.read_only(&["score", "--quick", "--json"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let report = json(&out);
    let score = report["score"].as_u64().expect("a score");
    assert!(score <= 100);
    let areas = report["areas"].as_array().expect("areas");
    let names: Vec<&str> = areas.iter().filter_map(|a| a["area"].as_str()).collect();
    assert_eq!(
        names,
        ["Speed", "Space", "Security", "Privacy", "Up to date"]
    );
    let up_to_date = &areas[4];
    assert_eq!(up_to_date["status"], "not measured", "{up_to_date}");
    let text_out = sb.read_only(&["score", "--quick"]);
    assert!(
        text(&text_out).starts_with("Health "),
        "{}",
        text(&text_out)
    );
}

#[test]
fn ignite_without_yes_only_lists_its_steps() {
    let sb = Sandbox::new();
    let out = sb.read_only(&["ignite"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let said = text(&out);
    assert!(
        said.starts_with("Nothing to ignite") || said.contains("Run again with --yes"),
        "{said}"
    );
}

#[test]
fn the_last_ignition_is_shown_and_put_back_only_with_yes() {
    let sb = Sandbox::new();
    let none = sb.sandboxed(&["ignite", "--last"]);
    assert_eq!(code(&none), 0, "{}", errors(&none));
    assert!(
        text(&none).starts_with("Ignite has not run yet"),
        "{}",
        text(&none)
    );
    let record = serde_json::json!({
        "at": 1_700_000_000u64,
        "before": { "score": 70, "free": 1_000_000_000u64, "startup_on": 9 },
        "after": { "score": 80, "free": 2_000_000_000u64, "startup_on": 8 },
        "done": [
            { "kind": "cleaned", "bytes": 1_000_000_000u64 },
            { "kind": "startup", "entry": {
                "name": "FusionPCTestEntry", "command": "C:\\none.exe",
                "source": "UserRegistry", "enabled": true } }
        ]
    });
    sb.write(
        "appdata/FusionPC/last-ignition.json",
        record.to_string().as_bytes(),
    );
    let shown = sb.sandboxed(&["ignite", "--last"]);
    assert_eq!(code(&shown), 0, "{}", errors(&shown));
    let said = text(&shown);
    assert!(
        said.contains("stopped 1 app starting with Windows"),
        "{said}"
    );
    assert!(said.contains("Score: 70 before, 80 after"), "{said}");
    assert!(said.contains("ignite --put-back"), "{said}");
    // Without --yes it only says what it would do, and the record stays as it was.
    let asked = sb.sandboxed(&["ignite", "--put-back"]);
    assert_eq!(code(&asked), 0, "{}", errors(&asked));
    let said = text(&asked);
    assert!(
        said.contains("Let FusionPCTestEntry start with Windows again")
            && said.contains("gone for good")
            && said.contains("Run again with --yes"),
        "{said}"
    );
    let kept: Value = serde_json::from_str(
        &std::fs::read_to_string(sb.dir.join("appdata/FusionPC/last-ignition.json")).unwrap(),
    )
    .unwrap();
    assert!(kept["put_back"].is_null(), "{kept}");
    // An ignition of only junk has nothing to put back.
    let junk_only = serde_json::json!({
        "at": 1_700_000_000u64,
        "before": {},
        "done": [{ "kind": "cleaned", "bytes": 5 }]
    });
    sb.write(
        "appdata/FusionPC/last-ignition.json",
        junk_only.to_string().as_bytes(),
    );
    let nothing = sb.sandboxed(&["ignite", "--put-back", "--yes"]);
    assert_eq!(code(&nothing), 0, "{}", errors(&nothing));
    assert!(
        text(&nothing).starts_with("Nothing to put back"),
        "{}",
        text(&nothing)
    );
}

#[test]
fn the_health_text_report_names_the_windows_version() {
    let sb = Sandbox::new();
    let out = sb.read_only(&["health"]);
    assert_eq!(code(&out), 0);
    assert!(text(&out).contains("Windows"), "{}", text(&out));
    assert!(
        text(&out).contains("Fine:") || text(&out).contains("attention"),
        "{}",
        text(&out)
    );
}

// ----- tweaks -----

#[test]
fn tweaks_list_groups_the_optimizations_and_unknown_ones_are_refused() {
    let sb = Sandbox::new();
    let list = sb.read_only(&["tweaks", "list"]);
    assert_eq!(code(&list), 0, "{}", errors(&list));
    let shown = text(&list);
    for group in ["Explorer", "Speed", "Privacy"] {
        assert!(shown.contains(group), "{group} in {shown}");
    }
    assert!(shown.contains("show-file-extensions"), "{shown}");
    // Each line says its risk, and --risk lists only those up to that level.
    assert!(
        shown.contains("Cosmetic") && shown.contains("Caution"),
        "{shown}"
    );
    let safe = sb.read_only(&["tweaks", "list", "--risk", "safe"]);
    assert_eq!(code(&safe), 0, "{}", errors(&safe));
    let safe = text(&safe);
    assert!(safe.contains("show-file-extensions"), "{safe}");
    assert!(
        !safe.contains("Moderate") && !safe.contains("Caution"),
        "{safe}"
    );
    assert!(!safe.contains("no-automatic-updates"), "{safe}");
    // Each level lists those up to it, and only those.
    let level = |risk: &str| text(&sb.read_only(&["tweaks", "list", "--risk", risk]));
    let cosmetic = level("cosmetic");
    assert!(
        cosmetic.contains("show-file-extensions") && !cosmetic.contains(" Safe "),
        "{cosmetic}"
    );
    let moderate = level("moderate");
    assert!(
        moderate.contains("Moderate") && !moderate.contains("Caution"),
        "{moderate}"
    );
    assert!(level("caution").contains("no-automatic-updates"));
    let bad = sb.read_only(&["tweaks", "list", "--risk", "risky"]);
    assert_eq!(code(&bad), 2, "{}", errors(&bad));
    // Unknown ids fail before anything is written (this does not touch the registry).
    for verb in ["on", "off"] {
        let out = sb.sandboxed(&["tweaks", verb, "no-such-tweak"]);
        assert_eq!(code(&out), 1);
        assert!(
            errors(&out).contains("no optimization named"),
            "{}",
            errors(&out)
        );
    }
    assert!(!sb.dir.join("appdata").exists(), "no undo file was written");
}

#[test]
fn tweaks_save_writes_a_settings_file_and_load_reviews_it_before_changing_anything() {
    let sb = Sandbox::new();
    // Saving only reads the settings.
    let file = sb.dir.join("mine.fusionpc.json");
    let saved = sb.read_only(&["tweaks", "save", &arg(&file)]);
    assert_eq!(code(&saved), 0, "{}", errors(&saved));
    assert!(text(&saved).starts_with("Saved "), "{}", text(&saved));
    let written: Value =
        serde_json::from_slice(&std::fs::read(&file).expect("saved")).expect("JSON");
    assert_eq!(written["kind"], "fusionpc-optimizations");
    assert_eq!(written["format"], 1);
    // A file that is there is replaced only when asked.
    std::fs::write(&file, b"keep me").expect("written");
    let again = sb.read_only(&["tweaks", "save", &arg(&file)]);
    assert_eq!(code(&again), 1);
    assert!(errors(&again).contains("refusing"), "{}", errors(&again));
    assert_eq!(std::fs::read(&file).expect("kept"), b"keep me");

    // Another program's file, or ids this FusionPC does not know: nothing to switch on.
    let foreign = sb.write("foreign.json", br#"{"settings": ["dark"]}"#);
    let out = sb.sandboxed(&["tweaks", "load", &arg(&foreign)]);
    assert_eq!(code(&out), 1);
    assert!(
        errors(&out).contains("not a FusionPC settings file"),
        "{}",
        errors(&out)
    );
    let unknown = sb.write(
        "unknown.fusionpc.json",
        br#"{"kind": "fusionpc-optimizations", "format": 1, "optimizations": ["gone-since-0-3"]}"#,
    );
    let out = sb.sandboxed(&["tweaks", "load", &arg(&unknown)]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let shown = text(&out);
    assert!(
        shown.contains("Not in this version of FusionPC (1):\n  gone-since-0-3"),
        "{shown}"
    );
    assert!(shown.contains("Nothing to switch on."), "{shown}");

    // Every optimization in the catalog: some are off on any PC, and without --force (and no
    // terminal to ask in) the review is shown and nothing is switched.
    let catalog: Value =
        serde_json::from_str(include_str!("../../../config/tweaks.json")).expect("the catalog");
    let ids: Vec<&str> = catalog["tweaks"]
        .as_array()
        .expect("tweaks")
        .iter()
        .filter_map(|t| t["id"].as_str())
        .collect();
    let every = serde_json::json!({
        "kind": "fusionpc-optimizations", "format": 1, "optimizations": ids,
    });
    let every = sb.write("every.fusionpc.json", every.to_string().as_bytes());
    let out = sb.sandboxed(&["tweaks", "load", &arg(&every)]);
    if text(&out).contains("Will switch on (") {
        assert_eq!(code(&out), 1, "{}", text(&out));
        assert!(errors(&out).contains("refusing"), "{}", errors(&out));
    } else {
        // A PC with every one it can switch already on: nothing to ask.
        assert_eq!(code(&out), 0, "{}", errors(&out));
        assert!(
            text(&out).contains("Nothing to switch on."),
            "{}",
            text(&out)
        );
    }
    assert!(!sb.dir.join("appdata").exists(), "no undo file was written");
}

#[test]
fn tweaks_show_names_each_value_and_what_switching_off_puts_back() {
    let sb = Sandbox::new();
    let out = sb.read_only(&["tweaks", "show", "show-file-extensions"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let shown = text(&out);
    assert!(shown.starts_with("Show file extensions\n"), "{shown}");
    assert!(
        shown.contains(
            r"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\HideFileExt: sets 0, now "
        ),
        "{shown}"
    );
    // The sandbox has no undo record, so it says what switching on or off would do.
    assert!(shown.contains("switching"), "{shown}");
    let out = sb.read_only(&["tweaks", "show", "no-such-tweak"]);
    assert_eq!(code(&out), 1);
    assert!(
        errors(&out).contains("no optimization named"),
        "{}",
        errors(&out)
    );
    assert!(!sb.dir.join("appdata").exists(), "nothing was written");
}

// ----- everything has help -----

#[test]
fn every_tool_command_has_help_that_exits_cleanly() {
    let sb = Sandbox::new();
    for command in [
        "space",
        "duplicates",
        "startup",
        "programs",
        "uninstall",
        "leftovers",
        "registry",
        "disk",
        "drivers",
        "health",
        "system",
        "tweaks",
        "exclude",
        "shred",
        "force-delete",
        "restore-points",
        "repair",
        "apps",
        "background",
        "extensions",
        "updates",
        "install",
        "driver-backup",
        "driver-restore",
        "power",
        "care",
        "boot",
        "doctor",
        "version",
        "completions",
        "schedule",
        "history",
    ] {
        let out = sb.sandboxed(&[command, "--help"]);
        assert_eq!(code(&out), 0, "{command}: {}", errors(&out));
        assert!(text(&out).contains("Usage"), "{command}");
    }
}

// ----- files, restore points -----

#[test]
fn shred_overwrites_and_removes_a_file_and_refuses_important_places() {
    let sb = Sandbox::new();
    let file = sb.write("secret/a.txt", b"hello");
    let out = sb.sandboxed(&["shred", file.to_str().expect("utf8")]);
    assert_ne!(code(&out), 0, "no terminal and no --force must refuse");
    assert!(file.exists());
    let out = sb.sandboxed(&[
        "shred",
        "--force",
        "--passes",
        "1",
        file.to_str().expect("utf8"),
    ]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(!file.exists());
    let out = sb.sandboxed(&["shred", "--force", "C:\\"]);
    assert_ne!(code(&out), 0);
    let out = sb.sandboxed(&["shred", "--force", "--passes", "9", r"C:\x"]);
    assert!(errors(&out).contains("passes"), "{}", errors(&out));
}

#[test]
fn force_delete_removes_a_folder_and_honours_exclusions() {
    let sb = Sandbox::new();
    let kept = sb.write("keep/b.txt", b"x");
    let gone = sb.write("gone/c.txt", b"x");
    let out = sb.sandboxed(&[
        "exclude",
        "add",
        kept.parent().expect("p").to_str().expect("utf8"),
    ]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let out = sb.sandboxed(&[
        "force-delete",
        "--force",
        kept.parent().expect("p").to_str().expect("utf8"),
    ]);
    assert_ne!(code(&out), 0);
    assert!(kept.exists());
    let out = sb.sandboxed(&[
        "force-delete",
        "--force",
        gone.parent().expect("p").to_str().expect("utf8"),
    ]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(!gone.exists());
}

#[test]
fn restore_points_never_reach_windows_in_the_sandbox() {
    let sb = Sandbox::new();
    let out = sb.sandboxed(&["restore-points", "list"]);
    assert_ne!(code(&out), 0);
    let out = sb.sandboxed(&["restore-points", "delete-oldest", "--force", r"C:\Windows"]);
    assert_ne!(code(&out), 0);
}

#[test]
fn repairs_are_listed_a_dry_run_only_prints_and_a_real_run_never_reaches_windows_in_the_sandbox() {
    let sb = Sandbox::new();
    let out = sb.sandboxed(&["repair", "list", "--json"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let names: Vec<String> = json(&out)
        .as_array()
        .expect("a list")
        .iter()
        .map(|r| r["name"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        names,
        ["system-files", "windows-update", "network", "clock"]
    );
    let out = sb.sandboxed(&["repair", "run", "windows-update", "--dry-run"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(
        text(&out).contains("renamed, not deleted"),
        "{}",
        text(&out)
    );
    let out = sb.sandboxed(&["repair", "run", "no-such-repair", "--dry-run"]);
    assert_ne!(code(&out), 0);
    // Without administrator rights it is refused; with them (a CI runner) the sandbox has no
    // Windows programs, so nothing can start either way.
    let out = sb.sandboxed(&["repair", "run", "clock", "--force"]);
    assert_ne!(code(&out), 0, "{}", text(&out));
    // Repair WinGet: the dry run says what it would do; without --force and nobody to answer,
    // it asks and so does nothing.
    let out = sb.sandboxed(&["repair", "winget", "--dry-run"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(
        text(&out).contains("Would register App Installer"),
        "{}",
        text(&out)
    );
    let out = sb.sandboxed(&["repair", "winget"]);
    assert_ne!(code(&out), 0, "{}", text(&out));
}

#[test]
fn install_lists_searches_and_dry_runs_only_catalog_programs_and_never_reaches_winget_in_the_sandbox()
 {
    let sb = Sandbox::new();
    let out = sb.sandboxed(&["install", "list", "--json"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(json(&out).as_array().is_some_and(|list| list.len() >= 30));
    let out = sb.sandboxed(&["install", "search", "password"]);
    assert!(text(&out).contains("Bitwarden.Bitwarden"), "{}", text(&out));
    let out = sb.sandboxed(&["install", "show", "firefox"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(text(&out).contains("Mozilla.Firefox from the winget source"));
    let out = sb.sandboxed(&["install", "run", "--set", "gaming", "--dry-run"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    // The Gaming set: its stores, Discord, Playnite, the runtimes and MSI Afterburner, one dry-run
    // line each.
    assert_eq!(text(&out).lines().count(), 9, "{}", text(&out));
    // Anything outside the list is refused before winget is even looked for.
    let out = sb.sandboxed(&["install", "run", "Evil.Package", "--dry-run"]);
    assert_ne!(code(&out), 0);
    // Installing is a real WinGet call, which the sandbox cannot stop, so the test never runs one
    // for a real program (it would install it on the PC running the tests). Outside the list it
    // is refused before WinGet is asked.
    let out = sb.sandboxed(&["install", "run", "Evil.Package", "--force"]);
    assert_ne!(code(&out), 0, "{}", text(&out));
}

#[test]
fn windows_apps_are_listed_without_powershell_and_never_removed_in_the_sandbox() {
    let sb = Sandbox::new();
    // Listing asks Windows' package manager directly, read-only, so it works anywhere.
    let out = sb.sandboxed(&["apps", "list"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    // Removing is a real Windows call now, so the test names an app no PC has (never a real one,
    // which would be removed from the PC running the tests). The kept ones are refused first.
    let out = sb.sandboxed(&["apps", "remove", "FusionPC.NoSuchApp", "--force"]);
    assert_ne!(code(&out), 0);
    assert!(errors(&out).contains("no app named"), "{}", errors(&out));
    let out = sb.sandboxed(&["apps", "remove", "Microsoft.WindowsStore", "--force"]);
    assert_ne!(code(&out), 0);
    // (A Windows without the Store, like a server, has no such app at all.)
    assert!(
        errors(&out).contains("cannot be removed from here")
            || errors(&out).contains("no app named"),
        "{}",
        errors(&out)
    );
}

#[test]
fn background_commands_never_reach_windows_in_the_sandbox() {
    let sb = Sandbox::new();
    for args in [
        vec!["background", "tasks"],
        vec!["background", "services"],
        vec!["background", "task", "Anything", "off", "--force"],
        vec!["background", "service", "Anything", "manual", "--force"],
    ] {
        let out = sb.sandboxed(&args);
        assert_ne!(code(&out), 0, "{args:?}");
        assert!(
            errors(&out).contains("not the real Windows folder"),
            "{args:?}: {}",
            errors(&out)
        );
    }
    let out = sb.sandboxed(&["background", "service", "x", "disabled"]);
    assert_ne!(code(&out), 0, "only auto and manual are accepted");
}

#[test]
fn extensions_lists_what_the_browsers_have_and_says_so_when_there_are_none() {
    let sb = Sandbox::new();
    let none = sb
        .command(&["extensions", "--json"])
        .env("LOCALAPPDATA", sb.dir.join("local"))
        .env("SystemRoot", sb.dir.join("windows"))
        .output()
        .expect("run");
    assert_eq!(code(&none), 0, "{}", errors(&none));
    let value: Value = serde_json::from_slice(&none.stdout).expect("json");
    assert_eq!(value, serde_json::json!([]));
    sb.write(
        r"local\Google\Chrome\User Data\Default\Extensions\aaaa\1_0\manifest.json",
        br#"{"name":"Sample Ext","version":"1","permissions":["<all_urls>"]}"#,
    );
    let some = sb
        .command(&["extensions"])
        .env("LOCALAPPDATA", sb.dir.join("local"))
        .env("SystemRoot", sb.dir.join("windows"))
        .output()
        .expect("run");
    assert_eq!(code(&some), 0, "{}", errors(&some));
    assert!(text(&some).contains("Sample Ext") && text(&some).contains("reads every site"));
}

#[test]
fn updates_need_a_plain_package_id() {
    let sb = Sandbox::new();
    // Listing asks WinGet's COM interface, read-only; updating is a real WinGet call the sandbox
    // cannot stop, so the test only checks that a bad id is refused before WinGet is asked.
    let out = sb.sandboxed(&["updates", "apply", "x; calc", "--force"]);
    assert_ne!(code(&out), 0);
    assert!(errors(&out).contains("package id"), "{}", errors(&out));
    // `apply` takes one id or --all, never both and never neither. --all itself is never run
    // here: it would update this PC's real programs.
    for args in [
        &["updates", "apply"][..],
        &["updates", "apply", "7zip.7zip", "--all"],
    ] {
        let out = sb.sandboxed(args);
        assert_eq!(code(&out), 2, "{args:?}: {}", errors(&out));
    }
}

#[test]
fn registry_ignore_list_and_backup_deletion_stay_inside_fusionpcs_own_files() {
    let sb = Sandbox::new();
    let out = sb.sandboxed(&["registry", "ignored"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(text(&out).contains("0 ignored entries"), "{}", text(&out));
    let out = sb.sandboxed(&["registry", "ignored", "--clear"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    // A file that is not one of FusionPC's backups is never deleted.
    let stranger = sb.write("registry-1.json", b"{}");
    let out = sb.sandboxed(&["registry", "delete-backup", "--force", &arg(&stranger)]);
    assert_ne!(code(&out), 0);
    assert!(stranger.exists());
    // A damaged ignore list stops scans instead of being ignored.
    sb.write(
        r"appdata\FusionPC\registry-backups\registry-ignored.json",
        b"{ nope",
    );
    let out = sb.read_only(&["registry", "scan"]);
    assert_ne!(code(&out), 0);
}

#[test]
fn driver_backup_and_restore_refuse_bad_folders_and_never_reach_windows_in_the_sandbox() {
    let sb = Sandbox::new();
    // The sandbox's own Windows folder stands in for the real one.
    let inside_windows = arg(&sb.dir.join("windows").join("Drivers"));
    for folder in [r"C:\", inside_windows.as_str(), "relative"] {
        let out = sb.sandboxed(&["driver-backup", folder]);
        assert_ne!(code(&out), 0, "{folder}");
        assert!(
            errors(&out).contains("plain folder"),
            "{folder}: {}",
            errors(&out)
        );
    }
    let good = arg(&sb.dir.join("drivers"));
    let out = sb.sandboxed(&["driver-backup", &good]);
    assert_ne!(code(&out), 0);
    assert!(
        errors(&out).contains("not the real Windows folder"),
        "{}",
        errors(&out)
    );
    let out = sb.sandboxed(&["driver-restore", "--force", &good]);
    assert_ne!(code(&out), 0);
}

#[test]
fn tweak_presets_are_listed_and_unknown_ones_are_refused_before_anything_changes() {
    let sb = Sandbox::new();
    let out = sb.sandboxed(&["tweaks", "presets"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    for id in [
        "quieter-windows",
        "faster-desktop",
        "privacy-first",
        "tidy-explorer",
        "no-ai",
        "gaming",
    ] {
        assert!(text(&out).contains(id), "{id}: {}", text(&out));
    }
    let out = sb.sandboxed(&["tweaks", "preset", "nope", "on", "--force"]);
    assert_ne!(code(&out), 0);
    assert!(errors(&out).contains("no preset"), "{}", errors(&out));
    // Without a terminal and without --force, nothing is touched.
    let out = sb.sandboxed(&["tweaks", "preset", "quieter-windows", "on"]);
    assert_ne!(code(&out), 0);
    assert!(text(&out).contains("will switch on"), "{}", text(&out));
}

#[test]
fn power_commands_never_reach_windows_in_the_sandbox_and_undo_needs_a_record() {
    let sb = Sandbox::new();
    let out = sb.sandboxed(&["power", "list"]);
    assert_ne!(code(&out), 0);
    assert!(
        errors(&out).contains("not the real Windows folder"),
        "{}",
        errors(&out)
    );
    let out = sb.sandboxed(&["power", "set", "Balanced", "--force"]);
    assert_ne!(code(&out), 0);
    let out = sb.sandboxed(&["power", "undo"]);
    assert_ne!(code(&out), 0);
}

#[test]
fn suggested_services_are_listed_and_only_those_can_be_deferred() {
    let sb = Sandbox::new();
    let out = sb.sandboxed(&["background", "defer", "WinDefend", "--force"]);
    assert_ne!(code(&out), 0);
    assert!(errors(&out).contains("suggested list"), "{}", errors(&out));
    let out = sb.sandboxed(&["background", "suggested"]);
    assert_ne!(code(&out), 0, "Windows is not asked in the sandbox");
    assert!(
        errors(&out).contains("not the real Windows folder"),
        "{}",
        errors(&out)
    );
    let out = sb.sandboxed(&["background", "undefer", "SysMain"]);
    assert_ne!(code(&out), 0);
}

#[test]
fn schedule_commands_check_their_input_and_never_reach_task_scheduler_in_the_sandbox() {
    let sb = Sandbox::new();
    for args in [
        vec!["schedule", "set", "weekly", "--on", "funday", "--force"],
        vec!["schedule", "set", "daily", "--at", "25:00", "--force"],
        vec!["schedule", "set", "monthly", "--on", "31", "--force"],
    ] {
        let out = sb.sandboxed(&args);
        assert_ne!(code(&out), 0, "{args:?}");
        assert!(
            !errors(&out).contains("not the real Windows folder"),
            "{args:?}: {}",
            errors(&out)
        );
    }
    let out = sb.sandboxed(&["schedule", "set", "daily", "--force"]);
    assert_ne!(code(&out), 0);
    assert!(
        errors(&out).contains("not the real Windows folder"),
        "{}",
        errors(&out)
    );
    // The rules scheduled care cleans are saved in the sandbox profile.
    let out = sb.sandboxed(&["schedule", "rules", "windows-temp", "browser-cache"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(
        text(&out).contains("windows-temp, browser-cache"),
        "{}",
        text(&out)
    );
    let out = sb.sandboxed(&["schedule", "rules", "--clear"]);
    assert!(text(&out).contains("default rules"), "{}", text(&out));
}

#[test]
fn boot_never_reads_the_real_log_in_the_sandbox() {
    let sb = Sandbox::new();
    let out = sb.sandboxed(&["boot"]);
    assert_ne!(code(&out), 0);
    assert!(
        errors(&out).contains("not the real Windows folder"),
        "{}",
        errors(&out)
    );
}

#[test]
fn doctor_version_and_completions_describe_the_program_itself() {
    let sb = Sandbox::new();
    // With no Windows folder to find tools in, doctor reports the problem and exits 1.
    let out = sb.sandboxed(&["doctor"]);
    assert_ne!(code(&out), 0);
    assert!(text(&out).contains("not found:"), "{}", text(&out));
    // A damaged saved file is named, and stops being "fine".
    sb.write(r"appdata\FusionPC\care.json", b"{ nope");
    let out = sb.sandboxed(&["doctor", "--json"]);
    let value: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(value["json_format"], 1);
    assert!(value["problems"].as_u64().unwrap_or(0) >= 2, "{value}");
    assert!(
        value["checks"]
            .as_array()
            .expect("checks")
            .iter()
            .any(|c| c["what"] == "Scheduled care rules" && c["ok"] == false)
    );
    let version = sb.sandboxed(&["version", "--json"]);
    assert_eq!(code(&version), 0);
    let value: Value = serde_json::from_slice(&version.stdout).expect("json");
    assert_eq!(value["json_format"], 1);
    assert!(value["version"].as_str().is_some_and(|v| v.contains('.')));
    let script = sb.sandboxed(&["completions", "powershell"]);
    assert_eq!(code(&script), 0, "{}", errors(&script));
    for word in [
        "Register-ArgumentCompleter",
        "'scan'",
        "'registry'",
        "--force",
    ] {
        assert!(text(&script).contains(word), "{word}");
    }
    let other = sb.sandboxed(&["completions", "bash"]);
    assert_ne!(code(&other), 0);
}

#[test]
fn doctor_finds_nothing_wrong_on_a_normal_pc() {
    let sb = Sandbox::new();
    let out = sb.read_only(&["doctor"]);
    assert_eq!(code(&out), 0, "{}{}", text(&out), errors(&out));
    assert!(text(&out).contains("No problems found"), "{}", text(&out));
}

#[test]
fn scheduled_care_can_be_limited_to_when_space_is_low() {
    let sb = Sandbox::new();
    let out = sb.sandboxed(&["schedule", "rules", "--only-below", "15"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(text(&out).contains("less than 15% free"), "{}", text(&out));
    let saved = std::fs::read_to_string(sb.dir.join("appdata").join("FusionPC").join("care.json"))
        .expect("saved");
    assert!(saved.contains("15"), "{saved}");
    let out = sb.sandboxed(&["schedule", "rules", "--only-below", "100"]);
    assert_ne!(code(&out), 0);
    let out = sb.sandboxed(&["schedule", "rules", "--only-below", "0"]);
    assert!(!text(&out).contains("less than"), "{}", text(&out));
}

// ----- similar pictures -----

/// Passed as the column to get a picture whose gradient runs the other way.
const REVERSED: u32 = 99;

/// A small 24-bit bitmap: a diagonal gradient with a bright block in one of the five columns,
/// at any size, so the same scene at two sizes looks alike and a different block does not.
fn bitmap(size: u32, block_column: u32) -> Vec<u8> {
    let row = (size * 3).div_ceil(4) * 4;
    let mut out = Vec::new();
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(54 + row * size).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x * 100 / size, y * 100 / size);
            let gradient = u8::try_from((fx + fy) / 2 + 30).unwrap_or(255);
            let value = if block_column == REVERSED {
                255 - gradient
            } else if fx / 20 == block_column && fy / 20 == 2 {
                250
            } else {
                gradient
            };
            out.extend_from_slice(&[value, value / 2, 200 - value / 2]);
        }
        out.extend(std::iter::repeat_n(0u8, (row - size * 3) as usize));
    }
    out
}

#[test]
fn similar_pictures_are_listed_biggest_first_and_nothing_is_removed_without_the_flag() {
    let sb = Sandbox::new();
    let big = sb.write("a/trip.bmp", &bitmap(64, 1));
    let small = sb.write("b/trip-small.bmp", &bitmap(32, 1));
    sb.write("c/other.bmp", &bitmap(64, REVERSED));
    let out = sb.sandboxed(&[
        "duplicates",
        &arg(&sb.dir),
        "--min-size-kb",
        "0",
        "--similar",
    ]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let shown = text(&out);
    assert!(shown.contains("2 similar pictures"), "{shown}");
    let kept = shown
        .lines()
        .find(|l| l.trim_start().starts_with("keep"))
        .expect("a keep line");
    assert!(
        kept.contains("trip.bmp") && kept.contains("64x64"),
        "{shown}"
    );
    assert!(!shown.contains("other.bmp"), "{shown}");
    assert!(big.exists() && small.exists(), "listing never removes");
    let json_out = sb.sandboxed(&[
        "duplicates",
        &arg(&sb.dir),
        "--min-size-kb",
        "0",
        "--similar",
        "--json",
    ]);
    assert_eq!(json(&json_out)["groups"].as_array().map(Vec::len), Some(1));
}

#[test]
fn removing_similar_pictures_needs_force_and_the_distance_is_checked() {
    let sb = Sandbox::new();
    let a = sb.write("a.bmp", &bitmap(64, 1));
    let b = sb.write("b.bmp", &bitmap(32, 1));
    let out = sb.sandboxed(&[
        "duplicates",
        &arg(&sb.dir),
        "--min-size-kb",
        "0",
        "--similar",
        "--remove",
    ]);
    assert_eq!(code(&out), 1);
    assert!(errors(&out).contains("--force"), "{}", errors(&out));
    assert!(a.exists() && b.exists());
    let far = sb.sandboxed(&["duplicates", &arg(&sb.dir), "--similar", "--distance", "40"]);
    assert_eq!(code(&far), 1);
    let stray = sb.sandboxed(&["duplicates", &arg(&sb.dir), "--distance", "3"]);
    assert_eq!(
        code(&stray),
        2,
        "--distance only makes sense with --similar"
    );
}

// ----- rule packs -----

#[test]
fn rules_can_be_exported_as_a_pack_and_imported_after_checking_the_fingerprint() {
    let giver = Sandbox::new();
    let pack = giver.dir.join("pack.json");
    let empty = giver.sandboxed(&["rules", "export", &arg(&pack)]);
    assert_eq!(code(&empty), 1, "nothing to export yet");
    let added = giver.sandboxed(&[
        "rules",
        "add",
        "--name",
        "Old builds",
        "--folder",
        r"C:\Users\me\Builds\old",
        "--pattern",
        "*.obj",
    ]);
    assert_eq!(code(&added), 0, "{}", errors(&added));
    let exported = giver.sandboxed(&["rules", "export", &arg(&pack), "--name", "Builds"]);
    assert_eq!(code(&exported), 0, "{}", errors(&exported));
    let fingerprint = text(&exported)
        .split("Fingerprint: ")
        .nth(1)
        .expect("a fingerprint")
        .trim()
        .to_string();
    assert_eq!(fingerprint.len(), 64);

    // Someone else imports it.
    let taker = Sandbox::new();
    let shown = taker.sandboxed(&["rules", "import", &arg(&pack)]);
    assert_eq!(code(&shown), 1, "{}", errors(&shown));
    assert!(errors(&shown).contains("--force"), "no terminal, no import");
    assert!(text(&shown).contains("new  Old builds"), "{}", text(&shown));
    let wrong = taker.sandboxed(&[
        "rules",
        "import",
        &arg(&pack),
        "--sha256",
        "abcd",
        "--force",
    ]);
    assert_eq!(code(&wrong), 1);
    assert!(
        errors(&wrong).contains("not the file you were told about"),
        "{}",
        errors(&wrong)
    );
    let none_yet = taker.sandboxed(&["rules", "list"]);
    assert!(
        text(&none_yet).contains("No rules of your own"),
        "a refused import adds nothing"
    );
    let done = taker.sandboxed(&[
        "rules",
        "import",
        &arg(&pack),
        "--sha256",
        &fingerprint,
        "--force",
    ]);
    assert_eq!(code(&done), 0, "{}", errors(&done));
    assert!(text(&taker.sandboxed(&["rules", "list"])).contains("Old builds"));
    let again = taker.sandboxed(&["rules", "import", &arg(&pack), "--force"]);
    assert_eq!(code(&again), 0);
    assert!(
        text(&again).contains("Nothing new to add"),
        "{}",
        text(&again)
    );
}

#[test]
fn a_pack_with_a_dangerous_rule_or_that_is_not_a_pack_is_refused_and_adds_nothing() {
    let sb = Sandbox::new();
    let bad = sb.write(
        "bad.json",
        br#"{"version":1,"name":"Bad","rules":[{"name":"all","folder":"C:\\Windows"}]}"#,
    );
    let out = sb.sandboxed(&["rules", "import", &arg(&bad), "--force"]);
    assert_eq!(code(&out), 1);
    assert!(errors(&out).contains("too broad"), "{}", errors(&out));
    let junk = sb.write("junk.json", b"not json");
    assert_eq!(
        code(&sb.sandboxed(&["rules", "import", &arg(&junk), "--force"])),
        1
    );
    assert_eq!(
        code(&sb.sandboxed(&[
            "rules",
            "import",
            &arg(&sb.dir.join("missing.json")),
            "--force"
        ])),
        1
    );
    assert!(text(&sb.sandboxed(&["rules", "list"])).contains("No rules of your own"));
}

#[test]
fn the_driver_report_can_be_saved_as_a_file_with_ids_and_signers() {
    let sb = Sandbox::new();
    let file = sb.dir.join("drivers.md");
    let out = sb.read_only(&["drivers", "--export", &arg(&file)]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let text = std::fs::read_to_string(&file).expect("the report");
    assert!(text.starts_with("# FusionPC driver report"), "{text}");
    assert!(text.contains("| Device | Maker | Version | Date | State | Signed by | Hardware ID |"));
    let report = json(&sb.read_only(&["drivers", "--json"]));
    assert!(report["unsigned"].is_number() && report["problems"].is_array());
}

#[test]
fn space_can_list_only_big_or_year_old_files() {
    let sb = Sandbox::new();
    sb.write("a/big.bin", &vec![1u8; 4000]);
    sb.write("a/small.bin", &[1u8; 10]);
    let out = sb.sandboxed(&["space", &arg(&sb.dir), "--min-file-kb", "2"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let files = text(&out);
    let files = files.split("Largest files:").nth(1).expect("files section");
    assert!(
        files.contains("big.bin") && !files.contains("small.bin"),
        "{files}"
    );
    // Nothing in a brand-new sandbox is a year old.
    let stale = sb.sandboxed(&["space", &arg(&sb.dir), "--not-changed-for-a-year"]);
    assert_eq!(code(&stale), 0);
    assert!(text(&stale).contains("No files match"), "{}", text(&stale));
}

#[test]
fn the_uninstall_log_lists_started_uninstallers_newest_first_and_programs_carry_last_used() {
    let sb = Sandbox::new();
    let empty = sb.sandboxed(&["programs", "--log"]);
    assert_eq!(code(&empty), 0, "{}", errors(&empty));
    assert!(
        text(&empty).contains("has not started any uninstaller"),
        "{}",
        text(&empty)
    );
    sb.write(
        "appdata/FusionPC/uninstall-log.jsonl",
        b"{\"when\":1700000000,\"name\":\"Older App\",\"version\":\"1.0\",\"publisher\":\"Acme\",\"quiet\":false}\nnot json\n{\"when\":1710000000,\"name\":\"Newer App\",\"version\":\"2.0\",\"publisher\":\"Acme\",\"quiet\":true}\n",
    );
    let log = sb.sandboxed(&["programs", "--log"]);
    let shown = text(&log);
    let (newer, older) = (
        shown.find("Newer App").expect("newer"),
        shown.find("Older App").expect("older"),
    );
    assert!(newer < older, "{shown}");
    assert!(shown.contains("(quiet)"), "{shown}");
    let as_json = json(&sb.sandboxed(&["programs", "--log", "--json"]));
    assert_eq!(as_json.as_array().map(Vec::len), Some(2));
    // Each real program has the field, a number or null.
    let programs = json(&sb.read_only(&["programs", "--json"]));
    assert!(
        programs
            .as_array()
            .expect("a list")
            .iter()
            .all(|p| p.get("last_used").is_some())
    );
}

#[test]
fn scheduled_care_can_also_optimize_and_run_the_health_check() {
    let sb = Sandbox::new();
    let on = sb.sandboxed(&[
        "schedule",
        "rules",
        "--optimize",
        "true",
        "--health-check",
        "true",
    ]);
    assert_eq!(code(&on), 0, "{}", errors(&on));
    let shown = text(&on);
    assert!(
        shown.contains("also optimizes the drives") && shown.contains("health check"),
        "{shown}"
    );
    let saved =
        std::fs::read_to_string(sb.dir.join("appdata/FusionPC/care.json")).expect("care.json");
    assert!(
        saved.contains("\"optimize_drives\": true") && saved.contains("\"health_check\": true"),
        "{saved}"
    );
    // Rules set later keep the extras switched on.
    let rules = sb.sandboxed(&["schedule", "rules", "windows-temp"]);
    assert!(text(&rules).contains("also optimizes"), "{}", text(&rules));
    let off = sb.sandboxed(&[
        "schedule",
        "rules",
        "--optimize",
        "false",
        "--health-check",
        "false",
    ]);
    assert!(!text(&off).contains("also optimizes"), "{}", text(&off));
    let bad = sb.sandboxed(&["schedule", "rules", "--optimize", "maybe"]);
    assert_ne!(code(&bad), 0);
}

// ----- music, empty folders and exported results -----

/// A tiny MP3 with an ID3v2.3 artist and title, playing for about `seconds` (128 kbps).
fn song(artist: &str, title: &str, seconds: usize) -> Vec<u8> {
    let frame = |id: &str, text: &str| {
        let mut data = vec![0u8];
        data.extend_from_slice(text.as_bytes());
        let mut out = id.as_bytes().to_vec();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend(data);
        out
    };
    let mut frames = frame("TPE1", artist);
    frames.extend(frame("TIT2", title));
    let size = frames.len();
    let mut out = b"ID3".to_vec();
    out.extend_from_slice(&[3, 0, 0]);
    out.extend_from_slice(&[
        ((size >> 21) & 0x7F) as u8,
        ((size >> 14) & 0x7F) as u8,
        ((size >> 7) & 0x7F) as u8,
        (size & 0x7F) as u8,
    ]);
    out.extend(frames);
    for _ in 0..(seconds * 3828).div_ceil(100) {
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        out.extend(std::iter::repeat_n(0u8, 413));
    }
    out
}

#[test]
fn the_same_song_stored_twice_is_listed_and_nothing_is_removed_without_the_flag() {
    let sb = Sandbox::new();
    let a = sb.write("music/one.mp3", &song("The Band", "Hello", 12));
    let b = sb.write("download/two.mp3", &song("the band", "hello!", 12));
    sb.write("music/other.mp3", &song("The Band", "Different", 12));
    let out = sb.sandboxed(&["duplicates", &arg(&sb.dir), "--music"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let shown = text(&out);
    assert!(
        shown.to_lowercase().contains("the band - hello")
            && shown.contains("keep")
            && shown.contains("extra"),
        "{shown}"
    );
    assert!(!shown.contains("other.mp3"), "{shown}");
    assert!(a.exists() && b.exists());
    let refused = sb.sandboxed(&["duplicates", &arg(&sb.dir), "--music", "--remove"]);
    assert_eq!(code(&refused), 1);
    assert!(errors(&refused).contains("--force"), "{}", errors(&refused));
    // The flags that choose a kind of search exclude each other, and --seconds needs --music.
    assert_ne!(
        code(&sb.sandboxed(&["duplicates", &arg(&sb.dir), "--music", "--similar"])),
        0
    );
    assert_ne!(
        code(&sb.sandboxed(&["duplicates", &arg(&sb.dir), "--seconds", "5"])),
        0
    );
}

#[test]
fn empty_folders_are_listed_with_only_the_top_of_each_chain_and_not_removed_without_the_flag() {
    let sb = Sandbox::new();
    std::fs::create_dir_all(sb.dir.join("work/empty/inner")).expect("mkdir");
    std::fs::create_dir_all(sb.dir.join("work/full")).expect("mkdir");
    // Programs keep empty folders in AppData; the search leaves them alone.
    std::fs::create_dir_all(sb.dir.join("work/AppData/Roaming/SomeApp")).expect("mkdir");
    sb.write("work/full/file.txt", b"data");
    let work = sb.dir.join("work");
    // The sandbox lives under the real temporary folder, itself inside the real AppData, so the
    // person's folders are pointed into the sandbox for this test.
    let run = |args: &[&str]| {
        sb.command(args)
            .env("SystemRoot", sb.dir.join("windows"))
            .env("USERPROFILE", &work)
            .env("APPDATA", work.join("AppData").join("Roaming"))
            .env("LOCALAPPDATA", work.join("AppData").join("Local"))
            .output()
            .expect("run fusionpc")
    };
    let out = run(&["duplicates", &arg(&work), "--empty-folders"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let shown = text(&out);
    assert!(
        shown.contains("empty") && !shown.contains("inner"),
        "{shown}"
    );
    assert!(!shown.contains("full"), "{shown}");
    assert!(
        !shown.contains("SomeApp") && !shown.contains("Roaming"),
        "{shown}"
    );
    assert!(sb.dir.join("work/empty/inner").exists());
    let json = json(&run(&[
        "duplicates",
        &arg(&work),
        "--empty-folders",
        "--json",
    ]));
    assert_eq!(json["folders"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        code(&run(&[
            "duplicates",
            &arg(&work),
            "--empty-folders",
            "--remove"
        ])),
        1
    );
}

#[test]
fn results_can_be_saved_as_a_csv_file_for_every_kind_of_search() {
    let sb = Sandbox::new();
    sb.write("a/one.bin", b"identical contents here");
    sb.write("b/two,comma.bin", b"identical contents here");
    let file = sb.dir.join("out.csv");
    let out = sb.sandboxed(&[
        "duplicates",
        &arg(&sb.dir.join("a")),
        &arg(&sb.dir.join("b")),
        "--min-size-kb",
        "0",
        "--export",
        &arg(&file),
    ]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let csv = std::fs::read_to_string(&file).expect("csv");
    assert!(csv.starts_with("group,action,size_bytes,path"), "{csv}");
    assert!(csv.contains("keep") && csv.contains("extra"), "{csv}");
    assert!(csv.contains("\""), "a path with a comma is quoted: {csv}");
    assert!(
        sb.dir.join("a/one.bin").exists() && sb.dir.join("b/two,comma.bin").exists(),
        "exporting removes nothing"
    );

    sb.write("m/one.mp3", &song("A", "T", 10));
    sb.write("m/two.mp3", &song("A", "T", 10));
    let music = sb.dir.join("music.csv");
    let out = sb.sandboxed(&[
        "duplicates",
        &arg(&sb.dir.join("m")),
        "--music",
        "--export",
        &arg(&music),
    ]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(
        std::fs::read_to_string(&music)
            .expect("csv")
            .contains("artist,title,seconds,kbps")
    );
    let empties = sb.dir.join("empties.csv");
    std::fs::create_dir_all(sb.dir.join("e/none")).expect("mkdir");
    let out = sb.sandboxed(&[
        "duplicates",
        &arg(&sb.dir.join("e")),
        "--empty-folders",
        "--export",
        &arg(&empties),
    ]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(
        std::fs::read_to_string(&empties)
            .expect("csv")
            .starts_with("path")
    );
}

#[test]
fn security_lists_its_switches_refuses_others_asks_for_yes_and_never_reaches_windows_in_the_sandbox()
 {
    let sb = Sandbox::new();
    let out = sb.sandboxed(&["security"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("firewall on|off MASK"));
    // Not a switch.
    let out = sb.sandboxed(&["security", "defender", "tamper", "off"]);
    assert_ne!(code(&out), 0);
    assert!(
        errors(&out).contains("not one of the switches"),
        "{}",
        errors(&out)
    );
    // Leaves the PC open: refused without --yes, before anything runs.
    let out = sb.sandboxed(&["security", "firewall", "off", "7"]);
    assert_ne!(code(&out), 0);
    assert!(errors(&out).contains("--yes"), "{}", errors(&out));
    // With --yes, and for a switch that asks nothing, the sandbox is not real Windows: refused.
    for args in [
        &["security", "--yes", "firewall", "off", "7"][..],
        &["security", "defender", "pua", "on"][..],
    ] {
        let out = sb.sandboxed(args);
        assert_ne!(
            code(&out),
            0,
            "{args:?} must not reach Windows from a sandbox"
        );
    }
}

#[test]
fn features_refuse_what_is_not_listed_and_never_reach_windows_in_the_sandbox() {
    let sb = Sandbox::new();
    // Reading the list asks Windows, which the sandbox is not.
    assert_ne!(code(&sb.sandboxed(&["features"])), 0);
    let out = sb.sandboxed(&["features", "on", "not-a-feature"]);
    assert_ne!(code(&out), 0);
    assert!(
        errors(&out).contains("not one of the features"),
        "{}",
        errors(&out)
    );
    let out = sb.sandboxed(&["features", "maybe", "dotnet35"]);
    assert_ne!(code(&out), 0);
    // A listed one is allowed, and still never reaches Windows from a sandbox.
    assert_ne!(code(&sb.sandboxed(&["features", "on", "dotnet35"])), 0);
}

#[test]
fn device_backups_are_listed_from_apples_folders_and_never_deleted() {
    let sb = Sandbox::new();
    let none = sb.sandboxed(&["device-backups"]);
    assert_eq!(code(&none), 0, "{}", errors(&none));
    assert!(text(&none).contains("No iPhone or iPad backups"));

    let info = sb.write(
        r"profile\Apple\MobileSync\Backup\00008110-0001\Info.plist",
        br#"<?xml version="1.0"?><plist><dict><key>Device Name</key><string>Test iPhone</string><key>Last Backup Date</key><date>2026-10-01T08:00:00Z</date></dict></plist>"#,
    );
    sb.write(
        r"profile\Apple\MobileSync\Backup\00008110-0001\ab\data",
        &[7; 3000],
    );
    sb.write(
        r"appdata\Apple Computer\MobileSync\Backup\old\ff\data",
        &[7; 10],
    );
    let out = sb.sandboxed(&["device-backups"]);
    assert_eq!(code(&out), 0, "{}", errors(&out));
    let said = text(&out);
    assert!(said.contains("Test iPhone: "), "{said}");
    assert!(said.contains("last backed up 2026-10-01"), "{said}");
    assert!(said.contains("A device backup: "), "{said}");
    assert!(said.contains("Manage Backups"), "{said}");
    assert!(
        said.find("Test iPhone").unwrap_or(usize::MAX) < said.find("A device backup").unwrap_or(0),
        "largest first: {said}"
    );
    assert!(info.exists(), "nothing is deleted");
}
