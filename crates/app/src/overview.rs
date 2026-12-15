//! The Overview: the health score and its five areas, filled in live. Every reading
//! (`fusionpc_core::readings`) runs on its own thread when the app starts, and each area takes its
//! colour the moment its last reading arrives, so the page is never blank while the slow ones
//! (the junk scan, the Health check) finish. Under it, what is
//! recommended (`recommended`), three tiles (`tiles`), the cards, and last the Health check card
//! (`checkup`): the full report's other findings, what is fine, this PC and Save report.
//!
//! Ignite does the safe steps in one go (`fusionpc_core::ignite`): the selected junk, the startup
//! apps Windows says slow the start, a faster power plan. The person sees the list first, a box
//! per step, and after it ran, what each step did; then the PC is checked again. What it did and
//! the PC before and after it are kept (`fusionpc_core::lastignition`) for the "Last ignition" card,
//! whose Put back undoes what can be undone.
//!
//! Security and Up to date are handled in place (`fusionpc_core::errands`): the Security tile and
//! its recommendation, and the Updates card, open a dialog over the page with a box per job (a
//! restore point, each protection to turn on, Defender's jobs; each app update), and the "Just
//! done" card says how each went. The dialog's second button still opens the page.

use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use eframe::egui::{self, Color32, Ui};
use fusionpc_core::ignite::{self, Fix, Ground};
use fusionpc_core::lastignition::{self, Record};
use fusionpc_core::readings::{self, Reading};
use fusionpc_core::score::{self, Category, CategoryScore, Inputs, NEEDS_ACTION, Status};

use crate::text::{Ink, Role, Text};
use crate::theme::{AREA_FINE, AREA_LOOK, AREA_MINOR, AREA_NEEDS_ACTION, Theme};
use crate::widgets::{Button, Question};

/// What the page asks the shell to do.
pub enum Action {
    /// Open a page, by its menu tag.
    Open(&'static str),
    /// Ask this question; its answer goes back through [`Overview::ignite`].
    Ask(Question),
    /// Ask whether to put the last ignition back; Yes goes to [`Overview::put_back`].
    AskPutBack(Question),
    /// Offer the Security or Updates jobs in place: Yes goes to [`Overview::run_errands`], the
    /// second button opens [`Overview::errands_page`].
    AskErrands(Question),
    /// Start FusionPC again as administrator, for the start times.
    RunAsAdmin,
}

/// What arrives from the threads.
enum Arrived {
    Reading(Reading),
    Power(Vec<fusionpc_core::power::Plan>, Option<bool>),
    /// The system drive, for the hibernation step.
    Drive(Option<ignite::SystemDrive>),
    /// The reviewed Windows services, read when FusionPC runs as administrator.
    Services(Vec<fusionpc_core::tuning::Status>),
    /// One Ignite step's outcome and, when it went well, what it did; then the end of the run.
    Step(Result<String, String>, Option<lastignition::Done>),
    IgnitionDone,
}

/// Which area a reading measures; an area is known once all of its readings are in.
fn area_of(reading: &Reading) -> Category {
    match reading {
        Reading::Memory(_) | Reading::SlowStartup(_) => Category::Speed,
        Reading::Disk(_) | Reading::Junk(_) => Category::Space,
        Reading::ProtectionsOff(_) => Category::Security,
        Reading::Sharing { .. } | Reading::BroadExtensions(_) => Category::Privacy,
        Reading::UpToDate(_) => Category::UpToDate,
    }
}

/// How many readings each area waits for, in `Category::ALL`'s order.
const WAITS: [usize; 5] = [2, 2, 1, 2, 1];

/// What Ignite says when its record could not be kept: Put back cannot undo this run, and where
/// each change can still be undone.
fn unsaved_record(e: &std::io::Error) -> String {
    format!(
        "The record of this ignition could not be kept ({e}), so Put back cannot undo it. Each          change can still be undone on its own page: Startup Apps, Power, Services, and Space for          the hibernation file."
    )
}

/// What Put back says when what it did could not be saved.
fn unsaved_put_back(e: &std::io::Error) -> String {
    format!(
        "What was put back could not be saved ({e}). FusionPC keeps it while it is open and saves \
         it again before the next Put back."
    )
}

/// How many readings of what Ignite acts on come besides the score's: Power and Drive, and
/// Services for an administrator.
fn context_readings(elevated: bool) -> usize {
    if elevated { 3 } else { 2 }
}

pub struct Overview {
    inputs: Inputs,
    /// Readings still to come, per area.
    waiting: [usize; 5],
    /// What Ignite acts on that is still to come on the same channel: Power, Drive, and Services
    /// for an administrator. The channel stays open until these are in too.
    context_left: usize,
    arrived: Option<Receiver<Arrived>>,
    started: Instant,
    /// How long the whole check took, once it is done.
    took: Option<std::time::Duration>,
    /// One note a day of the score and its readings, and how the score moved since last week.
    history: fusionpc_core::scorehistory::History,
    week: Option<String>,
    /// What Ignite acts on, kept from the readings.
    ground: Ground,
    /// The steps the last question offered, in its order.
    offered: Vec<Fix>,
    /// Ignite running, and what its steps said.
    igniting: Option<Receiver<Arrived>>,
    said: Vec<Result<String, String>>,
    /// The score just before the last ignition, so the next check can say what it gained.
    before_ignite: Option<u32>,
    /// The last ignition, kept between starts in `last_path`; the one running, noted step by step.
    last: Option<Record>,
    last_path: Option<std::path::PathBuf>,
    running: Option<Record>,
    /// Ignite is done and the first full check after it is not noted yet.
    after_pending: bool,
    /// Putting the last ignition back, and what it said.
    putting_back: Option<Receiver<PutBackDone>>,
    put_back_said: Vec<Result<String, String>>,
    /// What Put back did could not be saved: the page's copy is newer than the kept one, and is
    /// saved again before the next Put back.
    unsaved_put_back: bool,
    /// The full Health check, run with each check, and whether to bring its card into view
    /// (a recommendation that only it explains).
    health: crate::checkup::Health,
    health_into_view: bool,
    /// The jobs the last Security or Updates dialog offered, in its order, and its page.
    errands_offered: Vec<fusionpc_core::errands::Errand>,
    errands_page: &'static str,
    /// Those jobs running, the one now, and what each said.
    errands_running: Option<Receiver<ErrandNews>>,
    errand_now: Option<String>,
    errand_said: Vec<Result<String, String>>,
    /// The score drawn as a fusion reactor, each area a stretch of its plasma.
    reactor: crate::reactor::Reactor,
    /// Whether automatic care is set up and the days since the last clean, for "Worth a look".
    care: fusionpc_core::attention::Readings,
    care_arriving: Option<Receiver<fusionpc_core::attention::Readings>>,
    /// The system drive's size and free bytes, and Windows Security's switches, for the tiles.
    facts: Facts,
    facts_arriving: Option<Receiver<Facts>>,
    /// Windows and the apps on the system drive, measured once in the background.
    measured: Option<fusionpc_core::storage::Measured>,
    measured_arriving: Option<Receiver<fusionpc_core::storage::Measured>>,
    /// WinGet's newer versions; `None` while it is asked.
    programs: Option<Result<Vec<fusionpc_core::updater::Update>, String>>,
    programs_arriving: Option<Receiver<Result<Vec<fusionpc_core::updater::Update>, String>>>,
    /// When the reading `programs` holds, or the one arriving, was asked: an answer asked
    /// earlier is older and never replaces it.
    programs_since: Option<Instant>,
}

/// What arrives from the jobs' thread.
enum ErrandNews {
    Started(String),
    Done(Result<String, String>),
    Finished,
}

/// What the tiles show beyond the score's readings.
#[derive(Default)]
struct Facts {
    disk: Option<(u64, u64)>,
    security: Option<fusionpc_core::security::Findings>,
    /// Windows' start-up log, and how many startup apps are on.
    boot: fusionpc_core::boot::BootState,
    startup_on: Option<usize>,
}

fn blank() -> Inputs {
    Inputs {
        memory_used: 0.0,
        disk_used: 0.0,
        slow_startup: None,
        cleanable: None,
        protections_off: None,
        privacy_left_on: 0,
        broad_extensions: None,
        up_to_date: None,
        updates_stopped: None,
    }
}

/// The "Just done" card: the job running, then what each said, in grey or the caution colour.
fn just_done(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    now: Option<&str>,
    said: &[Result<String, String>],
) {
    crate::widgets::section(ui, text, t, "Just done", None, |ui, text| {
        crate::widgets::section::row(ui, t, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let width = ui.available_width();
            for line in said {
                let (words, color) = match line {
                    Ok(words) => (words, t.secondary),
                    Err(words) => (words, t.caution),
                };
                // Each line of a message whole, and under a failure the command to run as
                // administrator when it names one.
                for words in words.lines() {
                    text.label(ui, words, Role::Body, Ink::new(color, t.card), Some(width));
                    if line.is_err() {
                        crate::apps::copy_admin_command(ui, text, t, words);
                    }
                }
            }
            if let Some(now) = now {
                text.label(ui, now, Role::Body, Ink::new(t.text, t.card), Some(width));
            }
        });
    });
}

/// The record once put back, and what each step said.
type PutBackDone = (Record, Vec<Result<String, String>>);

/// Seconds since 1970.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What each of the five areas is worth, out of the score's 100.
const AREA_POINTS: i32 = 20;

