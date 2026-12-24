//! Which programs are running, so rules with `requires_closed` can be held back.
//!
//! This is the only module that starts a process. `clippy.toml` bans `std::process::Command::new`
//! everywhere else. The program is resolved to an absolute path under `%SystemRoot%` through the
//! allowlist in [`crate::commands`], never through `PATH`, and its arguments must be one of the
//! known-good lists there. [`SystemRunner`] re-checks both on every call, so even a caller that
//! builds its own command cannot run anything that is not on the list.
//!
//! It also starts and stops the Windows services that cleanup rules need ([`SystemServices`]).

#![allow(clippy::disallowed_methods)]

use std::collections::HashSet;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::clean::ServiceControl;
use crate::commands::{arguments_allowed, resolve_system_program};

/// Lowercased image names of running processes, from Windows' process snapshot. An `Err` means
/// the answer is unknown; callers must then assume every program might be running.
pub fn running_processes() -> io::Result<HashSet<String>> {
    Ok(fusionpc_win::process_names()?
        .into_iter()
        .map(|(_, name)| name.to_lowercase())
        .filter(|name| !name.is_empty())
        .collect())
}

/// Stops Windows from flashing a console window when a windowed program (the desktop app) starts
/// a console program such as `tasklist`.
#[cfg(windows)]
fn hide_console_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console_window(_command: &mut Command) {}

/// What a finished program printed. Each stream is cut at [`OUTPUT_LIMIT`] bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgramOutput {
    /// `None` if the program was ended by a signal rather than exiting.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl ProgramOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// The last non-empty line of what the program printed (errors first), for a short message.
    pub fn last_line(&self) -> String {
        let pick = |text: &str| {
            text.lines()
                .map(str::trim)
                .rfind(|line| !line.is_empty())
                .map(|line| line.chars().take(200).collect::<String>())
        };
        pick(&self.stderr)
            .or_else(|| pick(&self.stdout))
            .unwrap_or_default()
    }
}

/// Starts programs for the cleaner. A trait so tests can substitute a fake that records what it
/// was asked to run; the real one is [`SystemRunner`].
pub trait CommandRunner {
    /// Runs `program` with `args` and waits for it, up to `timeout`. A program that runs past the
    /// timeout is ended and reported as [`io::ErrorKind::TimedOut`].
    fn run(&self, program: &Path, args: &[String], timeout: Duration) -> io::Result<ProgramOutput>;

    /// The same, handing `watch` what the program prints as it prints it (for a progress
    /// percentage). A runner that cannot does without, which is what this default does.
    fn run_watching(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
        watch: &mut dyn FnMut(&str),
    ) -> io::Result<ProgramOutput> {
        let _ = watch;
        self.run(program, args, timeout)
    }

    /// The same, the program printing to this process's console instead of a pipe, for one that
    /// holds its progress back when it prints into a pipe (`defrag`). A runner that cannot uses
    /// [`CommandRunner::run_watching`], which is what this default does.
    fn run_on_console(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
        watch: &mut dyn FnMut(&str),
    ) -> io::Result<ProgramOutput> {
        self.run_watching(program, args, timeout, watch)
    }
}

const OUTPUT_LIMIT: u64 = 64 * 1024;

/// Runs only allowlisted programs with allowlisted arguments.
pub struct SystemRunner<'a> {
    pub env: &'a dyn Fn(&str) -> Option<String>,
}

impl CommandRunner for SystemRunner<'_> {
    fn run(&self, program: &Path, args: &[String], timeout: Duration) -> io::Result<ProgramOutput> {
        self.run_watching(program, args, timeout, &mut |_| {})
    }

    fn run_watching(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
        watch: &mut dyn FnMut(&str),
    ) -> io::Result<ProgramOutput> {
        self.run_logged(program, args, timeout, watch, false)
    }

    fn run_on_console(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
        watch: &mut dyn FnMut(&str),
    ) -> io::Result<ProgramOutput> {
        self.run_logged(program, args, timeout, watch, true)
    }
}

