//! Running the plans from [`crate::commands`]: DISM, FusionPC's own actions (Disk Cleanup
//! handlers, hibernation, the DNS cache, event logs; see [`crate::builtin`]) and emptying the
//! Recycle Bin.
//!
//! Nothing here starts a process itself. Programs run through a [`CommandRunner`]; the real one
//! ([`crate::process::SystemRunner`]) refuses any program or argument list that is not on the
//! allowlist, so a plan that was altered after it was made still cannot run something else. A test
//! below keeps this module from ever naming the standard library's process API.
//!
//! What a run does, in order, for each plan:
//!
//! 1. Stops if the person cancelled (checked between steps; a running program is never killed
//!    for a cancel, because half a DISM cleanup is worse than a finished one).
//! 2. Creates a system restore point before the first plan that changes system state
//!    (`needs_restore_point`). If that fails the plan is **not** run, unless the caller chose to
//!    go without a restore point. The attempt is made once per run.
//! 3. Runs the plan's programs in order. A failed step stops the plan, except that tidy-up steps
//!    (`required: false`) still run.
//! 4. Empties the Recycle Bin if the plan says so, through the function the caller provides.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;

use crate::commands::{
    CommandOutcome, CommandPlan, CommandRefusal, CommandStatus, resolve_system_program,
};
use crate::process::CommandRunner;

/// Whether to create a restore point before plans that change system state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestorePoint {
    /// Create one; a plan that needs it is not run if that fails.
    Create,
    /// The person chose to go without.
    Skip,
}

pub struct ExecuteOptions<'a> {
    pub runner: &'a dyn CommandRunner,
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub cancel: &'a AtomicBool,
    /// Empties the Recycle Bin. Without it, plans that need that fail with a clear message.
    pub empty_recycle_bin: Option<&'a dyn Fn() -> io::Result<()>>,
    pub restore_point: RestorePoint,
    /// How long one program may run before it is ended.
    pub timeout: Duration,
    /// Called with the rule id just before each plan starts.
    pub on_start: Option<&'a dyn Fn(&str)>,
    /// Reads the newest restore point, to check Windows really made one.
    pub newest_point: NewestPoint,
}

/// Reads the newest restore point ([`crate::restorepoints::newest`] outside tests).
pub type NewestPoint =
    fn(&dyn Fn(&str) -> Option<String>) -> io::Result<Option<crate::restorepoints::RestorePoint>>;