impl Overview {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        if self.igniting.is_some() {
            Some("running Ignite")
        } else if self.putting_back.is_some() {
            Some("putting the last ignition back")
        } else if self.errands_running.is_some() {
            Some(match self.errands_page {
                "updates" => "updating apps",
                _ => "changing Windows Security",
            })
        } else {
            None
        }
    }

    /// Starts every reading; `ctx` is woken as each arrives.
    pub fn start(ctx: &egui::Context) -> Self {
        let mut page = Self {
            inputs: blank(),
            waiting: WAITS,
            context_left: 0,
            arrived: None,
            started: Instant::now(),
            took: None,
            history: fusionpc_core::scorehistory::default_path()
                .map(|path| fusionpc_core::scorehistory::load(&path))
                .unwrap_or_default(),
            week: None,
            ground: Ground::default(),
            offered: Vec::new(),
            igniting: None,
            said: Vec::new(),
            before_ignite: None,
            last: lastignition::default_path().and_then(|path| lastignition::load(&path)),
            last_path: lastignition::default_path(),
            running: None,
            after_pending: false,
            putting_back: None,
            put_back_said: Vec::new(),
            unsaved_put_back: false,
            health: crate::checkup::Health::default(),
            health_into_view: false,
            errands_offered: Vec::new(),
            errands_page: "security",
            errands_running: None,
            errand_now: None,
            errand_said: Vec::new(),
            reactor: crate::reactor::Reactor::default(),
            care: fusionpc_core::attention::Readings::default(),
            care_arriving: None,
            facts: Facts::default(),
            facts_arriving: None,
            measured: None,
            measured_arriving: None,
            programs: None,
            programs_arriving: None,
            programs_since: None,
        };
        page.check(ctx);
        // Slow and still while the PC is used, so once per start.
        let (send, receive) = channel();
        let woken = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(fusionpc_core::storage::measure());
            woken.request_repaint();
        });
        page.measured_arriving = Some(receive);
        page
    }

    /// The program updates WinGet offers now, as the Updates tab just heard them, so Ignite never
    /// offers an update made since the Overview last asked (in a terminal, or on that tab).
    /// An answer asked before the Overview's own reading is older and is left out.
    pub fn take_updates(
        &mut self,
        list: Result<Vec<fusionpc_core::updater::Update>, String>,
        asked: Instant,
    ) {
        if self.programs_since.is_some_and(|since| asked < since) {
            return;
        }
        self.programs = Some(list);
        self.programs_arriving = None;
        self.programs_since = Some(asked);
    }

    /// Reads the PC again, as after a clean on another page.
    pub fn check(&mut self, ctx: &egui::Context) {
        let elevated = fusionpc_win::is_elevated() == Some(true);
        let (send, receive) = channel();
        // The Up to date reading comes from the Health check, which reads the same drivers and
        // hardware, so they are read once.
        let tell = send.clone();
        let woken = ctx.clone();
        self.health.check(ctx, move |report| {
            let _ = tell.send(Arrived::Reading(Reading::UpToDate(
                readings::up_to_date_in(report),
            )));
            woken.request_repaint();
        });
        for read in readings::all_but_up_to_date(elevated) {
            let send = send.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                // The page may be gone by then; nothing to tell.
                let _ = send.send(Arrived::Reading(read()));
                ctx.request_repaint();
            });
        }
        let (care_send, care_receive) = channel();
        let woken = ctx.clone();
        std::thread::spawn(move || {
            let automatic_care = match fusionpc_core::schedule::read_task() {
                fusionpc_core::schedule::Task::Scheduled(_) => Some(true),
                fusionpc_core::schedule::Task::None => Some(false),
                _ => None,
            };
            let days_since_clean = fusionpc_core::runlog::default_path()
                .and_then(|path| fusionpc_core::runlog::load(&path).ok())
                .and_then(|(runs, _)| fusionpc_core::runlog::last_cleaned(&runs))
                .map(|then| fusionpc_core::runlog::days_since(then, std::time::SystemTime::now()));
            let _ = care_send.send(fusionpc_core::attention::Readings {
                automatic_care,
                days_since_clean,
                previous_windows: fusionpc_core::junk::previous_windows_folder().is_dir(),
            });
            woken.request_repaint();
        });
        self.care_arriving = Some(care_receive);
        let (facts_send, facts_receive) = channel();
        let woken = ctx.clone();
        std::thread::spawn(move || {
            let disk = fusionpc_core::disk::system_drive_usage()
                .ok()
                .map(|usage| (usage.total, usage.free));
            let security = fusionpc_core::security::read(&fusionpc_core::registry::SystemRegistry);
            let elevated = fusionpc_win::is_elevated() == Some(true);
            let boot = fusionpc_core::boot::read_state(elevated);
            let startup_on = fusionpc_core::startup::list(
                &fusionpc_core::registry::SystemRegistry,
                &fusionpc_core::scan::system_env,
            )
            .iter()
            .filter(|entry| entry.enabled)
            .count();
            let _ = facts_send.send(Facts {
                disk,
                security: Some(security),
                boot,
                startup_on: Some(startup_on),
            });
            woken.request_repaint();
        });
        self.facts_arriving = Some(facts_receive);
        let (programs_send, programs_receive) = channel();
        let woken = ctx.clone();
        std::thread::spawn(move || {
            let _ = programs_send.send(fusionpc_core::updater::list().map_err(|e| e.to_string()));
            woken.request_repaint();
        });
        self.programs = None;
        self.programs_arriving = Some(programs_receive);
        self.programs_since = Some(Instant::now());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let (plans, battery) = ignite::read_power();
            let _ = send.send(Arrived::Power(plans, battery));
            let _ = send.send(Arrived::Drive(ignite::read_system_drive()));
            ctx.request_repaint();
            // The reviewed Windows services, which Ignite offers only to an administrator.
            if elevated {
                let suggested = fusionpc_core::bgpage::read().2.unwrap_or_default();
                let _ = send.send(Arrived::Services(suggested));
                ctx.request_repaint();
            }
        });
        self.ground = Ground::default();
        self.inputs = blank();
        self.waiting = WAITS;
        self.context_left = context_readings(elevated);
        self.arrived = Some(receive);
        self.started = Instant::now();
        self.took = None;
    }

    /// Takes in what has arrived since the last frame.
    fn take_in(&mut self) {
        let Some(arrived) = &self.arrived else {
            return;
        };
        let mut gone = false;
        loop {
            let arrived = match arrived.try_recv() {
                Ok(arrived) => arrived,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                // Every reader is done; nothing more can come.
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
            };
            let reading = match arrived {
                Arrived::Reading(reading) => reading,
                Arrived::Power(plans, battery) => {
                    self.ground.plans = plans;
                    self.ground.battery = battery;
                    self.context_left = self.context_left.saturating_sub(1);
                    continue;
                }
                Arrived::Drive(drive) => {
                    self.ground.drive = drive;
                    self.context_left = self.context_left.saturating_sub(1);
                    continue;
                }
                Arrived::Services(suggested) => {
                    self.ground.suggested = suggested;
                    self.ground.elevated = true;
                    self.context_left = self.context_left.saturating_sub(1);
                    continue;
                }
                Arrived::Step(..) | Arrived::IgnitionDone => continue,
            };
            match &reading {
                Reading::Junk(found) => self.ground.found = found.clone().unwrap_or_default(),
                Reading::SlowStartup(slow) => self.ground.slow = slow.clone().unwrap_or_default(),
                _ => {}
            }
            let at = Category::ALL
                .iter()
                .position(|c| *c == area_of(&reading))
                .unwrap_or(0);
            if let Some(left) = self.waiting.get_mut(at) {
                *left = left.saturating_sub(1);
            }
            reading.apply(&mut self.inputs);
        }
        if self.took.is_none() && self.waiting.iter().all(|left| *left == 0) {
            let took = self.started.elapsed();
            crate::applog::info(&format!("Overview read in {} ms", took.as_millis()));
            self.took = Some(took);
            self.note_today();
        }
        // The score can be complete before what Ignite acts on is in, so the channel stays open
        // until both are.
        if gone || (self.took.is_some() && self.context_left == 0) {
            self.arrived = None;
        }
    }

    /// Takes in what Ignite's steps said; when it is done, checks the PC again.
    fn take_in_ignition(&mut self, ctx: &egui::Context) {
        if self.take_in_steps() {
            self.check(ctx);
        }
    }

    /// Takes in what Ignite's steps said and did; returns whether the run is over, its record then
    /// kept as the last ignition.
    fn take_in_steps(&mut self) -> bool {
        let Some(running) = &self.igniting else {
            return false;
        };
        let mut done = false;
        while let Ok(arrived) = running.try_recv() {
            match arrived {
                Arrived::Step(said, did) => {
                    self.said.push(said);
                    if let (Some(record), Some(did)) = (&mut self.running, did) {
                        record.done.push(did);
                    }
                }
                Arrived::IgnitionDone => done = true,
                _ => {}
            }
        }
        if done {
            self.igniting = None;
            if let Some(record) = self.running.take() {
                self.last = Some(record);
                if let Err(e) = self.try_save_last() {
                    // Put back needs this record, so its loss is said like a failed step.
                    self.said.push(Err(unsaved_record(&e)));
                }
                self.after_pending = true;
            }
        }
        done
    }

    /// Keeps the last ignition in `last_path`, for Put back and the Last ignition card.
    fn try_save_last(&self) -> std::io::Result<()> {
        match (&self.last, &self.last_path) {
            (Some(record), Some(path)) => lastignition::save(path, record),
            _ => Ok(()),
        }
    }

    /// Notes the first full check after Ignite as its "after", and the first start Windows records
    /// after it.
    fn note_after(&mut self, total: Option<u32>) {
        let mut changed = false;
        if let Some(record) = &mut self.last {
            if let fusionpc_core::boot::BootState::Ready(report) = &self.facts.boot {
                let newest = report.latest().map(|boot| lastignition::Start {
                    when: boot.when.clone(),
                    seconds: boot.seconds,
                });
                changed |= lastignition::note_start(record, newest.as_ref());
            }
            if self.after_pending && total.is_some() && self.facts_arriving.is_none() {
                record.after = Some(lastignition::Measure {
                    score: total,
                    free: self.facts.disk.map(|(_, free)| free),
                    startup_on: self.facts.startup_on,
                });
                self.after_pending = false;
                changed = true;
            }
        }
        if changed
            && let (Some(record), Some(path)) = (&self.last, &self.last_path)
            && let Ok(kept) = lastignition::save_notes(path, record)
        {
            // What the command line saved meanwhile stays; the page takes it.
            self.last = Some(kept);
        }
    }

    /// The question before putting the last ignition back: each step it undoes, and what stays.
    fn put_back_question(&self) -> Option<Question> {
        let record = self.last.as_ref()?;
        Some(Question {
            notes: lastignition::stays(record)
                .into_iter()
                .map(String::from)
                .collect(),
            final_step: true,
            ..Question::new(
                "Put the last ignition back?",
                lastignition::put_back_lines(record),
                "Put back",
            )
        })
    }

    /// Puts the last ignition back in the background; then the PC is checked again.
    pub fn put_back(&mut self, ctx: &egui::Context) {
        if self.putting_back.is_some() || self.igniting.is_some() {
            return;
        }
        let Some(mut record) = self.current_last() else {
            return;
        };
        if !lastignition::can_put_back(&record) {
            return;
        }
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let said = lastignition::put_back(&mut record, now(), &lastignition::SystemPutBack);
            let _ = send.send((record, said));
            ctx.request_repaint();
        });
        self.put_back_said.clear();
        self.putting_back = Some(receive);
    }

    /// Turns a page the Overview would open into its dialog when the jobs can be done in place:
    /// Security (as administrator, with something to offer) and Updates (once WinGet has named
    /// newer versions). Anything else, or while jobs run, still opens the page.
    fn in_place(&mut self, action: Action) -> Action {
        let Action::Open(page) = action else {
            return action;
        };
        use fusionpc_core::errands;
        let offered = self.errands_for(page);
        let (title, yes, also, note) = match page {
            "security" => (
                "Protect this PC?",
                "Go ahead",
                "Open Security",
                errands::SECURITY_NOTE,
            ),
            "updates" => (
                "Update apps?",
                "Update",
                "Open Updates",
                errands::UPDATES_NOTE,
            ),
            _ => return action,
        };
        if offered.is_empty() {
            return action;
        }
        self.errands_page = page;
        let choices = offered
            .iter()
            .map(|(errand, on)| (errands::line(errand), *on))
            .collect();
        self.errands_offered = offered.into_iter().map(|(errand, _)| errand).collect();
        Action::AskErrands(Question {
            choices,
            notes: vec![note.to_string()],
            also: Some(also.to_string()),
            // Opening the page needs nothing selected.
            also_always: true,
            ..Question::new(title, Vec::new(), yes)
        })
    }

    /// The jobs the Overview offers in place of opening `page`; empty when it just opens it
    /// (nothing to offer, not Security or Updates, or jobs already running).
    fn errands_for(&self, page: &str) -> Vec<(fusionpc_core::errands::Errand, bool)> {
        use fusionpc_core::errands;
        if self.errands_running.is_some() {
            return Vec::new();
        }
        match page {
            "security" => self
                .facts
                .security
                .as_ref()
                .map_or_else(Vec::new, |findings| {
                    errands::security(findings, fusionpc_win::is_elevated() == Some(true))
                }),
            "updates" => match &self.programs {
                Some(Ok(list)) => errands::updates(list),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// Where a Health check finding's button goes: its page, or Windows' own page, opened here;
    /// one with neither brings the Health check card into view.
    fn go_to_finding(
        &mut self,
        findings: &[fusionpc_core::health::Finding],
        index: usize,
    ) -> Option<Action> {
        use fusionpc_core::checkup::Go;
        match findings
            .get(index)
            .and_then(|f| f.tool)
            .and_then(fusionpc_core::checkup::go_for)
        {
            Some((Go::Page(page), _)) => Some(Action::Open(page)),
            Some((Go::Windows(page), _)) => {
                let _ = fusionpc_win::shell_open(page, "");
                None
            }
            None => {
                self.health_into_view = true;
                None
            }
        }
    }

    /// The page the last Security or Updates dialog stands for.
    pub fn errands_page(&self) -> &'static str {
        self.errands_page
    }

    /// Runs the jobs whose boxes were selected, one after another; then checks the PC again.
    pub fn run_errands(&mut self, ctx: &egui::Context, picked: &[bool]) {
        let chosen: Vec<fusionpc_core::errands::Errand> = self
            .errands_offered
            .iter()
            .zip(picked)
            .filter(|(_, on)| **on)
            .map(|(errand, _)| errand.clone())
            .collect();
        if chosen.is_empty() || self.errands_running.is_some() {
            return;
        }
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for errand in &chosen {
                let _ = send.send(ErrandNews::Started(fusionpc_core::errands::doing(errand)));
                ctx.request_repaint();
                let _ = send.send(ErrandNews::Done(fusionpc_core::errands::run(errand)));
                ctx.request_repaint();
            }
            let _ = send.send(ErrandNews::Finished);
            ctx.request_repaint();
        });
        self.errand_said.clear();
        self.errand_now = None;
        self.errands_running = Some(receive);
    }

    /// Takes in what the jobs said; returns whether they are all done.
    fn take_in_errand_news(&mut self) -> bool {
        let Some(running) = &self.errands_running else {
            return false;
        };
        let mut finished = false;
        while let Ok(news) = running.try_recv() {
            match news {
                ErrandNews::Started(now) => self.errand_now = Some(now),
                ErrandNews::Done(said) => self.errand_said.push(said),
                ErrandNews::Finished => finished = true,
            }
        }
        if finished {
            self.errands_running = None;
            self.errand_now = None;
        }
        finished
    }

    /// The last ignition as it is kept now, not as this page last read it: the command line may
    /// have put it back meanwhile. When the kept one differs, the page takes it and says so, and
    /// nothing is put back until the person looks again.
    fn current_last(&mut self) -> Option<Record> {
        let cached = self.last.clone()?;
        let Some(path) = self.last_path.clone() else {
            return Some(cached);
        };
        // The page's copy holds a Put back that could not be saved: save it now, or put nothing
        // back, since the kept copy would undo steps that are already back.
        if self.unsaved_put_back {
            if let Err(e) = lastignition::save(&path, &cached) {
                self.put_back_said = vec![Err(unsaved_put_back(&e))];
                return None;
            }
            self.unsaved_put_back = false;
        }
        let path = &path;
        let kept = lastignition::load(path);
        if kept.as_ref() == Some(&cached) {
            return Some(cached);
        }
        self.last = kept;
        self.put_back_said = vec![Err(
            "The last ignition changed since this page read it, perhaps put back from the command              line. Nothing was changed; look at it again before putting it back."
                .to_string(),
        )];
        None
    }

    /// Takes in what putting the ignition back said; then checks the PC again.
    fn take_in_put_back(&mut self, ctx: &egui::Context) {
        let Some((record, said)) = self.putting_back.as_ref().and_then(|r| r.try_recv().ok())
        else {
            return;
        };
        self.putting_back = None;
        self.took_put_back(record, said);
        self.check(ctx);
    }

    /// Keeps what Put back did and what it said; a save that fails is said too, and the page's
    /// copy is saved again before the next Put back.
    fn took_put_back(&mut self, record: Record, said: Vec<Result<String, String>>) {
        self.last = Some(record);
        self.put_back_said = said;
        if let Err(e) = self.try_save_last() {
            self.unsaved_put_back = true;
            self.put_back_said.push(Err(unsaved_put_back(&e)));
        }
    }

    /// The review: a box per step, how to put each kind back.
    fn review(&mut self) -> Question {
        self.review_only(None)
    }

    /// The Updates card: Windows Update, then the apps WinGet has newer versions of.
    fn updates_card(&self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        let mut go = None;
        crate::widgets::section(ui, text, t, "Updates", None, |ui, text| {
            let windows = "Windows' own page shows the updates waiting for this PC.";
            if crate::widgets::section::line(
                ui,
                text,
                t,
                "\u{E895}",
                "Windows Update",
                windows,
                false,
                Some("Open"),
            ) {
                let _ = fusionpc_win::shell_open("ms-settings:windowsupdate", "");
            }
            let (title, detail, look, link) = match &self.programs {
                Some(Ok(list)) if !list.is_empty() => {
                    let mut names: Vec<String> = list
                        .iter()
                        .take(3)
                        .map(|u| format!("{} {} \u{2192} {}", u.name, u.version, u.available))
                        .collect();
                    if list.len() > 3 {
                        names.push(format!("and {} more", list.len() - 3));
                    }
                    (
                        format!(
                            "{} a newer version",
                            fusionpc_core::describe::plural(list.len(), "app has", "apps have")
                        ),
                        names.join(" \u{b7} "),
                        true,
                        Some("See all"),
                    )
                }
                Some(Ok(_)) => (
                    "Apps".to_string(),
                    "Every app WinGet knows is up to date.".to_string(),
                    false,
                    Some("Open"),
                ),
                Some(Err(_)) => (
                    "Apps".to_string(),
                    "WinGet could not say which apps have a newer version.".to_string(),
                    false,
                    Some("Open"),
                ),
                None => (
                    "Apps".to_string(),
                    "Asking WinGet for newer versions\u{2026}".to_string(),
                    false,
                    None,
                ),
            };
            if crate::widgets::section::line(ui, text, t, "\u{E71D}", &title, &detail, look, link) {
                go = Some(Action::Open("updates"));
            }
        });
        go
    }

    /// The Ignite question with only the steps whose keys are in `only`, or all of them.
    fn review_only(&mut self, only: Option<&[String]>) -> Question {
        self.offered = self
            .ignite_steps()
            .into_iter()
            .filter(|fix| only.is_none_or(|keys| keys.contains(&ignite::key(fix))))
            .collect();
        Question {
            choices: self
                .offered
                .iter()
                .map(|fix| (ignite::line(fix), ignite::on_by_default(fix)))
                .collect(),
            notes: ignite::how_to_undo(&self.offered)
                .into_iter()
                .map(String::from)
                .collect(),
            ..Question::new("Ignite?", Vec::new(), "Ignite")
        }
    }

    /// Runs the steps whose boxes were selected in the review, one after another.
    pub fn ignite(&mut self, ctx: &egui::Context, picked: &[bool]) {
        let steps: Vec<Fix> = self
            .offered
            .iter()
            .zip(picked)
            .filter(|(_, on)| **on)
            .map(|(fix, _)| fix.clone())
            .collect();
        if steps.is_empty() || self.igniting.is_some() {
            return;
        }
        let ground = self.ground.clone();
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for step in &steps {
                let outcome = ignite::run(step, &ground);
                let did = lastignition::done_of(step, &ground, &outcome);
                let _ = send.send(Arrived::Step(outcome, did));
                ctx.request_repaint();
            }
            let _ = send.send(Arrived::IgnitionDone);
            ctx.request_repaint();
        });
        self.said.clear();
        self.before_ignite = self.took.map(|_| score::score(&score::parts(&self.inputs)));
        self.igniting = Some(receive);
        // The PC just before, for the "Last ignition" card.
        let start_before = match &self.facts.boot {
            fusionpc_core::boot::BootState::Ready(report) => {
                report.latest().map(|boot| lastignition::Start {
                    when: boot.when.clone(),
                    seconds: boot.seconds,
                })
            }
            _ => None,
        };
        self.running = Some(Record {
            at: now(),
            before: lastignition::Measure {
                score: self.before_ignite,
                free: self.facts.disk.map(|(_, free)| free),
                startup_on: self.facts.startup_on,
            },
            after: None,
            start_before,
            start_after: None,
            done: Vec::new(),
            put_back: None,
            restored: Vec::new(),
        });
        self.after_pending = false;
        self.put_back_said.clear();
    }

    /// Notes today's reading in the score history once a check is complete, saves it (a failed
    /// save is ignored: the history is only a convenience), and words how the score moved since
    /// last week.
    fn note_today(&mut self) {
        use fusionpc_core::scorehistory::{Note, changes, default_path, save};
        let parts = score::parts(&self.inputs);
        let today = fusionpc_core::system::today().days();
        let note = Note {
            day: today,
            score: score::score(&parts),
            categories: score::categories(&parts)
                .iter()
                .map(|c| (c.status != Status::Unknown).then_some(c.points))
                .collect(),
            free: self.facts.disk.map_or(0, |(_, free)| free),
            start: match &self.facts.boot {
                fusionpc_core::boot::BootState::Ready(report) => report.latest().map(|b| b.seconds),
                _ => None,
            },
            protections_on: self
                .facts
                .security
                .as_ref()
                .and_then(fusionpc_core::security::tally)
                .map(|t| t.on),
        };
        self.week = self
            .history
            .last_week(today)
            .and_then(|before| changes(&note, before).health)
            .map(|(words, _)| words);
        self.history.record(note);
        // Tests never write the person's score history.
        if let Some(path) = default_path().filter(|_| !cfg!(test)) {
            let _ = save(&path, &self.history);
        }
    }

    /// Ignite's steps: what core reads from this PC, and the program updates winget offers (their
    /// boxes start cleared: an update cannot be put back and takes minutes).
    fn ignite_steps(&self) -> Vec<Fix> {
        let mut steps = ignite::steps(&self.ground);
        if let Some(Ok(list)) = &self.programs {
            steps.extend(ignite::updates_step(list));
        }
        steps
    }

    fn measured(&self, category: Category) -> bool {
        Category::ALL
            .iter()
            .position(|c| *c == category)
            .and_then(|at| self.waiting.get(at))
            .is_some_and(|left| *left == 0)
    }

    /// Draws the page. Returns what the shell should do: open a page, or ask a question.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        update_notice: Option<String>,
    ) -> Option<Action> {
        self.take_in();
        if let Some(care) = self.care_arriving.as_ref().and_then(|r| r.try_recv().ok()) {
            self.care = care;
            self.care_arriving = None;
        }
        if let Some(facts) = self.facts_arriving.as_ref().and_then(|r| r.try_recv().ok()) {
            self.facts = facts;
            self.facts_arriving = None;
        }
        if let Some(measured) = self
            .measured_arriving
            .as_ref()
            .and_then(|r| r.try_recv().ok())
        {
            self.measured = Some(measured);
            self.measured_arriving = None;
        }
        if let Some(list) = self
            .programs_arriving
            .as_ref()
            .and_then(|r| r.try_recv().ok())
        {
            self.programs = Some(list);
            self.programs_arriving = None;
        }
        self.take_in_ignition(ui.ctx());
        self.take_in_put_back(ui.ctx());
        if self.take_in_errand_news() {
            self.check(ui.ctx());
        }
        self.health.take_in();
        let parts = score::parts(&self.inputs);
        let areas: Vec<CategoryScore> = score::categories(&parts)
            .into_iter()
            .map(|mut area| {
                // An area still waiting shows as not measured, whatever its quick parts say.
                if !self.measured(area.category) {
                    area.status = Status::Unknown;
                }
                area
            })
            .collect();
        let done = self.took.is_some();
        let total = done.then(|| score::score(&parts));
        self.note_after(total);
        let mut action = None;

        // Each area is a fifth of the score: its stretch of plasma burns by what it keeps of 20.
        let parts_shown = areas
            .iter()
            .map(|area| crate::reactor::Part {
                score: (AREA_POINTS + area.points).clamp(0, AREA_POINTS) as f32,
                of: AREA_POINTS as f32,
                color: color(area),
            })
            .collect();
        self.reactor
            .feed(parts_shown, !done, self.igniting.is_some(), total);

        // The score and what it means, all on the reactor's chamber: the reactor, and beside it
        // the headline, each area with its bar, and the buttons.
        let chamber = crate::reactor::chamber();
        let frame = egui::Frame::new()
            .fill(chamber.ground)
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::same(24));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let room = ui.available_width();
            let (wide, width) = reactor_layout(room);
            let mut hover = None;
            if wide {
                // The reactor centred on the readings' height, as it was last frame.
                let memo = egui::Id::NULL.with("overview-console-height");
                let console_height = ui.ctx().data(|d| d.get_temp::<f32>(memo)).unwrap_or(0.0);
                let reactor_height = crate::reactor::height_for(width);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.add_space(((console_height - reactor_height) / 2.0).max(0.0));
                        self.reactor_with_tooltip(ui, text, t, &areas, width);
                    });
                    ui.add_space(32.0);
                    let console = ui.vertical(|ui| {
                        ui.add_space(8.0);
                        (hover, action) = self.console(ui, text, t, &areas, total, chamber);
                    });
                    let height = console.response.rect.height();
                    ui.ctx().data_mut(|d| d.insert_temp(memo, height));
                });
            } else {
                // Narrow: a smaller reactor, centred, so the readings stay near the top.
                ui.horizontal(|ui| {
                    ui.add_space(((room - width) / 2.0).max(0.0));
                    self.reactor_with_tooltip(ui, text, t, &areas, width);
                });
                ui.add_space(16.0);
                (hover, action) = self.console(ui, text, t, &areas, total, chamber);
            }
            self.reactor.set_hover(hover);
        });

        // Recommended: what costs points, the most first; then what is worth a look.
        ui.add_space(16.0);
        let mut looks = fusionpc_core::attention::looks(&self.care);
        if let Some(detail) = update_notice {
            looks.push(fusionpc_core::attention::Look {
                glyph: "\u{E777}",
                title: "FusionPC update",
                detail,
                page: "about",
            });
        }
        let fixes = if done {
            ignite::steps(&self.ground)
        } else {
            Vec::new()
        };
        let found_junk = (!self.ground.found.is_empty()).then(|| {
            self.ground
                .found
                .iter()
                .filter(|row| row.is_junk())
                .map(|row| row.size)
                .sum()
        });
        // The full report's findings, each score part pointing at its own.
        let findings = self
            .health
            .report()
            .map(|report| report.findings.clone())
            .unwrap_or_default();
        let aligned = fusionpc_core::recommend::align(&parts, &findings);
        let recommendations =
            fusionpc_core::recommend::list(&aligned, &fixes, &findings, found_junk, looks);
        let pressed = crate::recommended::show(
            ui,
            text,
            t,
            &recommendations,
            !done,
            self.igniting.is_none(),
            level,
        );
        match pressed {
            Some(fusionpc_core::recommend::Act::Fix(keys)) => {
                action = Some(Action::Ask(self.review_only(Some(&keys))));
            }
            Some(fusionpc_core::recommend::Act::Page("home")) => self.health_into_view = true,
            Some(fusionpc_core::recommend::Act::Page(page)) => action = Some(Action::Open(page)),
            Some(fusionpc_core::recommend::Act::Finding(index)) => {
                action = self.go_to_finding(&findings, index);
            }
            None => {}
        }

        // Three tiles: the drive, updates, security; each opens its page.
        ui.add_space(12.0);
        let gib = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
        let (drive_line, drive_look) = match self.facts.disk {
            Some((total, free)) if total > 0 => (
                format!("{:.0} GB free of {:.0} GB", gib(free), gib(total)),
                (free as f64) < total as f64 * 0.1,
            ),
            _ => ("Reading the drive\u{2026}".to_string(), false),
        };
        let up_to_date = areas.iter().find(|a| a.category == Category::UpToDate);
        let issues: Vec<&str> = up_to_date
            .map(|area| {
                area.parts
                    .iter()
                    .filter(|part| part.status == Status::Attention)
                    .map(|part| part.label.as_str())
                    .collect()
            })
            .unwrap_or_default();
        let (updates_line, updates_look) = match issues.as_slice() {
            [] if up_to_date.is_none_or(|a| a.status == Status::Unknown) => {
                ("Checking\u{2026}".to_string(), false)
            }
            [] => ("Up to date".to_string(), false),
            // One says what it is; more are counted.
            [one] => (one.to_string(), true),
            more => (
                fusionpc_core::describe::plural(more.len(), "thing to check", "things to check"),
                true,
            ),
        };
        let tally = self
            .facts
            .security
            .as_ref()
            .and_then(fusionpc_core::security::tally);
        let (security_line, security_look) = match &tally {
            Some(t) => (
                format!("{} of {} protections on", t.on, t.known),
                !t.off.is_empty(),
            ),
            None => ("Reading Windows Security\u{2026}".to_string(), false),
        };
        let tiles = [
            crate::tiles::Tile {
                glyph: "\u{EDA2}",
                title: "System drive",
                detail: &drive_line,
                look: drive_look,
            },
            crate::tiles::Tile {
                glyph: "\u{E895}",
                title: "Up to date",
                detail: &updates_line,
                look: updates_look,
            },
            crate::tiles::Tile {
                glyph: "\u{EA18}",
                title: "Security",
                detail: &security_line,
                look: security_look,
            },
        ];
        match crate::tiles::show(ui, text, t, &tiles) {
            Some(0) => action = Some(Action::Open("space")),
            Some(1) => {
                let waiting = match &self.programs {
                    Some(Ok(list)) => list.len(),
                    _ => 0,
                };
                match fusionpc_core::checkup::first_update(&findings, waiting) {
                    fusionpc_core::checkup::UpdateGo::Page("home") => {
                        self.health_into_view = true;
                    }
                    fusionpc_core::checkup::UpdateGo::Page(page) => {
                        action = Some(Action::Open(page));
                    }
                    fusionpc_core::checkup::UpdateGo::Finding(index) => {
                        action = self.go_to_finding(&findings, index);
                    }
                }
            }
            Some(_) => action = Some(Action::Open("security")),
            None => {}
        }

        // The Security or Updates jobs just done here.
        if self.errands_running.is_some() || !self.errand_said.is_empty() {
            ui.add_space(12.0);
            just_done(ui, text, t, self.errand_now.as_deref(), &self.errand_said);
        }
        // What Ignite could not do, in full: the line under its button has room for the first
        // failure's first line only.
        let failed = ignite_failures(&self.said);
        if self.igniting.is_none() && !failed.is_empty() {
            ui.add_space(12.0);
            just_done(ui, text, t, None, &failed);
        }

        // What the last ignition did, before and after, and Put back.
        if let Some(record) = &self.last {
            ui.add_space(12.0);
            let shown = crate::ignitioncard::Shown {
                record,
                busy: self.putting_back.is_some() || self.igniting.is_some(),
                said: &self.put_back_said,
                now: now(),
                offset: fusionpc_win::utc_offset_seconds(),
            };
            if crate::ignitioncard::show(ui, text, t, &shown)
                && let Some(question) = self.put_back_question()
            {
                action = Some(Action::AskPutBack(question));
            }
        }

        // Two columns of cards, one when narrow: Updates and the drive, and Startup.
        ui.add_space(12.0);
        let narrow = ui.available_width() < 760.0;
        let found_junk = (!self.ground.found.is_empty()).then(|| {
            self.ground
                .found
                .iter()
                .filter(|row| row.is_junk())
                .map(|row| row.size)
                .sum()
        });
        let left = |ui: &mut Ui, text: &mut Text| self.updates_card(ui, text, t);
        let slow: Vec<u64> = self.ground.slow.iter().map(|app| app.seconds).collect();
        let start = crate::startcard::Start {
            boot: &self.facts.boot,
            on: self.facts.startup_on,
            slow: &slow,
        };
        let elevated = fusionpc_win::is_elevated() == Some(true);
        let startup = |ui: &mut Ui, text: &mut Text| match crate::startcard::show(
            ui, text, t, &start, elevated,
        ) {
            Some(crate::startcard::Go::Startup) => Some(Action::Open("startup")),
            Some(crate::startcard::Go::RunAsAdmin) => Some(Action::RunAsAdmin),
            None => None,
        };
        if narrow {
            let ctx = ui.ctx().clone();
            crate::widgets::section::stretch(&ctx, "System drive", None);
            crate::widgets::section::stretch(&ctx, "Startup", None);
            if let Some(go) = left(ui, text) {
                action = Some(go);
            }
            ui.add_space(12.0);
            if let Some(go) = startup(ui, text) {
                action = Some(go);
            }
            ui.add_space(12.0);
            if crate::drivecard::show(ui, text, t, self.facts.disk, self.measured, found_junk) {
                action = Some(Action::Open("space"));
            }
        } else {
            let half = (ui.available_width() - 12.0) / 2.0;
            // Updates and the drive on the left, Startup on the right; the shorter column's last
            // card stretches so both end level (from the heights of the last frame).
            let ctx = ui.ctx().clone();
            let natural = |title| crate::widgets::section::natural_height(&ctx, title);
            if let (Some(updates), Some(drive), Some(start)) = (
                natural("Updates"),
                natural("System drive"),
                natural("Startup"),
            ) {
                let (drive_to, start_to) = even_up(updates + 12.0 + drive, start);
                let a = crate::widgets::section::stretch(
                    &ctx,
                    "System drive",
                    drive_to.map(|extra| drive + extra),
                );
                let b = crate::widgets::section::stretch(
                    &ctx,
                    "Startup",
                    start_to.map(|extra| start + extra),
                );
                if a || b {
                    ctx.request_repaint();
                }
            }
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.vertical(|ui| {
                    ui.set_width(half);
                    if let Some(go) = left(ui, text) {
                        action = Some(go);
                    }
                    ui.add_space(12.0);
                    let disk = self.facts.disk;
                    if crate::drivecard::show(ui, text, t, disk, self.measured, found_junk) {
                        action = Some(Action::Open("space"));
                    }
                });
                ui.vertical(|ui| {
                    ui.set_width(half);
                    if let Some(go) = startup(ui, text) {
                        action = Some(go);
                    }
                });
            });
        }
        // Last, the Health check: what Recommended does not show, what is fine, this PC.
        ui.add_space(12.0);
        let shown: Vec<String> = recommendations.iter().map(|r| r.title.clone()).collect();
        let into_view = std::mem::take(&mut self.health_into_view);
        // Security and Updates ask first when there are jobs to offer; their links say so.
        let asks: Vec<&str> = ["security", "updates"]
            .into_iter()
            .filter(|page| !self.errands_for(page).is_empty())
            .collect();
        if let Some(page) = self.health.show(ui, text, t, &shown, &asks, into_view) {
            action = Some(Action::Open(page));
        }
        ui.add_space(4.0);
        if !done {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        action.map(|action| self.in_place(action))
    }

    /// The reactor, with a tooltip saying what takes an area's points off when it is pointed at.
    fn reactor_with_tooltip(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        areas: &[CategoryScore],
        width: f32,
    ) {
        let response = self.reactor.show(ui, width);
        if let Some(area) = self.reactor.ring_hover().and_then(|k| areas.get(k)) {
            crate::widgets::Tooltip::new(&short(area))
                .title(area.category.label())
                .show(ui, &response, text, t);
        } else {
            // Anywhere else on it: what the reactor stands for.
            crate::widgets::Tooltip::new(TOKAMAK)
                .title("What is a tokamak?")
                .show(ui, &response, text, t);
        }
    }

    /// Beside the reactor: the score and the reactor's readout, each area with its points in two
    /// columns, what is going on, the buttons, and what Ignite will do. Returns the area pointed
    /// at, and what to do.
    fn console(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        areas: &[CategoryScore],
        total: Option<u32>,
        chamber: crate::reactor::Chamber,
    ) -> (Option<usize>, Option<Action>) {
        let done = self.took.is_some();
        let ground = chamber.ground;
        let ink = Ink::new(chamber.text, ground);
        let quiet = Ink::new(chamber.quiet, ground);
        let wrap = ui.available_width();
        // Each part keeps the room its usual text needs, so the panel and its buttons stay put
        // while the words change; only text that no longer fits (a narrow window, a long report)
        // makes it taller.
        let small = text.measure(ui.ctx(), "Ag", Role::Readout, ink, None).y;
        // The score once, and beside it the reactor's readout of how the plasma stands.
        let display = text.measure(ui.ctx(), "0", Role::Display, ink, None).y;
        let left = areas.iter().filter(|a| a.points < 0).count();
        let waiting: Vec<&str> = areas
            .iter()
            .filter(|a| !self.measured(a.category))
            .map(|a| a.category.label())
            .collect();
        let (state, measure) = readout(done, self.igniting.is_some(), total, left, &waiting);
        ui.horizontal(|ui| {
            ui.set_min_height(display);
            if total.is_some() {
                let shown = self.reactor.total().round().max(0.0) as u32;
                text.label(ui, &shown.to_string(), Role::Display, ink, None);
                ui.add_space(14.0);
            }
            ui.vertical(|ui| {
                ui.add_space((display - small * 2.0).max(0.0) / 2.0);
                let state_ink = Ink::new(chamber.readout, ground);
                text.label(ui, &state, Role::Readout, state_ink, None);
                let measure_ink = Ink::new(chamber.readout_measure, ground);
                text.label(ui, &measure, Role::Readout, measure_ink, None);
            });
        });
        ui.add_space(10.0);
        let (hover, opened) = self.area_rows(ui, text, t, areas, chamber);
        ui.add_space(10.0);
        // Every slot below keeps its room whatever it says, so the buttons never move: one
        // readout line (reading, igniting, how the burn went, the week's change), the buttons,
        // then two lines for what is going on.
        let (label, label_color) = message_label(self, total);
        let (slot, _) = ui.allocate_exact_size(egui::vec2(wrap, small), egui::Sense::hover());
        let readout = Ink::new(label_color.unwrap_or(chamber.tag), ground);
        text.paint(ui, slot.min, &label, Role::Readout, readout, None);
        ui.add_space(10.0);
        let mut action = opened.map(Action::Open);
        // The chamber is dark in either theme, so its buttons are the dark theme's (high contrast
        // keeps its own).
        let on = if t.mode == crate::theme::Mode::HighContrast {
            *t
        } else {
            Theme::dark(crate::theme::accent())
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let busy = self.igniting.is_some();
            // Ignite is always there (dimmed when there is nothing to do) and as wide as
            // "Igniting...", so Rescan never moves.
            let label = if busy { "Igniting\u{2026}" } else { "Ignite" };
            let go = Button::new(label)
                .accent()
                .width(BUTTON_WIDTH)
                .enabled(done && !busy && !self.ignite_steps().is_empty());
            if go.show(ui, text, &on).clicked() {
                action = Some(Action::Ask(self.review()));
            }
            let again = Button::new("Rescan")
                .width(BUTTON_WIDTH)
                .enabled(done && !busy);
            if again.show(ui, text, &on).clicked() {
                self.said.clear();
                self.check(ui.ctx());
            }
        });
        // Under the buttons, in two lines kept for it: what is still read, how Ignite went (each
        // step in the line's tooltip, and in the Last ignition card), or what Ignite will do.
        ui.add_space(8.0);
        let body = text.measure(ui.ctx(), "Ag", Role::Body, quiet, None).y;
        let (line, failed) = if !done {
            // Said once already, by the score.
            (String::new(), false)
        } else if !self.said.is_empty() {
            said_summary(&self.said)
        } else {
            let steps = ignite::steps(&self.ground);
            (ignite::summary(&steps).unwrap_or_default(), false)
        };
        steady(ui, body * 2.0, |ui| {
            let color = if failed { t.caution } else { chamber.quiet };
            let shown = text.label(ui, &line, Role::Body, Ink::new(color, ground), Some(wrap));
            if done && !self.said.is_empty() {
                let all: Vec<&str> = self
                    .said
                    .iter()
                    .map(|said| match said {
                        Ok(line) | Err(line) => line.as_str(),
                    })
                    .collect();
                crate::widgets::Tooltip::new(&all.join("\n"))
                    .title("What Ignite did")
                    .show(ui, &shown, text, t);
            }
        });
        (hover, action)
    }

    /// One row per area: its health dot, name, a bar of the points it keeps, and the points.
    /// The row of the stretch pointed at on the ring is lit too. Returns the row pointed at.
    fn area_rows(
        &self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        areas: &[CategoryScore],
        chamber: crate::reactor::Chamber,
    ) -> (Option<usize>, Option<&'static str>) {
        let mut hover = None;
        let mut opened = None;
        let room = ui.available_width().min(520.0);
        let columns = if room >= AREA_COLUMN * 2.0 + AREA_GAP {
            2
        } else {
            1
        };
        let width = if columns == 2 {
            (room - AREA_GAP) / 2.0
        } else {
            room
        };
        let top = ui.cursor().min;
        let rows = areas.len().div_ceil(columns);
        // The rows' room, then each row placed in it.
        ui.allocate_exact_size(
            egui::vec2(room, rows as f32 * AREA_ROW),
            egui::Sense::hover(),
        );
        for (k, area) in areas.iter().enumerate() {
            let (column, row) = if columns == 2 { (k % 2, k / 2) } else { (0, k) };
            let rect = egui::Rect::from_min_size(
                top + egui::vec2(column as f32 * (width + AREA_GAP), row as f32 * AREA_ROW),
                egui::vec2(width, AREA_ROW),
            );
            // Each row opens the page that deals with its area.
            let page = area_page(area.category);
            // Updates is a tab of Applications, so it has no menu name of its own.
            let page_name = match page {
                "updates" => "Updates",
                _ => crate::menu::label_of(page).unwrap_or("its page"),
            };
            let response = ui.interact(
                rect,
                ui.scope_id().with(("area-row", k)),
                egui::Sense::click(),
            );
            let lit =
                response.hovered() || response.has_focus() || self.reactor.ring_hover() == Some(k);
            let ground = if lit { chamber.hover } else { chamber.ground };
            if lit {
                ui.painter().rect_filled(rect, 4.0, ground);
            }
            crate::widgets::focus_ring(ui, &response, rect, 4, t);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Link,
                    true,
                    format!(
                        "{}, {}. Opens {page_name}",
                        area.category.label(),
                        short(area)
                    ),
                )
            });
            if response.hovered() {
                hover = Some(k);
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.hovered() || response.has_focus() {
                crate::widgets::Tooltip::new(&format!(
                    "{}. In the reactor, {}. Click to open {page_name}.",
                    capital(&short(area)),
                    meaning(area.category)
                ))
                .title(area.category.label())
                .show(ui, &response, text, t);
            }
            if response.clicked() {
                opened = Some(page);
            }
            let y = rect.center().y;
            let measured = color(area);
            let dot = measured.unwrap_or(chamber.track);
            ui.painter()
                .circle_filled(egui::pos2(rect.left() + 10.0, y), 4.0, dot);
            let ink = Ink::new(chamber.text, ground);
            let soft = Ink::new(chamber.quiet, ground);
            let name = area.category.label();
            let size = text.measure(ui.ctx(), name, Role::Body, ink, None);
            text.paint(
                ui,
                egui::pos2(rect.left() + 24.0, y - size.y / 2.0),
                name,
                Role::Body,
                ink,
                None,
            );
            let kept = self.reactor.shown(k);
            let points = match measured {
                Some(_) => format!("{} / {AREA_POINTS}", kept.round()),
                None => "\u{2026}".to_string(),
            };
            let size = text.measure(ui.ctx(), &points, Role::Body, soft, None);
            text.paint(
                ui,
                egui::pos2(rect.right() - 8.0 - size.x, y - size.y / 2.0),
                &points,
                Role::Body,
                soft,
                None,
            );
        }
        (hover, opened)
    }
}