/// A failed run's exit code as the audit log shows it: `exit code 1`; a Windows error code (a
/// negative number) in hexadecimal, as Windows writes it (`exit code 0x80070005`); `no exit code`
/// when the program was stopped before it gave one.
fn exit_detail(code: Option<i32>) -> String {
    match code {
        Some(code) if code < 0 => format!("exit code 0x{:08X}", code.cast_unsigned()),
        Some(code) => format!("exit code {code}"),
        None => "no exit code".to_string(),
    }
}

/// How a run of `name` (a lowercase file name) goes in the audit log: the exit code, and whether
/// it did what it was asked. A program's own "done, restart needed" code
/// ([`crate::commands::restart_code`]) is done, not a failure.
fn audit_result(
    name: &str,
    result: &io::Result<ProgramOutput>,
) -> (Option<String>, Result<(), String>) {
    match result {
        Ok(output) if output.success() => (Some("exit code 0".to_string()), Ok(())),
        Ok(output)
            if output.code.is_some() && output.code == crate::commands::restart_code(name) =>
        {
            (
                Some(format!(
                    "{}: done, Windows needs a restart",
                    exit_detail(output.code)
                )),
                Ok(()),
            )
        }
        Ok(output) => (Some(exit_detail(output.code)), Err(output.last_line())),
        Err(e) => (None, Err(e.to_string())),
    }
}

impl SystemRunner<'_> {
    /// Runs it as [`Self::run_checked`] does and records the run in the audit log.
    fn run_logged(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
        watch: &mut dyn FnMut(&str),
        console: bool,
    ) -> io::Result<ProgramOutput> {
        let result = self.run_checked(program, args, timeout, watch, console);
        let line = format!("{} {}", program.display(), args.join(" "));
        let name = program
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let (detail, outcome) = audit_result(&name, &result);
        crate::audit::record_run(
            line.trim_end(),
            detail,
            outcome,
            crate::commands::only_reads(&name, args),
        );
        result
    }

    /// Runs the program after checking it and its arguments against the allowlist, printing
    /// into pipes, or to this process's console when `console` (and it has one).
    fn run_checked(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
        watch: &mut dyn FnMut(&str),
        console: bool,
    ) -> io::Result<ProgramOutput> {
        // Every program, not only FusionPC's own actions: the person's environment may point
        // %SystemRoot% at a folder of anyone's choosing, and a sandboxed test points it at a
        // temporary one; in neither case is anything started.
        crate::builtin::require_real_windows(self.env)?;
        let name = program
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let allowed = resolve_system_program(&name, self.env)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("{e:?}")))?;
        if !paths_equal(&allowed, program) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not the allowlisted {name}", program.display()),
            ));
        }
        if !arguments_allowed(&name, args) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("arguments {args:?} are not allowed for {name}"),
            ));
        }
        if name == crate::builtin::PROGRAM {
            return Ok(crate::builtin::run(args));
        }
        if console && let Some(screen) = fusionpc_win::ConsoleScreen::open() {
            return run_on_screen(&allowed, args, timeout, watch, &screen);
        }
        run_to_end(&allowed, args, timeout, watch)
    }
}