impl<'a> ExecuteOptions<'a> {
    /// A real run with a restore point and a generous timeout (DISM can take a long while).
    pub fn new(
        runner: &'a dyn CommandRunner,
        env: &'a dyn Fn(&str) -> Option<String>,
        cancel: &'a AtomicBool,
    ) -> ExecuteOptions<'a> {
        ExecuteOptions {
            runner,
            env,
            cancel,
            empty_recycle_bin: None,
            restore_point: RestorePoint::Create,
            newest_point: crate::restorepoints::newest,
            timeout: Duration::from_secs(30 * 60),
            on_start: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum RunStatus {
    Succeeded,
    /// A step failed; the text says which and why.
    Failed(String),
    /// The restore point could not be created, so the plan was not run.
    RestorePointFailed(String),
    /// Cancelled before it started.
    Cancelled,
    /// The plan was refused when it was made; nothing was run.
    NotPlanned(CommandRefusal),
}

#[derive(Debug, Clone, Serialize)]
pub struct RunOutcome {
    pub rule_id: String,
    pub status: RunStatus,
    /// Programs that were started for this rule.
    pub steps_run: usize,
}

impl RunOutcome {
    fn new(rule_id: &str, status: RunStatus, steps_run: usize) -> RunOutcome {
        RunOutcome {
            rule_id: rule_id.to_string(),
            status,
            steps_run,
        }
    }
}

/// Runs the plans that came out of [`crate::commands::plan_commands`]. Plans that were refused
/// are reported as such and not run.
pub fn execute_plans(plans: &[CommandOutcome], opts: &ExecuteOptions<'_>) -> Vec<RunOutcome> {
    let mut restore: Option<Result<(), String>> = None;
    plans
        .iter()
        .map(|outcome| match &outcome.status {
            CommandStatus::Refused(why) => {
                RunOutcome::new(&outcome.rule_id, RunStatus::NotPlanned(why.clone()), 0)
            }
            CommandStatus::WouldRun(plan) => run_plan(plan, opts, &mut restore),
        })
        .collect()
}

fn run_plan(
    plan: &CommandPlan,
    opts: &ExecuteOptions<'_>,
    restore: &mut Option<Result<(), String>>,
) -> RunOutcome {
    if opts.cancel.load(Ordering::Relaxed) {
        return RunOutcome::new(&plan.rule_id, RunStatus::Cancelled, 0);
    }
    if plan.needs_restore_point && opts.restore_point == RestorePoint::Create {
        let result = restore.get_or_insert_with(|| create_restore_point(opts));
        if let Err(why) = result {
            return RunOutcome::new(&plan.rule_id, RunStatus::RestorePointFailed(why.clone()), 0);
        }
    }
    if let Some(on_start) = opts.on_start {
        on_start(&plan.rule_id);
    }

    let mut steps_run = 0;
    let mut failure: Option<String> = None;
    for step in &plan.commands {
        if failure.is_some() && step.required {
            continue;
        }
        if failure.is_none() && opts.cancel.load(Ordering::Relaxed) {
            return RunOutcome::new(&plan.rule_id, RunStatus::Cancelled, steps_run);
        }
        steps_run += 1;
        let shown = step.display();
        let result = opts.runner.run(&step.program, &step.args, opts.timeout);
        let problem = match result {
            Ok(output) if output.success() => None,
            Ok(output) => Some(format!(
                "{shown} exited with {}{}",
                output.code.map_or("no code".to_string(), |c| c.to_string()),
                match output.last_line() {
                    line if line.is_empty() => String::new(),
                    line => format!(": {line}"),
                }
            )),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                Some(format!("{shown} did not finish in time"))
            }
            Err(e) => Some(format!("{shown} could not run: {e}")),
        };
        if let Some(problem) = problem
            && step.required
        {
            failure = Some(problem);
        }
    }

    if failure.is_none() && plan.empty_recycle_bin {
        failure = match opts.empty_recycle_bin {
            Some(empty) => empty()
                .err()
                .map(|e| format!("could not empty the Recycle Bin: {e}")),
            None => Some("emptying the Recycle Bin is not available here".to_string()),
        };
    }
    let status = match failure {
        Some(problem) => RunStatus::Failed(problem),
        None => RunStatus::Succeeded,
    };
    RunOutcome::new(&plan.rule_id, status, steps_run)
}

/// Creates a restore point through System Restore's own call (the built-in `restore-point`
/// action), then checks Windows really made one: it makes at most one a day for programs and may
/// report success for one it skipped. When the newest is older than this call, the plans that
/// need one are held back, saying when the newest is from.
fn create_restore_point(opts: &ExecuteOptions<'_>) -> Result<(), String> {
    let started = crate::restorepoints::minute_of(
        std::time::SystemTime::now(),
        fusionpc_win::utc_offset_seconds(),
    );
    asked_for_restore_point(opts)?;
    match (opts.newest_point)(opts.env) {
        Ok(Some(point)) if point.made_since(&started) => Ok(()),
        Ok(Some(point)) => Err(format!(
            "Windows did not make a new restore point (it makes at most one a day for programs); the newest is from {} at {}",
            point.date.map(|d| d.to_string()).unwrap_or_default(),
            point.time
        )),
        Ok(None) => {
            Err("Windows did not make a restore point. Is System Protection turned on?".to_string())
        }
        Err(e) => Err(format!(
            "could not check that Windows made the restore point ({e})"
        )),
    }
}

fn asked_for_restore_point(opts: &ExecuteOptions<'_>) -> Result<(), String> {
    let program: PathBuf = resolve_system_program(crate::builtin::PROGRAM, opts.env)
        .map_err(|e| format!("cannot create a restore point: {e:?}"))?;
    let args = ["restore-point".to_string()];
    match opts
        .runner
        .run(&program, &args, Duration::from_secs(5 * 60))
    {
        Ok(output) if output.success() => Ok(()),
        Ok(output) => Err(format!(
            "Windows could not create a restore point ({}). Is System Protection turned on?",
            output.last_line()
        )),
        Err(e) => Err(format!("could not create a restore point: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::commands::{CommandOptions, plan_commands};
    use crate::process::ProgramOutput;
    use crate::testutil::*;
    use serde_json::json;
    use std::cell::{Cell, RefCell};
    use std::collections::HashSet;
    use std::path::Path;

    /// Records every program it is asked to run and answers from a script.
    struct FakeRunner {
        calls: RefCell<Vec<String>>,
        /// Exit code by program file name; anything not listed exits 0.
        exit_codes: Vec<(&'static str, i32)>,
        timeout_on: Option<&'static str>,
    }

    impl FakeRunner {
        fn new() -> FakeRunner {
            FakeRunner {
                calls: RefCell::new(Vec::new()),
                exit_codes: Vec::new(),
                timeout_on: None,
            }
        }
        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(
            &self,
            program: &Path,
            args: &[String],
            _timeout: Duration,
        ) -> io::Result<ProgramOutput> {
            let name = program
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            self.calls
                .borrow_mut()
                .push(format!("{name} {}", args.join(" ")));
            if self.timeout_on == Some(name.as_str()) {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "slow"));
            }
            let code = self
                .exit_codes
                .iter()
                .find(|(n, _)| *n == name)
                .map_or(0, |(_, c)| *c);
            Ok(ProgramOutput {
                code: Some(code),
                stdout: String::new(),
                stderr: if code == 0 {
                    String::new()
                } else {
                    "it broke".to_string()
                },
            })
        }
    }

    fn fake_system_root() -> TempDir {
        let dir = TempDir::new();
        for relative in [
            r"System32\dism.exe",
            r"System32\tasklist.exe",
            r"System32\WindowsPowerShell\v1.0\powershell.exe",
        ] {
            dir.write(&format!("windows/{relative}"), 1);
        }
        dir
    }

    fn system_env(dir: &TempDir) -> impl Fn(&str) -> Option<String> + use<> {
        let root = dir.path().join("windows").to_string_lossy().into_owned();
        move |name: &str| {
            name.eq_ignore_ascii_case("SystemRoot")
                .then(|| root.clone())
        }
    }

    fn plans_for(dir: &TempDir, cat: &Catalog, ids: &[&str]) -> Vec<CommandOutcome> {
        let env = system_env(dir);
        let running = || Ok(HashSet::new());
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        plan_commands(
            cat,
            &ids,
            &CommandOptions {
                env: &env,
                running: &running,
                confirm_high_risk: true,
                elevated: Some(true),
            },
        )
    }

    fn cmd(id: &str, argv: &[&str], risk: &str) -> serde_json::Value {
        rule_with(
            id,
            json!({"type": "command", "command": argv}),
            json!({"risk": risk, "requires_elevation": true, "default_selected": risk == "low"}),
        )
    }

    fn run(dir: &TempDir, runner: &FakeRunner, plans: &[CommandOutcome]) -> Vec<RunOutcome> {
        run_with(dir, runner, plans, RestorePoint::Create, None)
    }

    fn run_with(
        dir: &TempDir,
        runner: &FakeRunner,
        plans: &[CommandOutcome],
        restore_point: RestorePoint,
        empty_recycle_bin: Option<&dyn Fn() -> io::Result<()>>,
    ) -> Vec<RunOutcome> {
        let env = system_env(dir);
        let cancel = AtomicBool::new(false);
        let opts = ExecuteOptions {
            restore_point,
            empty_recycle_bin,
            newest_point: just_made,
            ..ExecuteOptions::new(runner, &env, &cancel)
        };
        execute_plans(plans, &opts)
    }

    /// A restore point made just now.
    fn just_made(
        _: &dyn Fn(&str) -> Option<String>,
    ) -> io::Result<Option<crate::restorepoints::RestorePoint>> {
        let (date, time) = crate::restorepoints::minute_of(
            std::time::SystemTime::now(),
            fusionpc_win::utc_offset_seconds(),
        );
        Ok(Some(crate::restorepoints::RestorePoint {
            number: 9,
            description: "FusionPC".into(),
            date: Some(date),
            time,
        }))
    }

    /// The newest restore point is from yesterday.
    fn from_yesterday(
        _: &dyn Fn(&str) -> Option<String>,
    ) -> io::Result<Option<crate::restorepoints::RestorePoint>> {
        let (date, _) = crate::restorepoints::minute_of(
            std::time::SystemTime::now(),
            fusionpc_win::utc_offset_seconds(),
        );
        Ok(Some(crate::restorepoints::RestorePoint {
            number: 8,
            description: "Windows Update".into(),
            date: Some(crate::dates::Date::from_days(date.days() - 1)),
            time: "14:02".into(),
        }))
    }

    #[test]
    fn a_restore_point_windows_quietly_skipped_holds_the_plans_back() {
        // Windows makes one restore point a day for programs and may report success for a skipped
        // one: the plan would run after a point a day old.
        let dir = fake_system_root();
        let cat = catalog(
            dir.path(),
            &[],
            json!([cmd("hiber", &["fusionpc", "hibernate", "off"], "medium")]),
        );
        let runner = FakeRunner::new();
        let env = system_env(&dir);
        let cancel = AtomicBool::new(false);
        let opts = ExecuteOptions {
            newest_point: from_yesterday,
            ..ExecuteOptions::new(&runner, &env, &cancel)
        };
        let outcomes = execute_plans(&plans_for(&dir, &cat, &["hiber"]), &opts);
        let RunStatus::RestorePointFailed(why) = &outcomes[0].status else {
            panic!("{:?}", outcomes[0].status);
        };
        assert!(why.contains("14:02"), "{why}");
        assert_eq!(
            runner.calls(),
            ["fusionpc restore-point"],
            "nothing else ran"
        );
    }

    const DISM: [&str; 4] = [
        "dism.exe",
        "/Online",
        "/Cleanup-Image",
        "/StartComponentCleanup",
    ];

    #[test]
    fn a_low_risk_command_runs_without_a_restore_point() {
        let dir = fake_system_root();
        let cat = catalog(dir.path(), &[], json!([cmd("dism", &DISM, "low")]));
        let runner = FakeRunner::new();
        let outcomes = run(&dir, &runner, &plans_for(&dir, &cat, &["dism"]));
        assert_eq!(outcomes[0].status, RunStatus::Succeeded);
        assert_eq!(outcomes[0].steps_run, 1);
        assert_eq!(
            runner.calls(),
            ["dism.exe /Online /Cleanup-Image /StartComponentCleanup"]
        );
    }

    #[test]
    fn medium_risk_gets_one_restore_point_per_run_before_it_starts() {
        let dir = fake_system_root();
        let cat = catalog(
            dir.path(),
            &[],
            json!([
                cmd("hiber", &["fusionpc", "hibernate", "off"], "medium"),
                cmd("hiber-on", &["fusionpc", "hibernate", "on"], "medium"),
            ]),
        );
        let runner = FakeRunner::new();
        let outcomes = run(
            &dir,
            &runner,
            &plans_for(&dir, &cat, &["hiber", "hiber-on"]),
        );
        assert!(outcomes.iter().all(|o| o.status == RunStatus::Succeeded));
        let calls = runner.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert!(calls[0] == "fusionpc restore-point");
        assert_eq!(calls[1], "fusionpc hibernate off");
    }

    #[test]
    fn a_failed_restore_point_stops_the_plans_that_need_it() {
        let dir = fake_system_root();
        let cat = catalog(
            dir.path(),
            &[],
            json!([
                cmd("hiber", &["fusionpc", "hibernate", "off"], "medium"),
                cmd("dism", &DISM, "low"),
            ]),
        );
        let mut runner = FakeRunner::new();
        runner.exit_codes.push(("fusionpc", 1));
        let outcomes = run(&dir, &runner, &plans_for(&dir, &cat, &["hiber", "dism"]));
        assert!(matches!(
            outcomes[0].status,
            RunStatus::RestorePointFailed(_)
        ));
        assert_eq!(outcomes[0].steps_run, 0);
        assert_eq!(
            outcomes[1].status,
            RunStatus::Succeeded,
            "low risk needs none"
        );
        assert!(
            !runner
                .calls()
                .iter()
                .any(|c| c.starts_with("fusionpc hibernate")),
            "hibernation must not change without its restore point"
        );
        assert_eq!(
            runner
                .calls()
                .iter()
                .filter(|c| c.starts_with("fusionpc restore-point"))
                .count(),
            1,
            "the attempt is not repeated"
        );
    }

    #[test]
    fn going_without_a_restore_point_is_a_choice_the_caller_makes() {
        let dir = fake_system_root();
        let cat = catalog(
            dir.path(),
            &[],
            json!([cmd("hiber", &["fusionpc", "hibernate", "off"], "medium")]),
        );
        let runner = FakeRunner::new();
        let outcomes = run_with(
            &dir,
            &runner,
            &plans_for(&dir, &cat, &["hiber"]),
            RestorePoint::Skip,
            None,
        );
        assert_eq!(outcomes[0].status, RunStatus::Succeeded);
        assert_eq!(runner.calls(), ["fusionpc hibernate off"]);
    }

    #[test]
    fn a_failing_program_is_reported_with_its_message() {
        let dir = fake_system_root();
        let cat = catalog(dir.path(), &[], json!([cmd("dism", &DISM, "low")]));
        let mut runner = FakeRunner::new();
        runner.exit_codes.push(("dism.exe", 740));
        let outcomes = run(&dir, &runner, &plans_for(&dir, &cat, &["dism"]));
        let RunStatus::Failed(why) = &outcomes[0].status else {
            panic!("expected a failure, got {:?}", outcomes[0].status);
        };
        assert!(why.contains("740") && why.contains("it broke"), "{why}");
    }

    #[test]
    fn a_program_that_runs_too_long_is_reported_as_timed_out() {
        let dir = fake_system_root();
        let cat = catalog(dir.path(), &[], json!([cmd("dism", &DISM, "low")]));
        let mut runner = FakeRunner::new();
        runner.timeout_on = Some("dism.exe");
        let outcomes = run(&dir, &runner, &plans_for(&dir, &cat, &["dism"]));
        let RunStatus::Failed(why) = &outcomes[0].status else {
            panic!("expected a failure");
        };
        assert!(why.contains("did not finish in time"), "{why}");
    }

    #[test]
    fn disk_cleanup_runs_as_one_built_in_step_after_the_restore_point() {
        let dir = fake_system_root();
        let cat = catalog(
            dir.path(),
            &[],
            json!([cmd(
                "old",
                &["fusionpc", "disk-cleanup", "Previous Installations"],
                "high"
            )]),
        );
        let runner = FakeRunner::new();
        let outcomes = run(&dir, &runner, &plans_for(&dir, &cat, &["old"]));
        assert_eq!(outcomes[0].status, RunStatus::Succeeded);
        assert_eq!(
            runner.calls(),
            [
                "fusionpc restore-point",
                "fusionpc disk-cleanup Previous Installations"
            ]
        );
    }

    #[test]
    fn cancelling_stops_before_the_next_plan() {
        let dir = fake_system_root();
        let cat = catalog(
            dir.path(),
            &[],
            json!([
                cmd("a", &DISM, "low"),
                cmd("b", &["fusionpc", "hibernate", "on"], "low")
            ]),
        );
        let runner = FakeRunner::new();
        let plans = plans_for(&dir, &cat, &["a", "b"]);
        let env = system_env(&dir);
        let cancel = AtomicBool::new(false);
        let started = Cell::new(0);
        let on_start = |_: &str| {
            started.set(started.get() + 1);
            cancel.store(true, Ordering::Relaxed);
        };
        let mut opts = ExecuteOptions::new(&runner, &env, &cancel);
        opts.on_start = Some(&on_start);
        let outcomes = execute_plans(&plans, &opts);
        assert_eq!(started.get(), 1);
        assert_eq!(outcomes[1].status, RunStatus::Cancelled);
        assert!(
            !runner
                .calls()
                .iter()
                .any(|c| c.starts_with("fusionpc hibernate"))
        );
    }

    #[test]
    fn refused_plans_are_reported_and_never_run() {
        let dir = fake_system_root();
        let cat = catalog(dir.path(), &[], json!([cmd("dism", &DISM, "low")]));
        let runner = FakeRunner::new();
        let plans = plans_for(&dir, &cat, &["dism", "missing"]);
        let outcomes = run(&dir, &runner, &plans);
        assert_eq!(
            outcomes[1].status,
            RunStatus::NotPlanned(CommandRefusal::NotInCatalog)
        );
        assert_eq!(runner.calls().len(), 1);
    }

    fn bin_catalog(dir: &TempDir) -> Catalog {
        catalog(
            dir.path(),
            &[],
            json!([rule_with(
                "bin",
                json!({"type": "recycle_bin"}),
                json!({"risk": "medium", "default_selected": false})
            )]),
        )
    }

    #[test]
    fn the_recycle_bin_is_emptied_through_the_provided_function() {
        let dir = fake_system_root();
        let cat = bin_catalog(&dir);
        let runner = FakeRunner::new();
        let emptied = Cell::new(0);
        let empty = || {
            emptied.set(emptied.get() + 1);
            Ok(())
        };
        let outcomes = run_with(
            &dir,
            &runner,
            &plans_for(&dir, &cat, &["bin"]),
            RestorePoint::Create,
            Some(&empty),
        );
        assert_eq!(outcomes[0].status, RunStatus::Succeeded);
        assert_eq!(emptied.get(), 1);
        assert!(runner.calls().is_empty(), "no restore point for the bin");
    }

    #[test]
    fn a_recycle_bin_failure_or_absence_is_reported() {
        let dir = fake_system_root();
        let cat = bin_catalog(&dir);
        let runner = FakeRunner::new();
        let broken = || Err(io::Error::other("shell said no"));
        let outcomes = run_with(
            &dir,
            &runner,
            &plans_for(&dir, &cat, &["bin"]),
            RestorePoint::Create,
            Some(&broken),
        );
        let RunStatus::Failed(why) = &outcomes[0].status else {
            panic!("expected a failure");
        };
        assert!(why.contains("shell said no"), "{why}");
        let outcomes = run(&dir, &runner, &plans_for(&dir, &cat, &["bin"]));
        assert!(matches!(outcomes[0].status, RunStatus::Failed(_)));
    }

    /// Starting programs belongs to `process.rs` alone.
    #[test]
    fn this_module_cannot_start_processes() {
        let source = include_str!("execute.rs");
        let code = source
            .split("#[cfg(test)]")
            .next()
            .expect("split always yields a first part");
        for needle in [
            ["Command", "::new"].concat(),
            ["std::", "process"].concat(),
            [".spawn", "("].concat(),
        ] {
            assert!(
                !code.contains(&needle),
                "execute.rs must not start processes, but mentions {needle:?}"
            );
        }
    }
}