/// Draws `add` in a slot at least `height` tall, so what follows stays put while its words
/// change; only words that no longer fit (a very narrow window) make it taller.
fn steady(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui)) {
    let top = ui.cursor().top();
    add(ui);
    let used = ui.cursor().top() - top;
    if used < height {
        ui.add_space(height - used);
    }
}

/// How Ignite went, in one line for the panel's slot, and whether a step failed: every step
/// done, or how many were and the first that was not.
fn said_summary(said: &[Result<String, String>]) -> (String, bool) {
    let failed: Vec<&String> = said.iter().filter_map(|s| s.as_ref().err()).collect();
    let done = said.len() - failed.len();
    let steps = fusionpc_core::describe::plural(said.len(), "step", "steps");
    match failed.first() {
        None => (
            format!("Ignite did all {steps}; the Last ignition card says what changed."),
            false,
        ),
        Some(first) => {
            let first = first.lines().next().unwrap_or_default();
            (format!("Ignite did {done} of {steps}. {first}"), true)
        }
    }
}

/// The steps of the last Ignite run that failed, as they said it.
fn ignite_failures(said: &[Result<String, String>]) -> Vec<Result<String, String>> {
    said.iter().filter(|s| s.is_err()).cloned().collect()
}

/// An area's line in the reactor panel: its height, the least width of a column, and the gap
/// between the two columns.
const AREA_ROW: f32 = 28.0;
const AREA_COLUMN: f32 = 170.0;
const AREA_GAP: f32 = 24.0;