/// Runs `program` printing to the console `screen`, reading back what it printed four times a
/// second: `watch` gets each changed row as a line of its own, and the output is every row it
/// printed.
fn run_on_screen(
    program: &Path,
    args: &[String],
    timeout: Duration,
    watch: &mut dyn FnMut(&str),
    screen: &fusionpc_win::ConsoleScreen,
) -> io::Result<ProgramOutput> {
    screen.widen_when_hidden();
    let start = screen.cursor_row().unwrap_or(0);
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(screen.for_program()?))
        .stderr(Stdio::from(screen.for_program()?));
    let mut child = command.spawn()?;
    let mut shown: Vec<String> = Vec::new();
    let look = |shown: &mut Vec<String>, watch: &mut dyn FnMut(&str)| {
        let rows = screen.rows_from(start);
        for (at, row) in rows.iter().enumerate() {
            if shown.get(at) != Some(row) && !row.is_empty() {
                watch(&format!("{row}\n"));
            }
        }
        *shown = rows;
    };
    let started = Instant::now();
    let status = loop {
        look(&mut shown, watch);
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{} did not finish in time", program.display()),
            ));
        }
        thread::sleep(Duration::from_millis(250));
    };
    look(&mut shown, watch);
    let mut stdout = shown.join("\n");
    stdout.truncate(
        (0..=stdout.len().min(OUTPUT_LIMIT as usize))
            .rev()
            .find(|i| stdout.is_char_boundary(*i))
            .unwrap_or(0),
    );
    Ok(ProgramOutput {
        code: status.code(),
        stdout,
        stderr: String::new(),
    })
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Starts `program`, collects its output on helper threads (so a full pipe cannot stall it) and
/// waits for it to finish or for `timeout`, handing `watch` what it prints on the way.
fn run_to_end(
    program: &Path,
    args: &[String],
    timeout: Duration,
    watch: &mut dyn FnMut(&str),
) -> io::Result<ProgramOutput> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut command);
    let mut child = command.spawn()?;
    let (sender, printed) = mpsc::channel::<String>();
    let stdout = child.stdout.take().map(|pipe| {
        let sender = sender.clone();
        thread::spawn(move || read_limited(pipe, Some(&sender)))
    });
    drop(sender);
    let stderr = child
        .stderr
        .take()
        .map(|pipe| thread::spawn(move || read_limited(pipe, None)));
    let collect = |handle: Option<thread::JoinHandle<String>>| {
        handle.and_then(|h| h.join().ok()).unwrap_or_default()
    };

    let started = Instant::now();
    let status = loop {
        while let Ok(text) = printed.try_recv() {
            watch(&text);
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            collect(stdout);
            collect(stderr);
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{} did not finish in time", program.display()),
            ));
        }
        thread::sleep(Duration::from_millis(50));
    };
    let output = ProgramOutput {
        code: status.code(),
        stdout: collect(stdout),
        stderr: collect(stderr),
    };
    while let Ok(text) = printed.try_recv() {
        watch(&text);
    }
    Ok(output)
}

/// Reads a pipe to its end, keeping the first [`OUTPUT_LIMIT`] bytes and discarding the rest, and
/// sending each piece to `sender` as it comes. Some Windows programs (sfc) print UTF-16; its zero
/// bytes are dropped, which leaves the text readable.
fn read_limited(mut pipe: impl Read, sender: Option<&mpsc::Sender<String>>) -> String {
    let mut kept = Vec::new();
    let mut chunk = [0u8; 4096];
    while let Ok(n) = pipe.read(&mut chunk) {
        if n == 0 {
            break;
        }
        if let Some(sender) = sender {
            let _ = sender.send(String::from_utf8_lossy(&chunk[..n]).replace('\0', ""));
        }
        let room = usize::try_from(OUTPUT_LIMIT)
            .unwrap_or(0)
            .saturating_sub(kept.len());
        kept.extend_from_slice(&chunk[..n.min(room)]);
    }
    String::from_utf8_lossy(&kept).replace('\0', "")
}