/// The width of the score panel's buttons: room for "Igniting..." and "Rescan".
const BUTTON_WIDTH: f32 = 120.0;

/// What the (i) beside the panel's name says.
const TOKAMAK: &str = "A tokamak is a fusion reactor: it holds plasma, a gas hotter than the Sun, in a ring of magnetic fields. FusionPC shows your PC's health the same way: each area is a stretch of the ring, and the healthier it is, the hotter and steadier that stretch burns.";

/// The readout's two lines: how the plasma stands, and how many fields want tuning; or what is
/// going on while the PC is read or Ignite runs.
/// The only place that says the PC is being read or Ignite runs; `waiting` names the areas
/// still being read.
fn readout(
    done: bool,
    igniting: bool,
    total: Option<u32>,
    left: usize,
    waiting: &[&str],
) -> (String, String) {
    if igniting {
        return ("IGNITION".into(), "COILS AT FULL FIELD".into());
    }
    let Some(total) = total.filter(|_| done) else {
        let still = if waiting.is_empty() {
            String::new()
        } else {
            format!("WAITING ON {}", waiting.join(", ").to_uppercase())
        };
        return ("SCANNING THE CORE\u{2026}".into(), still);
    };
    let state = match total {
        90.. => "FULL BURN",
        70..=89 => "PLASMA STABLE",
        _ => "PLASMA UNSTABLE",
    };
    let measure = match left {
        0 => "ALL FIELDS TUNED".to_string(),
        1 => "1 FIELD NEEDS TUNING".to_string(),
        n => format!("{n} FIELDS NEED TUNING"),
    };
    (state.into(), measure)
}