/// Starts FusionPC's own command line (`fusionpc-cli.exe`, beside the running program) with `args`
/// and does not wait: it keeps running when the app is closed, with no console window. Only the
/// command line next to this program, and only a repair, a drive's analyze or optimize, stopping
/// those, or a Defender scan, can be started this way.
pub fn start_own_command_line(args: &[&str]) -> io::Result<u32> {
    let program = own_command_line(args)?;
    let mut command = Command::new(&program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_console_window(&mut command);
    Ok(command.spawn()?.id())
}

/// The same, but waits for it (up to `timeout`) and keeps what it printed: for a short job whose
/// answer the app shows, like `disk stop`.
pub fn run_own_command_line(args: &[&str], timeout: Duration) -> io::Result<ProgramOutput> {
    let program = own_command_line(args)?;
    let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
    run_to_end(&program, &args, timeout, &mut |_| {})
}

/// Runs FusionPC's own command line at normal rights from an elevated FusionPC, waiting up to
/// `timeout`; returns its exit code. Only the WinGet helper (`winget-call`, see
/// [`crate::winget`]) is started this way, with an answer file in FusionPC's temporary folder.
pub fn run_own_command_line_unelevated(args: &[&str], timeout: Duration) -> io::Result<u32> {
    let temp = std::env::temp_dir().join("FusionPC");
    let in_temp = |out: &str| {
        let out = Path::new(out);
        out.parent() == Some(temp.as_path())
            && out
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("winget-"))
    };
    let allowed = match args {
        ["winget-call", "installed", "--out", out] => in_temp(out),
        [
            "winget-call",
            "install" | "install-store" | "reinstall" | "reinstall-store" | "upgrade" | "uninstall",
            id,
            "--out",
            out,
        ] => crate::updater::valid_id(id) && in_temp(out),
        // An update to exactly the reviewed version, from its catalog or whichever has it, or the
        // download of its Windows Installer package for an update for everyone.
        [
            "winget-call",
            "upgrade" | "download-msi",
            id,
            "--version",
            version,
            "--out",
            out,
        ] => {
            crate::updater::valid_id(id) && crate::winget::exact_target(version, "") && in_temp(out)
        }
        [
            "winget-call",
            "upgrade" | "download-msi",
            id,
            "--version",
            version,
            "--source",
            catalog,
            "--out",
            out,
        ] => {
            crate::updater::valid_id(id)
                && !catalog.is_empty()
                && crate::winget::exact_target(version, catalog)
                && in_temp(out)
        }
        _ => false,
    };
    if !allowed {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{args:?} is not something FusionPC starts at normal rights"),
        ));
    }
    let program = std::env::current_exe()?
        .parent()
        .map(|folder| folder.join("fusionpc-cli.exe"))
        .ok_or_else(|| io::Error::other("the program's folder is unknown"))?;
    if !program.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is missing", program.display()),
        ));
    }
    let line = args
        .iter()
        .map(|a| format!("\"{a}\""))
        .collect::<Vec<_>>()
        .join(" ");
    fusionpc_win::unelevated::run(&program, &line, timeout)
}

/// `fusionpc-cli.exe` beside this program, if `args` are ones the app may start it with.
fn own_command_line(args: &[&str]) -> io::Result<std::path::PathBuf> {
    let allowed = match args {
        ["repair", "run", name, "--force"] => crate::repair::Repair::from_id(name).is_some(),
        ["disk", "analyze" | "optimize" | "check", drive] => {
            crate::commands::is_drive(drive.trim_end_matches(['\\', '/']))
        }
        ["disk", "stop"] => true,
        ["defender-scan", "quick" | "full"] => true,
        _ => false,
    };
    if !allowed {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{args:?} is not something the app starts"),
        ));
    }
    let program = std::env::current_exe()?
        .parent()
        .map(|folder| folder.join("fusionpc-cli.exe"))
        .ok_or_else(|| io::Error::other("the program's folder is unknown"))?;
    if !program.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is missing", program.display()),
        ));
    }
    Ok(program)
}

/// Stops and starts the allowlisted services (see [`crate::commands::ALLOWED_SERVICES`]) through
/// FusionPC's own `service` action, which waits until the service has stopped or started. Needs
/// administrator rights; without them the calls fail with `PermissionDenied`.
pub struct SystemServices<'a> {
    runner: &'a dyn CommandRunner,
    env: &'a dyn Fn(&str) -> Option<String>,
}

impl<'a> SystemServices<'a> {
    pub fn new(
        runner: &'a dyn CommandRunner,
        env: &'a dyn Fn(&str) -> Option<String>,
    ) -> SystemServices<'a> {
        SystemServices { runner, env }
    }

    fn act(&self, verb: &str, service: &str) -> io::Result<ProgramOutput> {
        let program = resolve_system_program(crate::builtin::PROGRAM, self.env)
            .map_err(|e| io::Error::other(format!("{e:?}")))?;
        self.runner.run(
            &program,
            &["service".to_string(), verb.to_string(), service.to_string()],
            Duration::from_secs(90),
        )
    }
}

fn service_error(verb: &str, service: &str, output: &ProgramOutput) -> io::Error {
    let kind = if output.code == Some(5) {
        io::ErrorKind::PermissionDenied
    } else {
        io::ErrorKind::Other
    };
    io::Error::new(
        kind,
        format!("could not {verb} {service}: {}", output.last_line()),
    )
}

impl ServiceControl for SystemServices<'_> {
    fn is_running(&self, name: &str) -> io::Result<bool> {
        crate::builtin::require_real_windows(self.env)?;
        Ok(fusionpc_win::services::state(name)? == Some(fusionpc_win::services::State::Running))
    }

    fn stop(&self, name: &str) -> io::Result<()> {
        let output = self.act("stop", name)?;
        match output.code {
            Some(0) => Ok(()),
            Some(
                fusionpc_win::services::ERROR_SERVICE_NOT_ACTIVE
                | fusionpc_win::services::ERROR_SERVICE_DOES_NOT_EXIST,
            ) => Ok(()),
            _ => Err(service_error("stop", name, &output)),
        }
    }

    fn start(&self, name: &str) -> io::Result<()> {
        let output = self.act("start", name)?;
        match output.code {
            Some(0 | fusionpc_win::services::ERROR_SERVICE_ALREADY_RUNNING) => Ok(()),
            _ => Err(service_error("start", name, &output)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_audit_counts_a_restart_code_as_done_only_for_its_own_program() {
        let exit = |code| -> io::Result<ProgramOutput> {
            Ok(ProgramOutput {
                code: Some(code),
                stdout: "The restore operation completed successfully.".into(),
                stderr: String::new(),
            })
        };
        let (detail, outcome) = audit_result("dism.exe", &exit(3010));
        assert_eq!(outcome, Ok(()));
        assert_eq!(
            detail.as_deref(),
            Some("exit code 3010: done, Windows needs a restart")
        );
        assert!(audit_result("sfc.exe", &exit(3010)).1.is_err());
        assert!(audit_result("dism.exe", &exit(1)).1.is_err());
        assert_eq!(audit_result("sfc.exe", &exit(0)).1, Ok(()));
        let none = Ok(ProgramOutput {
            code: None,
            stdout: String::new(),
            stderr: String::new(),
        });
        assert!(audit_result("dism.exe", &none).1.is_err(), "no exit code");
    }

    #[test]
    fn the_winget_helper_takes_only_a_version_and_catalog_shaped_as_reviewed() {
        let out = std::env::temp_dir()
            .join("FusionPC")
            .join("winget-test.json");
        let out = out.to_string_lossy();
        let up = ["winget-call", "upgrade", "7zip.7zip"];
        for rest in [
            // Not a version, not a catalog, an empty catalog, or the words in another order.
            vec!["--version", "1\" --force", "--out", &out],
            vec!["--version", "-1", "--out", &out],
            vec!["--version", "1.0", "--source", "a b", "--out", &out],
            vec!["--version", "1.0", "--source", "", "--out", &out],
            vec!["--source", "winget", "--version", "1.0", "--out", &out],
            // An answer file outside FusionPC's temporary folder.
            vec!["--version", "1.0", "--out", r"C:\x\winget-a.json"],
        ] {
            let args: Vec<&str> = up.iter().copied().chain(rest).collect();
            let refused = run_own_command_line_unelevated(&args, Duration::from_secs(1))
                .expect_err("refused before anything starts");
            assert_eq!(refused.kind(), io::ErrorKind::InvalidInput, "{args:?}");
        }
        let install = [
            "winget-call",
            "install",
            "7zip.7zip",
            "--version",
            "1.0",
            "--out",
            &out,
        ];
        let refused = run_own_command_line_unelevated(&install, Duration::from_secs(1));
        assert!(refused.is_err_and(|e| e.kind() == io::ErrorKind::InvalidInput));
        // The download for an update for everyone takes a reviewed version too, and only that.
        for args in [
            vec!["winget-call", "download-msi", "VideoLAN.VLC", "--out", &out],
            vec![
                "winget-call",
                "download-msi",
                "VideoLAN.VLC",
                "--version",
                "1\" -x",
                "--out",
                &out,
            ],
            vec![
                "winget-call",
                "download-msi",
                "VideoLAN.VLC",
                "--version",
                "1.0",
                "--source",
                "",
                "--out",
                &out,
            ],
        ] {
            let refused = run_own_command_line_unelevated(&args, Duration::from_secs(1));
            assert!(
                refused.is_err_and(|e| e.kind() == io::ErrorKind::InvalidInput),
                "{args:?}"
            );
        }
    }

    #[test]
    fn this_test_is_among_the_running_processes() {
        let running = running_processes().expect("snapshot");
        assert!(running.iter().any(|n| n.ends_with(".exe")), "{running:?}");
    }

    #[test]
    fn last_line_prefers_errors_and_is_short() {
        let output = ProgramOutput {
            code: Some(1),
            stdout: "fine\n\n".to_string(),
            stderr: "first\n  the real problem  \n\n".to_string(),
        };
        assert_eq!(output.last_line(), "the real problem");
        let only_out = ProgramOutput {
            stdout: "a\nb\n".to_string(),
            ..ProgramOutput::default()
        };
        assert_eq!(only_out.last_line(), "b");
        let long = ProgramOutput {
            stdout: "x".repeat(1000),
            ..ProgramOutput::default()
        };
        assert_eq!(long.last_line().len(), 200);
    }

    #[test]
    fn output_is_capped_but_the_pipe_is_still_drained() {
        let big = vec![b'a'; (OUTPUT_LIMIT as usize) * 3];
        let kept = read_limited(io::Cursor::new(big), None);
        assert_eq!(kept.len(), OUTPUT_LIMIT as usize);
    }

    #[test]
    fn the_system_runner_refuses_anything_off_the_list() {
        let env = crate::scan::system_env;
        let runner = SystemRunner { env: &env };
        let timeout = Duration::from_secs(5);
        let strings = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Wrong program.
        let err = runner
            .run(
                Path::new(r"C:\Windows\System32\cmd.exe"),
                &strings(&["/c", "echo"]),
                timeout,
            )
            .expect_err("cmd is not allowed");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        // Right name, wrong folder.
        let err = runner
            .run(
                Path::new(r"C:\evil\dism.exe"),
                &strings(&["/Online", "/Cleanup-Image", "/StartComponentCleanup"]),
                timeout,
            )
            .expect_err("wrong folder");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        // Right program, wrong arguments (checked before anything starts).
        if let Ok(sc) = resolve_system_program("sc.exe", &env) {
            let err = runner
                .run(&sc, &strings(&["delete", "bits"]), timeout)
                .expect_err("delete is not allowed");
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_system_runner_starts_nothing_when_system_root_is_not_windows() {
        // A program the person runs can point SystemRoot at a folder of its own; Repair run as
        // administrator would then start that folder's sfc.exe as administrator.
        let dir = crate::testutil::TempDir::new();
        dir.write("System32/sfc.exe", 10);
        let fake = dir.path().join(r"System32\sfc.exe");
        let root = dir.path().to_string_lossy().into_owned();
        let env = move |name: &str| {
            if name.eq_ignore_ascii_case("SystemRoot") {
                Some(root.clone())
            } else {
                crate::scan::system_env(name)
            }
        };
        let runner = SystemRunner { env: &env };
        let err = runner
            .run(&fake, &["/scannow".to_string()], Duration::from_secs(5))
            .expect_err("refused");
        assert!(
            err.to_string().contains("not the real Windows folder"),
            "{err}"
        );
    }

    #[test]
    fn a_real_service_query_reads_without_changing_anything() {
        if !cfg!(windows) {
            return;
        }
        let env = crate::scan::system_env;
        let runner = SystemRunner { env: &env };
        let services = SystemServices::new(&runner, &env);
        // Read-only: `sc query` only. Never stops or starts a service in a test.
        assert!(services.is_running("bits").is_ok());
    }

    #[test]
    fn real_tasklist_reports_something_on_windows() {
        if cfg!(windows) {
            let names = running_processes().expect("tasklist runs");
            assert!(!names.is_empty());
        }
    }

    #[test]
    fn exit_codes_read_as_numbers_not_code() {
        assert_eq!(exit_detail(Some(1)), "exit code 1");
        assert_eq!(
            exit_detail(Some(0x8007_0005_u32.cast_signed())),
            "exit code 0x80070005"
        );
        assert_eq!(exit_detail(Some(i32::MIN)), "exit code 0x80000000");
        assert_eq!(exit_detail(None), "no exit code");
    }
}