/// The message's readout label, and its colour when it is not the plain one: reading, igniting,
/// how the last ignition went, or how long the last scan took.
fn message_label(page: &Overview, total: Option<u32>) -> (String, Option<Color32>) {
    use crate::theme::reactor::{BAD, GOOD, RUNNING};
    // Reading and igniting are said once, by the score.
    if page.igniting.is_some() {
        return (String::new(), Some(RUNNING));
    }
    if !page.said.is_empty() {
        if page.said.iter().all(Result::is_err) {
            return ("IGNITION FAILED".into(), Some(BAD));
        }
        // Once the check after it is done, what the burn gained.
        let gained = match (page.took, page.before_ignite, total) {
            (Some(_), Some(before), Some(now)) => gain_words(before, now),
            _ => None,
        };
        let label = match gained {
            Some(words) => format!("BURN COMPLETE \u{b7} {words}"),
            None => "BURN COMPLETE".to_string(),
        };
        return (label, Some(GOOD));
    }
    match page.took {
        Some(_) => (
            page.week
                .as_ref()
                .map(|week| week.to_uppercase())
                .unwrap_or_default(),
            None,
        ),
        None => (String::new(), Some(RUNNING)),
    }
}

/// How many points a burn gained, in readout words; `None` when the score did not move.
fn gain_words(before: u32, now: u32) -> Option<String> {
    match i64::from(now) - i64::from(before) {
        0 => None,
        1 => Some("+1 POINT".to_string()),
        n if n > 0 => Some(format!("+{n} POINTS")),
        -1 => Some("-1 POINT".to_string()),
        n => Some(format!("{n} POINTS")),
    }
}

/// `line` with its first letter a capital.
fn capital(line: &str) -> String {
    let mut chars = line.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// What an area stands for in the reactor, for its tooltip.
fn area_page(category: Category) -> &'static str {
    match category {
        Category::Speed => "startup",
        Category::Space => "cleanup",
        Category::Security => "security",
        Category::Privacy => "optimizations",
        Category::UpToDate => "updates",
    }
}

fn meaning(category: Category) -> &'static str {
    match category {
        Category::Speed => "how fast the core heats up: start time and startup apps",
        Category::Space => "the fuel reserve: free space on the system drive",
        Category::Security => "the shielding: Windows Security's protections",
        Category::Privacy => "containment: what Windows shares about you",
        Category::UpToDate => "the coils' service: Windows and app updates",
    }
}

/// The piece's colour by how many points the area loses; `None` while it is measured.
fn color(area: &CategoryScore) -> Option<Color32> {
    match area.status {
        Status::Unknown => None,
        _ => Some(level(-area.points)),
    }
}

/// The colour of `lost` points: green for none, then minor, worth a look, needs action.
fn level(lost: i32) -> Color32 {
    match lost {
        ..=0 => AREA_FINE,
        lost if lost >= NEEDS_ACTION => AREA_NEEDS_ACTION,
        5.. => AREA_LOOK,
        _ => AREA_MINOR,
    }
}

/// The readings beside the reactor keep at least this much room.
const CONSOLE_MIN: f32 = 250.0;

/// How the reactor panel is laid out in `room` points: whether the readings sit beside the
/// reactor, and how wide the reactor is. Beside it while the readings keep [`CONSOLE_MIN`],
/// the reactor growing smoothly with the window; under it when narrower, the reactor kept
/// small so the readings stay near the top.
/// The widest the reactor grows beside the readings, so the panel stays short.
const REACTOR_MOST: f32 = 380.0;

pub(crate) fn reactor_layout(room: f32) -> (bool, f32) {
    let gap = 32.0;
    let beside = (room - CONSOLE_MIN - gap)
        .min(room * 0.45)
        .min(REACTOR_MOST);
    if beside >= 150.0 {
        (true, beside)
    } else {
        (false, room.clamp(0.0, 280.0))
    }
}

/// A few words for the tooltip of an area of the reactor.
fn short(area: &CategoryScore) -> String {
    match area.status {
        Status::Unknown => "still checking".into(),
        Status::Good => "nothing takes points off".into(),
        Status::Attention => format!("loses {}", lost(-area.points)),
    }
}

fn lost(n: i32) -> String {
    if n == 1 {
        "1 point".into()
    } else {
        format!("{n} points")
    }
}

/// How much the last card of each column grows so two columns of these heights end level:
/// `(left, right)`, `None` for the one that is already the taller.
fn even_up(left: f32, right: f32) -> (Option<f32>, Option<f32>) {
    let gap = right - left;
    if gap > 0.5 {
        (Some(gap), None)
    } else if gap < -0.5 {
        (None, Some(-gap))
    } else {
        (None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shorter_column_grows_by_the_difference() {
        assert_eq!(even_up(520.0, 420.0), (None, Some(100.0)));
        assert_eq!(even_up(300.0, 420.0), (Some(120.0), None));
        assert_eq!(even_up(420.0, 420.2), (None, None));
    }

    #[test]
    fn each_area_opens_a_page_in_the_menu() {
        for area in Category::ALL {
            let page = area_page(area);
            assert_ne!(
                crate::menu::chosen_static(page),
                "home",
                "{} opens nowhere",
                area.label()
            );
            assert!(
                page == "updates" || crate::menu::label_of(page).is_some(),
                "{} has no name to say",
                area.label()
            );
        }
    }

    #[test]
    fn ignite_results_fit_one_line_and_say_the_first_failure() {
        let all_good = [
            Ok("Removed 1 GB.".to_string()),
            Ok("Teams stopped.".to_string()),
        ];
        assert_eq!(
            said_summary(&all_good),
            (
                "Ignite did all 2 steps; the Last ignition card says what changed.".to_string(),
                false
            )
        );
        let one_bad = [
            Ok("Removed 1 GB.".to_string()),
            Err("The power plan could not be changed: busy".to_string()),
            Ok("Teams stopped.".to_string()),
        ];
        assert_eq!(
            said_summary(&one_bad),
            (
                "Ignite did 2 of 3 steps. The power plan could not be changed: busy".to_string(),
                true
            )
        );
        // Under the button only the first line of an update failure; all of it below.
        let updates = [
            Ok("Removed 1 GB.".to_string()),
            Err("No program could be updated.\nRust could not be updated: busy".to_string()),
        ];
        assert_eq!(
            said_summary(&updates),
            (
                "Ignite did 1 of 2 steps. No program could be updated.".to_string(),
                true
            )
        );
        assert_eq!(ignite_failures(&updates), vec![updates[1].clone()]);
        assert!(ignite_failures(&all_good).is_empty());
    }

    #[test]
    fn the_reactor_grows_smoothly_and_its_readings_keep_their_room() {
        let mut last = 0.0;
        for room in (200..=1400).step_by(10) {
            let room = room as f32;
            let (beside, width) = reactor_layout(room);
            assert!(width <= room && width <= REACTOR_MOST, "{room}");
            if beside {
                assert!(room - width - 32.0 >= CONSOLE_MIN - 0.01, "{room}");
                // Wider never makes it smaller while beside.
                assert!(width >= last - 0.01, "{room}");
                last = width;
            } else {
                assert!(width <= 280.0, "stacked stays small at {room}");
            }
        }
        // A usual window keeps them side by side.
        assert!(reactor_layout(600.0).0);
        assert!(!reactor_layout(400.0).0);
    }

    #[test]
    fn what_ignite_acts_on_still_arrives_after_the_score_is_complete() {
        use fusionpc_core::disk::DiskUsage;
        use fusionpc_core::hardware::Media;
        let mut page = quiet_page();
        // Only Up to date is still to come; Power and Drive come later on the same channel.
        page.waiting = [0, 0, 0, 0, 1];
        page.context_left = context_readings(false);
        let (send, receive) = channel();
        page.arrived = Some(receive);
        send.send(Arrived::Reading(Reading::UpToDate(vec![])))
            .unwrap();
        page.take_in();
        assert!(page.took.is_some(), "the score is complete");
        assert!(page.arrived.is_some(), "the drive is still to come");
        let drive = ignite::SystemDrive {
            letter: "C:".into(),
            media: Some(Media::Ssd),
            usage: DiskUsage::new(100, 10),
            hiberfil: Some(8),
        };
        send.send(Arrived::Drive(Some(drive.clone()))).unwrap();
        send.send(Arrived::Power(Vec::new(), None)).unwrap();
        page.take_in();
        assert_eq!(page.ground.drive, Some(drive));
        assert!(page.arrived.is_none(), "everything is in");
    }

    #[test]
    fn a_record_that_cannot_be_kept_is_said_as_a_failure() {
        let mut page = quiet_page();
        // A folder where the file should be: the save fails.
        let path =
            std::env::temp_dir().join(format!("fusionpc-unsaved-record-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        page.last_path = Some(path.clone());
        page.running = Some(Record {
            at: 1,
            before: lastignition::Measure {
                score: None,
                free: None,
                startup_on: None,
            },
            after: None,
            start_before: None,
            start_after: None,
            done: Vec::new(),
            put_back: None,
            restored: Vec::new(),
        });
        let (send, receive) = channel();
        send.send(Arrived::Step(Ok("done".into()), None)).unwrap();
        send.send(Arrived::IgnitionDone).unwrap();
        page.igniting = Some(receive);
        assert!(page.take_in_steps());
        let failed = ignite_failures(&page.said);
        assert_eq!(failed.len(), 1, "{:?}", page.said);
        assert!(failed.iter().any(|f| {
            f.as_ref()
                .err()
                .is_some_and(|e| e.contains("Put back cannot undo it"))
        }));
    }

    #[test]
    fn put_back_acts_on_the_kept_record_not_the_page_s_copy() {
        let mut page = quiet_page();
        let path =
            std::env::temp_dir().join(format!("fusionpc-stale-record-{}.json", std::process::id()));
        let record = Record {
            at: 1,
            before: lastignition::Measure {
                score: None,
                free: None,
                startup_on: None,
            },
            after: None,
            start_before: None,
            start_after: None,
            done: vec![lastignition::Done::Hibernation { bytes: 1 }],
            put_back: None,
            restored: Vec::new(),
        };
        page.last = Some(record.clone());
        page.last_path = Some(path.clone());
        // The command line put it back after the page read it.
        let kept = Record {
            put_back: Some(2),
            restored: record.done.clone(),
            ..record.clone()
        };
        lastignition::save(&path, &kept).unwrap();
        assert_eq!(page.current_last(), None, "the page's copy is stale");
        assert_eq!(page.last, Some(kept.clone()), "the page takes the kept one");
        assert_eq!(ignite_failures(&page.put_back_said).len(), 1);
        // Now they agree, so the kept record is the one acted on.
        assert_eq!(page.current_last(), Some(kept));
    }

    #[test]
    fn a_put_back_that_cannot_be_saved_is_said_and_saved_before_the_next() {
        let mut page = quiet_page();
        let base =
            std::env::temp_dir().join(format!("fusionpc-unsaved-put-back-{}", std::process::id()));
        // A folder where the file should be: the save fails.
        let blocked = base.join("blocked");
        std::fs::create_dir_all(&blocked).unwrap();
        page.last_path = Some(blocked);
        let done = Record {
            at: 1,
            before: lastignition::Measure {
                score: None,
                free: None,
                startup_on: None,
            },
            after: None,
            start_before: None,
            start_after: None,
            done: vec![lastignition::Done::Hibernation { bytes: 1 }],
            put_back: Some(2),
            restored: vec![lastignition::Done::Hibernation { bytes: 1 }],
        };
        page.took_put_back(done.clone(), vec![Ok("on again".into())]);
        assert!(page.unsaved_put_back);
        assert!(page.put_back_said.iter().any(|s| {
            s.as_ref()
                .err()
                .is_some_and(|e| e.contains("could not be saved"))
        }));
        // Still blocked: nothing is put back from the older kept copy.
        assert_eq!(page.current_last(), None);
        assert!(page.unsaved_put_back);
        // Once it can be saved, the page's copy goes first, and is the one acted on.
        let path = base.join("last-ignition.json");
        page.last_path = Some(path.clone());
        assert_eq!(page.current_last(), Some(done.clone()));
        assert!(!page.unsaved_put_back);
        assert_eq!(lastignition::load(&path), Some(done));
    }

    #[test]
    fn the_channel_closes_when_every_reader_is_gone() {
        let mut page = quiet_page();
        page.waiting = [0; 5];
        page.took = Some(std::time::Duration::from_secs(1));
        page.context_left = context_readings(true);
        let (send, receive) = channel::<Arrived>();
        page.arrived = Some(receive);
        page.take_in();
        assert!(page.arrived.is_some(), "Services may still come");
        drop(send);
        page.take_in();
        assert!(page.arrived.is_none(), "no reader is left to send it");
    }

    #[test]
    fn every_reading_belongs_to_one_area_and_the_counts_match() {
        let all = [
            Reading::Memory(0.0),
            Reading::Disk(0.0),
            Reading::SlowStartup(None),
            Reading::ProtectionsOff(None),
            Reading::Sharing {
                left_on: 0,
                updates_stopped: None,
            },
            Reading::BroadExtensions(0),
            Reading::UpToDate(vec![]),
            Reading::Junk(None),
        ];
        assert_eq!(all.len(), readings::all(false).len(), "one of each");
        // The Overview takes Up to date from its Health check instead.
        assert_eq!(readings::all_but_up_to_date(false).len(), all.len() - 1);
        for (i, category) in Category::ALL.iter().enumerate() {
            let n = all.iter().filter(|r| area_of(r) == *category).count();
            assert_eq!(Some(&n), WAITS.get(i), "{category:?}");
        }
    }

    fn area(points: i32, status: Status) -> CategoryScore {
        CategoryScore {
            category: Category::Space,
            points,
            status,
            parts: vec![],
        }
    }

    /// A page with nothing read and nothing kept on disk.
    fn quiet_page() -> Overview {
        Overview {
            inputs: blank(),
            waiting: WAITS,
            context_left: 0,
            arrived: None,
            started: Instant::now(),
            took: None,
            history: fusionpc_core::scorehistory::History::default(),
            week: None,
            ground: Ground::default(),
            offered: Vec::new(),
            igniting: None,
            said: Vec::new(),
            before_ignite: None,
            last: None,
            last_path: None,
            running: None,
            after_pending: false,
            putting_back: None,
            put_back_said: Vec::new(),
            unsaved_put_back: false,
            health: crate::checkup::Health::default(),
            health_into_view: false,
            errands_offered: Vec::new(),
            errands_page: "security",
            errands_running: None,
            errand_now: None,
            errand_said: Vec::new(),
            reactor: crate::reactor::Reactor::default(),
            care: fusionpc_core::attention::Readings::default(),
            care_arriving: None,
            facts: Facts::default(),
            facts_arriving: None,
            measured: None,
            measured_arriving: None,
            programs: None,
            programs_arriving: None,
            programs_since: None,
        }
    }

    #[test]
    fn the_last_ignition_notes_the_check_after_it_and_the_next_start() {
        use fusionpc_core::boot::{Boot, BootReport, BootState};
        let mut page = quiet_page();
        let boots = |when: &str, seconds| {
            BootState::Ready(BootReport {
                boots: vec![Boot {
                    when: when.into(),
                    seconds,
                }],
                slow: Vec::new(),
            })
        };
        page.facts = Facts {
            disk: Some((100, 40)),
            boot: boots("monday", 50),
            startup_on: Some(9),
            ..Facts::default()
        };
        page.took = Some(std::time::Duration::from_secs(1));
        // What Ignite notes as it starts, then a step that went well.
        page.ignite(&egui::Context::default(), &[]);
        assert!(page.running.is_none(), "nothing picked, nothing run");
        page.running = Some(Record {
            at: 1,
            before: lastignition::Measure {
                score: Some(70),
                free: Some(40),
                startup_on: Some(9),
            },
            after: None,
            start_before: Some(lastignition::Start {
                when: "monday".into(),
                seconds: 50,
            }),
            start_after: None,
            done: Vec::new(),
            put_back: None,
            restored: Vec::new(),
        });
        let (send, receive) = channel();
        let did = lastignition::Done::Cleaned { bytes: 5 };
        send.send(Arrived::Step(Ok("done".into()), Some(did.clone())))
            .unwrap();
        send.send(Arrived::Step(Err("no".into()), None)).unwrap();
        send.send(Arrived::IgnitionDone).unwrap();
        page.igniting = Some(receive);
        assert!(page.take_in_steps(), "the run is over");
        assert_eq!(page.last.as_ref().map(|r| r.done.clone()), Some(vec![did]));
        assert!(page.after_pending);
        // The check after it is not complete while the facts are still coming.
        let (_keep, waiting) = channel();
        page.facts_arriving = Some(waiting);
        page.note_after(Some(80));
        assert!(page.last.as_ref().is_some_and(|r| r.after.is_none()));
        page.facts_arriving = None;
        page.facts.disk = Some((100, 45));
        page.facts.startup_on = Some(8);
        page.note_after(Some(80));
        let after = page.last.as_ref().and_then(|r| r.after.clone());
        assert_eq!(
            after,
            Some(lastignition::Measure {
                score: Some(80),
                free: Some(45),
                startup_on: Some(8),
            })
        );
        // A later check does not move "after"; the next start is noted once Windows has one.
        page.note_after(Some(90));
        assert_eq!(
            page.last.as_ref().and_then(|r| r.after.as_ref()?.score),
            Some(80)
        );
        assert_eq!(page.last.as_ref().and_then(|r| r.start_after), None);
        page.facts.boot = boots("tuesday", 33);
        page.note_after(Some(90));
        assert_eq!(page.last.as_ref().and_then(|r| r.start_after), Some(33));
        let question = page.put_back_question().unwrap();
        assert!(question.final_step);
        assert_eq!(question.notes, ["The junk it removed is gone for good."]);
    }

    #[test]
    fn an_answer_asked_before_the_overview_s_own_reading_is_left_out() {
        let update = |id: &str| fusionpc_core::updater::Update {
            name: id.into(),
            id: id.into(),
            version: "1".into(),
            available: "2".into(),
            source: "winget".into(),
        };
        let older = Instant::now();
        let mut page = quiet_page();
        // Rescan asked after the Updates tab did, and Rescan's answer came first.
        page.programs = Some(Ok(vec![update("Git.Git")]));
        page.programs_since = Some(Instant::now());
        page.take_updates(Ok(vec![update("Microsoft.WSL"), update("Git.Git")]), older);
        assert_eq!(
            page.programs,
            Some(Ok(vec![update("Git.Git")])),
            "WSL stays out"
        );
        // Rescan still reading: its answer is still waited for.
        let (_send, receive) = channel();
        page.programs = None;
        page.programs_arriving = Some(receive);
        page.take_updates(Ok(Vec::new()), older);
        assert!(
            page.programs_arriving.is_some(),
            "the newer reading is kept"
        );
        assert_eq!(page.programs, None);
    }

    #[test]
    fn ignite_offers_only_the_updates_winget_offers_now() {
        let update = |id: &str| fusionpc_core::updater::Update {
            name: id.into(),
            id: id.into(),
            version: "1".into(),
            available: "2".into(),
            source: "winget".into(),
        };
        let mut page = quiet_page();
        page.programs = Some(Ok(vec![update("Microsoft.WSL"), update("Git.Git")]));
        let (_send, receive) = channel();
        page.programs_arriving = Some(receive);
        page.take_updates(Ok(vec![update("Git.Git")]), Instant::now());
        let offered: Vec<_> = page
            .ignite_steps()
            .into_iter()
            .filter_map(|fix| match fix {
                ignite::Fix::Updates(list) => Some(list),
                _ => None,
            })
            .collect();
        assert_eq!(offered, [vec![update("Git.Git")]]);
        assert!(
            page.programs_arriving.is_none(),
            "an older reading is not waited for"
        );
        page.take_updates(Ok(Vec::new()), Instant::now());
        assert!(
            !page
                .ignite_steps()
                .iter()
                .any(|fix| matches!(fix, ignite::Fix::Updates(_)))
        );
    }

    #[test]
    fn updates_are_offered_in_place_and_their_news_is_taken_in() {
        let mut page = quiet_page();
        // Before WinGet answers, and for other pages, the page opens as before.
        assert!(matches!(
            page.in_place(Action::Open("updates")),
            Action::Open("updates")
        ));
        page.programs = Some(Ok(vec![fusionpc_core::updater::Update {
            name: "Git".into(),
            id: "Git.Git".into(),
            version: "2.40".into(),
            available: "2.41".into(),
            source: "winget".into(),
        }]));
        assert!(matches!(
            page.in_place(Action::Open("startup")),
            Action::Open("startup")
        ));
        let Action::AskErrands(question) = page.in_place(Action::Open("updates")) else {
            panic!("the updates open in place");
        };
        assert_eq!(
            question.choices,
            [("Update Git from 2.40 to 2.41".to_string(), true)]
        );
        assert_eq!(question.also.as_deref(), Some("Open Updates"));
        assert_eq!(page.errands_page(), "updates");
        // Nothing selected, nothing runs.
        page.run_errands(&egui::Context::default(), &[false]);
        assert!(page.errands_running.is_none());
        // What the jobs say arrives in order; while they run the page opens instead.
        let (send, receive) = channel();
        page.errands_running = Some(receive);
        assert!(matches!(
            page.in_place(Action::Open("updates")),
            Action::Open("updates")
        ));
        send.send(ErrandNews::Started("Updating Git\u{2026}".into()))
            .unwrap();
        assert!(!page.take_in_errand_news());
        assert_eq!(page.errand_now.as_deref(), Some("Updating Git\u{2026}"));
        send.send(ErrandNews::Done(Err(
            "Git could not be updated: busy".into()
        )))
        .unwrap();
        send.send(ErrandNews::Finished).unwrap();
        assert!(page.take_in_errand_news(), "all done");
        assert_eq!(page.errand_said.len(), 1);
        assert!(page.errand_now.is_none() && page.errands_running.is_none());
    }

    #[test]
    fn the_review_offers_a_box_per_step_and_says_how_to_put_things_back() {
        let mut page = Overview {
            ground: Ground {
                slow: vec![readings::SlowApp {
                    entry: fusionpc_core::startup::StartupEntry {
                        name: "Sync".into(),
                        command: "sync.exe".into(),
                        source: fusionpc_core::startup::Source::UserRegistry,
                        enabled: true,
                    },
                    seconds: 6,
                }],
                ..Ground::default()
            },
            ..quiet_page()
        };
        let q = page.review();
        assert_eq!(q.choices.len(), 1);
        assert!(
            q.choices[0].0.contains("Sync") && q.choices[0].1,
            "{:?}",
            q.choices
        );
        assert!(
            q.notes.iter().any(|n| n.contains("Startup apps")),
            "{:?}",
            q.notes
        );
        assert_eq!(page.offered.len(), 1, "what the answer's boxes stand for");
        assert!(q.ready());
    }

    #[test]
    fn an_area_is_coloured_by_the_points_it_loses() {
        assert_eq!(color(&area(0, Status::Unknown)), None);
        assert_eq!(color(&area(0, Status::Good)), Some(AREA_FINE));
        assert_eq!(color(&area(-3, Status::Attention)), Some(AREA_MINOR));
        assert_eq!(color(&area(-5, Status::Attention)), Some(AREA_LOOK));
        assert_eq!(
            color(&area(-10, Status::Attention)),
            Some(AREA_NEEDS_ACTION)
        );
    }

    #[test]
    fn the_readout_follows_the_score_and_counts_the_fields() {
        assert_eq!(
            readout(false, false, None, 0, &[]).0,
            "SCANNING THE CORE\u{2026}"
        );
        assert_eq!(readout(true, true, Some(80), 2, &[]).0, "IGNITION");
        assert_eq!(
            readout(false, false, None, 0, &["Space", "Up to date"]),
            (
                "SCANNING THE CORE\u{2026}".to_string(),
                "WAITING ON SPACE, UP TO DATE".to_string()
            )
        );
        assert_eq!(
            readout(true, false, Some(95), 0, &[]),
            ("FULL BURN".to_string(), "ALL FIELDS TUNED".to_string())
        );
        assert_eq!(
            readout(true, false, Some(71), 1, &[]),
            (
                "PLASMA STABLE".to_string(),
                "1 FIELD NEEDS TUNING".to_string()
            )
        );
        assert_eq!(readout(true, false, Some(55), 4, &[]).0, "PLASMA UNSTABLE");
        assert_eq!(
            readout(true, false, Some(55), 4, &[]).1,
            "4 FIELDS NEED TUNING"
        );
    }

    #[test]
    fn a_burn_says_the_points_it_gained() {
        assert_eq!(gain_words(71, 77), Some("+6 POINTS".to_string()));
        assert_eq!(gain_words(71, 72), Some("+1 POINT".to_string()));
        assert_eq!(gain_words(71, 71), None);
        assert_eq!(gain_words(71, 69), Some("-2 POINTS".to_string()));
    }
}
