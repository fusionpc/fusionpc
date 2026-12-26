//! The Overview: the health score and its five areas, filled in live. Every reading
//! (`fusionpc_core::readings`) runs on its own thread when the app starts, and each area takes its
//! colour the moment its last reading arrives, so the page is never blank while the slow ones
//! (the junk scan, the Health check) finish. On top the reactor with the score, what it means in a
//! sentence, and Ignite; under it the five areas (`areas`), each with its reading and its points; then
//! what is recommended (`recommended`), this PC's drive and starts, and two cards that are one line
//! until opened: the Health check (`checkup`: the full report's other findings, what is fine, this PC
//! and Save report) and the last ignition. Each fact shows in one place.
//!
//! Ignite does the safe steps in one go (`fusionpc_core::ignite`): the selected junk, the startup
//! apps Windows says slow the start, a faster power plan. The person sees the list first, a box
//! per step, and after it ran, what each step did; then the PC is checked again. What it did and
//! the PC before and after it are kept (`fusionpc_core::lastignition`) for the "Last ignition" card,
//! whose Put back undoes what can be undone.
//!
//! Security and Up to date are handled in place (`fusionpc_core::errands`): the Security and Up to
//! date cards and their recommendations open a dialog over the page with a box per job (a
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
    /// The Last ignition card is open.
    last_open: bool,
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
    /// Whether automatic care is set up and the days since the last clean, for Recommended.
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
            last_open: false,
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
                self.last_open = true;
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

        // The score and what it means, on the reactor's chamber: the reactor, and beside it the
        // figure, the headline and the buttons.
        let chamber = crate::reactor::chamber();
        let frame = egui::Frame::new()
            .fill(chamber.ground)
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::same(24));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let room = ui.available_width();
            let (wide, width) = reactor_layout(room);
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
                        action = self.console(ui, text, t, &areas, total, chamber);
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
                action = self.console(ui, text, t, &areas, total, chamber);
            }
        });

        // The full report's findings, each score part pointing at its own.
        let findings = self
            .health
            .report()
            .map(|report| report.findings.clone())
            .unwrap_or_default();

        // The five areas: each its reading and its points, opening its page.
        ui.add_space(8.0);
        let cards: Vec<crate::areas::Card<'_>> = areas
            .iter()
            .enumerate()
            .map(|(k, area)| crate::areas::Card {
                glyph: area_glyph(area.category),
                title: area.category.label(),
                reading: self.reading_of(area),
                kept: color(area).map(|color| (self.reactor.shown(k), color)),
                explained: format!(
                    "{}. In the reactor, {}.",
                    capital(&short(area)),
                    meaning(area.category)
                ),
            })
            .collect();
        let lit = self.reactor.ring_hover();
        let told = crate::areas::show(ui, text, t, &cards, AREA_POINTS, lit);
        self.reactor.set_hover(told.hovered);
        match told.pressed.and_then(|k| areas.get(k)).map(|a| a.category) {
            Some(Category::UpToDate) => {
                let waiting = match &self.programs {
                    Some(Ok(list)) => list.len(),
                    _ => 0,
                };
                match fusionpc_core::checkup::first_update(&findings, waiting) {
                    fusionpc_core::checkup::UpdateGo::Page("home") => self.health_into_view = true,
                    fusionpc_core::checkup::UpdateGo::Page(page) => {
                        action = Some(Action::Open(page));
                    }
                    fusionpc_core::checkup::UpdateGo::Finding(index) => {
                        action = self.go_to_finding(&findings, index);
                    }
                }
            }
            Some(category) => action = Some(Action::Open(area_page(category))),
            None => {}
        }

        // Recommended: what costs points, the most first; then what is worth a look.
        ui.add_space(20.0);
        let mut looks = fusionpc_core::attention::looks(&self.care);
        // Once everything is read, so this row is not pushed down by those still arriving.
        if let Some(Ok(list)) = self.programs.as_ref().filter(|_| done) {
            looks.extend(fusionpc_core::attention::app_updates(list));
        }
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

        // This PC: what fills its drive, and how it starts; side by side, one above the other when
        // narrow.
        ui.add_space(20.0);
        crate::widgets::section::heading(ui, text, t, "This PC", "");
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
        let drive = |ui: &mut Ui, text: &mut Text| {
            crate::drivecard::show(ui, text, t, self.facts.disk, self.measured, found_junk)
                .then_some(Action::Open("space"))
        };
        let ctx = ui.ctx().clone();
        let natural = |title| crate::widgets::section::natural_height(&ctx, title);
        let stretch = |title, height| crate::widgets::section::stretch(&ctx, title, height);
        if ui.available_width() < 760.0 {
            stretch(crate::drivecard::TITLE, None);
            stretch("Startup", None);
            let pressed = drive(ui, text);
            ui.add_space(12.0);
            action = startup(ui, text).or(pressed).or(action);
        } else {
            let half = (ui.available_width() - 12.0) / 2.0;
            // The shorter card stretches so both end level (from the heights of the last frame).
            if let (Some(drive), Some(start)) =
                (natural(crate::drivecard::TITLE), natural("Startup"))
            {
                let (drive_to, start_to) = even_up(drive, start);
                let a = stretch(crate::drivecard::TITLE, drive_to.map(|extra| drive + extra));
                let b = stretch("Startup", start_to.map(|extra| start + extra));
                if a || b {
                    ctx.request_repaint();
                }
            }
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let pressed = ui
                    .vertical(|ui| {
                        ui.set_width(half);
                        drive(ui, text)
                    })
                    .inner;
                let started = ui
                    .vertical(|ui| {
                        ui.set_width(half);
                        startup(ui, text)
                    })
                    .inner;
                if let Some(go) = started.or(pressed) {
                    action = Some(go);
                }
            });
        }
        // The Health check: what Recommended does not show, what is fine, this PC.
        ui.add_space(12.0);
        let shown: Vec<String> = recommendations.iter().map(|r| r.reading.clone()).collect();
        let into_view = std::mem::take(&mut self.health_into_view);
        // Security and Updates ask first when there are jobs to offer; their links say so.
        let asks: Vec<&str> = ["security", "updates"]
            .into_iter()
            .filter(|page| !self.errands_for(page).is_empty())
            .collect();
        if let Some(page) = self.health.show(ui, text, t, &shown, &asks, into_view) {
            action = Some(Action::Open(page));
        }
        // What the last ignition did, before and after, and Put back.
        if let Some(record) = &self.last {
            ui.add_space(4.0);
            let shown = crate::ignitioncard::Shown {
                record,
                busy: self.putting_back.is_some() || self.igniting.is_some(),
                said: &self.put_back_said,
                now: now(),
                offset: fusionpc_win::utc_offset_seconds(),
            };
            if crate::ignitioncard::show(ui, text, t, &shown, &mut self.last_open)
                && let Some(question) = self.put_back_question()
            {
                action = Some(Action::AskPutBack(question));
            }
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

    /// An area's reading in a few words: what costs it the most, else the figure it is about.
    fn reading_of(&self, area: &CategoryScore) -> String {
        let gib = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
        if area.status == Status::Unknown {
            return "Checking\u{2026}".to_string();
        }
        let worst = area
            .parts
            .iter()
            .filter(|part| part.points < 0)
            .min_by_key(|part| part.points)
            .map(|part| part.label.clone());
        let figure = match area.category {
            // The free space says it, full or not.
            Category::Space => {
                return match self.facts.disk {
                    Some((total, free)) => {
                        format!("{:.0} GB free of {:.0} GB", gib(free), gib(total))
                    }
                    None => worst.unwrap_or_else(|| "Reading the drive\u{2026}".to_string()),
                };
            }
            Category::Security => {
                let tally = self
                    .facts
                    .security
                    .as_ref()
                    .and_then(fusionpc_core::security::tally);
                return match tally {
                    Some(t) => format!("{} of {} protections on", t.on, t.known),
                    None => worst.unwrap_or_else(|| "Every protection checked is on".to_string()),
                };
            }
            Category::Speed => {
                let last = match &self.facts.boot {
                    fusionpc_core::boot::BootState::Ready(report) => report.latest(),
                    _ => None,
                };
                match (last, self.facts.startup_on) {
                    (Some(last), _) => format!("The last start took {} s", last.seconds),
                    (None, Some(on)) => format!(
                        "{} with Windows",
                        fusionpc_core::describe::plural(on, "app starts", "apps start")
                    ),
                    (None, None) => "Nothing slows it down".to_string(),
                }
            }
            Category::Privacy => "Windows shares only what it needs".to_string(),
            Category::UpToDate => match &self.programs {
                Some(Ok(list)) if !list.is_empty() => format!(
                    "{} a newer version",
                    fusionpc_core::describe::plural(list.len(), "app has", "apps have")
                ),
                _ => "Windows and drivers are current".to_string(),
            },
        };
        worst.unwrap_or(figure)
    }

    /// Beside the reactor: the score, what it means in a sentence, how it moved, the buttons, and
    /// what Ignite will do. Returns what to do.
    fn console(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        areas: &[CategoryScore],
        total: Option<u32>,
        chamber: crate::reactor::Chamber,
    ) -> Option<Action> {
        let done = self.took.is_some();
        let ground = chamber.ground;
        let ink = Ink::new(chamber.text, ground);
        let quiet = Ink::new(chamber.quiet, ground);
        let wrap = ui.available_width();
        ui.spacing_mut().item_spacing.y = 0.0;
        // Each part keeps the room its usual text needs, so the panel and its buttons stay put
        // while the words change; only text that no longer fits (a narrow window, a long report)
        // makes it taller.
        let figure = text.measure(ui.ctx(), "0", Role::Hero, ink, None).y;
        let (slot, response) =
            ui.allocate_exact_size(egui::vec2(wrap, figure), egui::Sense::hover());
        let of = "of 100";
        let score = match total {
            Some(_) => format!("{}", self.reactor.total().round().max(0.0)),
            None => "\u{2026}".to_string(),
        };
        let size = text.paint(ui, slot.min, &score, Role::Hero, ink, None);
        if total.is_some() {
            // On the figure's own baseline, near enough for two sizes of one family.
            let small = text.measure(ui.ctx(), of, Role::Body, quiet, None);
            let at = egui::pos2(
                slot.min.x + size.x + 4.0,
                slot.min.y + figure * 0.79 - small.y * 0.77,
            );
            text.paint(ui, at, of, Role::Body, quiet, None);
        }
        let heard = match total {
            Some(total) => format!("Health score {total} of 100"),
            None => "Health score still being read".to_string(),
        };
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &heard));

        let waiting: Vec<&str> = areas
            .iter()
            .filter(|a| !self.measured(a.category))
            .map(|a| a.category.label())
            .collect();
        let igniting = self.igniting.is_some();
        let line = text.measure(ui.ctx(), "Ag", Role::Subtitle, ink, None).y;
        let body = text.measure(ui.ctx(), "Ag", Role::Body, quiet, None).y;
        let (note, note_color) = self.note(total, &waiting);
        let note_ink = Ink::new(note_color.unwrap_or(chamber.quiet), ground);
        // One slot for the headline and the line under it; narrow, the usual headline takes two
        // lines, so there is room for that.
        let lines = if wrap < HEADLINE { 2.0 } else { 1.0 };
        // A finding is named while its name fits that room; Recommended names it in any case.
        let mut said = headline(igniting, total, areas, true);
        let tall = text
            .measure(ui.ctx(), &said, Role::Subtitle, ink, Some(wrap))
            .y;
        if tall > line * lines + 1.0 {
            said = headline(igniting, total, areas, false);
        }
        steady(ui, line * lines + 2.0 + body, |ui| {
            text.label(ui, &said, Role::Subtitle, ink, Some(wrap));
            if !note.is_empty() {
                ui.add_space(2.0);
                text.label(ui, &note, Role::Body, note_ink, Some(wrap));
            }
        });
        ui.add_space(14.0);
        let mut action = None;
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
        let (line, failed) = if !done {
            // Said once already, by the headline.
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
        action
    }

    /// The line under the headline, and its colour when it is not the quiet one: which areas are
    /// still read, what the last ignition gained, or how the score moved since last week.
    fn note(&self, total: Option<u32>, waiting: &[&str]) -> (String, Option<Color32>) {
        use crate::theme::reactor::{BAD, GOOD};
        if self.igniting.is_some() {
            return (
                "Doing the steps you chose, one at a time.".to_string(),
                None,
            );
        }
        if self.took.is_none() {
            let line = if waiting.is_empty() {
                String::new()
            } else {
                format!("Still reading {}", and_list(waiting))
            };
            return (line, None);
        }
        if !self.said.is_empty() {
            if self.said.iter().all(Result::is_err) {
                return ("Ignite could not do any of it".to_string(), Some(BAD));
            }
            let gained = match (self.before_ignite, total) {
                (Some(before), Some(now)) => gain_words(before, now),
                _ => None,
            };
            let line = gained.unwrap_or_else(|| "Ignite is done".to_string());
            return (line, Some(GOOD));
        }
        (self.week.clone().unwrap_or_default(), None)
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

/// From this width on, the usual headline fits one line beside the reactor.
const HEADLINE: f32 = 440.0;

/// The width of the score panel's buttons: room for "Igniting..." and "Rescan".
const BUTTON_WIDTH: f32 = 120.0;

/// What the reactor's tooltip says away from its ring.
const TOKAMAK: &str = "A tokamak is a fusion reactor: it holds plasma, a gas hotter than the Sun, in a ring of magnetic fields. FusionPC shows your PC's health the same way: each area is a stretch of the ring, and the healthier it is, the hotter and steadier that stretch burns.";

/// What the score means, in one sentence: how the PC stands and, when something holds it back, what
/// costs the most; or what is going on while the PC is read or Ignite runs. A Health check finding is
/// said by its own title when `named`, else only that there is one.
fn headline(igniting: bool, total: Option<u32>, areas: &[CategoryScore], named: bool) -> String {
    if igniting {
        return "Igniting\u{2026}".to_string();
    }
    let Some(total) = total else {
        return "Checking this PC\u{2026}".to_string();
    };
    let worst = areas
        .iter()
        .flat_map(|area| &area.parts)
        .filter(|part| part.points < 0)
        .min_by_key(|part| part.points);
    if let Some(part) =
        worst.filter(|part| named && matches!(part.source, score::Source::Finding(_)))
    {
        // A sentence of its own, so it stands after a full stop or a colon as it is.
        return match total {
            90.. => "This PC is in great shape".to_string(),
            70..=89 => format!("Good. {}", part.label),
            _ => format!("Needs attention: {}", part.label),
        };
    }
    match (total, worst.map(|part| holds_back(part.source))) {
        (90.., _) => "This PC is in great shape".to_string(),
        (70..=89, Some(why)) => format!("Good, but {why}"),
        (70..=89, None) => "This PC is in good shape".to_string(),
        (_, Some(why)) => format!("Needs attention: {why}"),
        (_, None) => "This PC needs attention".to_string(),
    }
}

/// What costs the score the most, as the end of a sentence.
fn holds_back(source: score::Source) -> &'static str {
    use score::Source;
    match source {
        Source::Memory => "memory is running short",
        Source::Disk => "the system drive is filling up",
        Source::Startup => "some apps slow the start",
        Source::Junk => "junk is taking up space",
        Source::Protections => "some protections are off",
        Source::Sharing => "Windows shares too much",
        Source::Extensions => "extensions see every site",
        Source::UpdatesStopped => "automatic updates are stopped",
        Source::Finding(_) => "the Health check has a warning",
    }
}

/// How many points an ignition gained, in words; `None` when the score did not move.
fn gain_words(before: u32, now: u32) -> Option<String> {
    use fusionpc_core::describe::plural;
    let points = plural(before.abs_diff(now) as usize, "point", "points");
    match now.cmp(&before) {
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some(format!("Ignite gained {points}")),
        // Not Ignite's doing: something else changed meanwhile.
        std::cmp::Ordering::Less => Some(format!("Done; the score is down {points}")),
    }
}

/// "Space", "Space and Privacy", "Speed, Space and Privacy".
fn and_list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_string(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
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

/// An area's icon.
fn area_glyph(category: Category) -> &'static str {
    match category {
        Category::Speed => "\u{E945}",
        Category::Space => "\u{EDA2}",
        Category::Security => "\u{EA18}",
        Category::Privacy => "\u{E72E}",
        Category::UpToDate => "\u{E895}",
    }
}

/// The page that deals with an area.
fn area_page(category: Category) -> &'static str {
    match category {
        Category::Speed => "startup",
        Category::Space => "space",
        Category::Security => "security",
        Category::Privacy => "optimizations",
        Category::UpToDate => "updates",
    }
}

/// What an area stands for in the reactor, for its tooltip.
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

/// The words beside the reactor keep at least this much room.
const CONSOLE_MIN: f32 = 250.0;

/// The widest the reactor grows beside the readings, so the panel stays short.
const REACTOR_MOST: f32 = 310.0;

/// How the reactor panel is laid out in `room` points: whether the readings sit beside the
/// reactor, and how wide the reactor is. Beside it while the readings keep [`CONSOLE_MIN`],
/// the reactor growing smoothly with the window; under it when narrower, the reactor kept
/// small so the readings stay near the top.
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
            last_open: false,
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

    /// The areas as the score makes them from `inputs`.
    fn areas_of(inputs: &Inputs) -> (Vec<CategoryScore>, u32) {
        let parts = score::parts(inputs);
        (score::categories(&parts), score::score(&parts))
    }

    #[test]
    fn the_headline_says_how_the_pc_stands_and_what_costs_the_most() {
        let fine = Inputs {
            slow_startup: Some(0),
            cleanable: Some(0),
            protections_off: Some(0),
            broad_extensions: Some(0),
            up_to_date: Some(Vec::new()),
            updates_stopped: Some(false),
            ..blank()
        };
        let say = |inputs: &Inputs| {
            let (areas, total) = areas_of(inputs);
            headline(false, Some(total), &areas, true)
        };
        assert_eq!(say(&fine), "This PC is in great shape");
        let full = Inputs {
            disk_used: 0.94,
            protections_off: Some(1),
            ..fine.clone()
        };
        assert_eq!(say(&full), "Good, but the system drive is filling up");
        let bad = Inputs {
            memory_used: 0.95,
            ..full
        };
        assert_eq!(say(&bad), "Needs attention: the system drive is filling up");
        assert_eq!(headline(false, None, &[], true), "Checking this PC\u{2026}");
        assert_eq!(headline(true, Some(80), &[], true), "Igniting\u{2026}");
    }

    #[test]
    fn a_finding_is_said_by_its_own_name_not_as_an_update() {
        let failing = "Disk 0 warns that it may fail";
        let inputs = Inputs {
            slow_startup: Some(0),
            cleanable: Some(0),
            protections_off: Some(1),
            privacy_left_on: 3,
            broad_extensions: Some(5),
            up_to_date: Some(vec![(
                0,
                failing.to_string(),
                fusionpc_core::health::Severity::Warning,
            )]),
            updates_stopped: Some(false),
            ..blank()
        };
        let (areas, total) = areas_of(&inputs);
        assert!((70..90).contains(&total), "{total}");
        assert_eq!(
            headline(false, Some(total), &areas, true),
            format!("Good. {failing}")
        );
        assert_eq!(
            headline(false, Some(total), &areas, false),
            "Good, but the Health check has a warning"
        );
    }

    #[test]
    fn every_headline_fits_the_room_kept_for_it() {
        use score::Source;
        let ctx = egui::Context::default();
        let mut text = Text::new();
        let ink = Ink::new(Color32::WHITE, Color32::BLACK);
        let line = text.measure(&ctx, "Ag", Role::Subtitle, ink, None).y;
        assert!(line > 0.0, "nothing was measured");
        let mut long = Vec::new();
        for source in [
            Source::Memory,
            Source::Disk,
            Source::Startup,
            Source::Junk,
            Source::Protections,
            Source::Sharing,
            Source::Extensions,
            Source::UpdatesStopped,
            Source::Finding(0),
        ] {
            for start in ["Good, but", "Needs attention:"] {
                let said = format!("{start} {}", holds_back(source));
                for (wrap, lines) in [(HEADLINE, 1.0), (CONSOLE_MIN, 2.0)] {
                    let tall = text.measure(&ctx, &said, Role::Subtitle, ink, Some(wrap)).y;
                    assert!(tall > 0.0, "{said} was not measured");
                    if tall > line * lines + 1.0 {
                        long.push(format!("{wrap}: {said}"));
                    }
                }
            }
        }
        assert!(long.is_empty(), "{long:#?}");
    }

    #[test]
    fn an_area_reads_its_figure_or_what_costs_it_the_most() {
        let mut page = quiet_page();
        page.facts.disk = Some((119 << 30, 7 << 30));
        page.facts.startup_on = Some(12);
        let read = |page: &Overview, inputs: &Inputs, category| {
            let (areas, _) = areas_of(inputs);
            areas
                .iter()
                .find(|a| a.category == category)
                .map(|a| page.reading_of(a))
                .unwrap_or_default()
        };
        let inputs = Inputs {
            slow_startup: Some(0),
            cleanable: Some(0),
            disk_used: 0.94,
            up_to_date: Some(Vec::new()),
            updates_stopped: Some(false),
            ..blank()
        };
        assert_eq!(read(&page, &inputs, Category::Space), "7 GB free of 119 GB");
        assert_eq!(
            read(&page, &inputs, Category::Speed),
            "12 apps start with Windows"
        );
        let short = Inputs {
            memory_used: 0.91,
            ..inputs.clone()
        };
        assert_eq!(read(&page, &short, Category::Speed), "Memory 91% in use");
        assert_eq!(
            read(&page, &inputs, Category::UpToDate),
            "Windows and drivers are current"
        );
        page.programs = Some(Ok(vec![fusionpc_core::updater::Update {
            name: "Git".into(),
            id: "Git.Git".into(),
            version: "1".into(),
            available: "2".into(),
            source: "winget".into(),
        }]));
        assert_eq!(
            read(&page, &inputs, Category::UpToDate),
            "1 app has a newer version"
        );
        assert_eq!(
            page.reading_of(&area(0, Status::Unknown)),
            "Checking\u{2026}"
        );
    }

    #[test]
    fn an_ignition_says_the_points_it_gained() {
        assert_eq!(
            gain_words(71, 77).as_deref(),
            Some("Ignite gained 6 points")
        );
        assert_eq!(gain_words(71, 72).as_deref(), Some("Ignite gained 1 point"));
        assert_eq!(gain_words(71, 71), None);
        assert_eq!(
            gain_words(71, 69).as_deref(),
            Some("Done; the score is down 2 points")
        );
        assert_eq!(and_list(&["Space", "Privacy"]), "Space and Privacy");
    }

    /// The page drawn without a window, as a screen reader hears it, and pressed as a person would.
    struct Drawn {
        ctx: egui::Context,
        text: Text,
        theme: Theme,
        width: f32,
        page: Overview,
        /// Each thing's words and its place.
        heard: Vec<(String, egui::Rect)>,
    }

    impl Drawn {
        fn new(page: Overview, width: f32) -> Self {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut drawn = Self {
                ctx,
                text: Text::new(),
                theme: Theme::light(crate::theme::WINDOWS_BLUE),
                width,
                page,
                heard: Vec::new(),
            };
            // Twice: the cards even up from the frame before.
            drawn.frame(Vec::new());
            drawn.frame(Vec::new());
            drawn
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Option<Action> {
            let screen =
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(self.width, 3000.0));
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut action = None;
            let ctx = self.ctx.clone();
            let mut out = ctx.run_ui(input, |ui| {
                action = self.page.show(ui, &mut self.text, &self.theme, None);
            });
            out.textures_delta.clear();
            let tree = out.platform_output.accesskit_update.expect("a tree");
            self.heard = tree
                .nodes
                .iter()
                .filter_map(|(_, n)| {
                    let words = n.label().or_else(|| n.value())?.to_string();
                    let b = n.bounds()?;
                    let min = egui::pos2(b.x0 as f32, b.y0 as f32);
                    let max = egui::pos2(b.x1 as f32, b.y1 as f32);
                    Some((words, egui::Rect::from_min_max(min, max)))
                })
                .collect();
            action
        }

        /// Where the first thing whose words start with `start` is.
        fn place(&self, start: &str) -> Option<egui::Rect> {
            self.heard
                .iter()
                .find(|(words, _)| words.starts_with(start))
                .map(|(_, at)| *at)
        }

        fn says(&self, start: &str) -> bool {
            self.place(start).is_some()
        }

        /// Clicks it, and returns what the page asks for.
        fn press(&mut self, start: &str) -> Option<Action> {
            let at = self
                .place(start)
                .unwrap_or_else(|| panic!("no {start}: {:?}", self.heard))
                .center();
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(at)]);
            let down = self.frame(vec![button(true)]);
            let up = self.frame(vec![button(false)]);
            // Once more, for what the press opened.
            self.frame(Vec::new());
            down.or(up)
        }
    }

    /// A page with everything read: a nearly full drive and one protection off.
    fn read_page() -> Overview {
        use fusionpc_core::boot::{Boot, BootReport, BootState};
        let mut page = quiet_page();
        page.inputs = Inputs {
            disk_used: 0.94,
            slow_startup: Some(0),
            cleanable: Some(0),
            protections_off: Some(1),
            broad_extensions: Some(0),
            up_to_date: Some(Vec::new()),
            updates_stopped: Some(false),
            ..blank()
        };
        page.waiting = [0; 5];
        page.took = Some(std::time::Duration::from_secs(1));
        page.facts.disk = Some((119 << 30, 7 << 30));
        page.facts.startup_on = Some(12);
        page.facts.boot = BootState::Ready(BootReport {
            boots: [21, 24, 27]
                .map(|seconds| Boot {
                    when: format!("start {seconds}"),
                    seconds,
                })
                .to_vec(),
            slow: Vec::new(),
        });
        page
    }

    #[test]
    fn the_page_says_the_score_the_areas_and_what_to_do() {
        for width in [1000.0, 700.0, 420.0] {
            let drawn = Drawn::new(read_page(), width);
            for words in [
                "Health score 77 of 100",
                "Good, but the system drive is filling up",
                "Speed: The last start took 21 s",
                "Space: 7 GB free of 119 GB",
                "Security: 1 protection is off",
                "Privacy: Windows shares only what it needs",
                "Up to date: Windows and drivers are current",
                "Recommended, 2 things",
                "Free up the system drive, up to +20 points: Disk 94% full.",
                "The last 3 starts, in seconds; 24 on average. 12 apps start with Windows.",
            ] {
                assert!(drawn.says(words), "{width}: {words}: {:?}", drawn.heard);
            }
            for (words, at) in &drawn.heard {
                assert!(
                    at.max.x <= width + 1.0,
                    "{width}: {words} runs out at {at:?}"
                );
            }
        }
    }

    #[test]
    fn the_buttons_stay_put_while_the_readings_arrive() {
        for width in [1000.0, 700.0, 580.0, 420.0] {
            let done = Drawn::new(read_page(), width);
            let checking = Drawn::new(quiet_page(), width);
            assert!(checking.says("Checking this PC"));
            assert!(checking.says("Still reading Speed, Space, Security, Privacy and Up to date"));
            for button in ["Ignite", "Rescan"] {
                assert!(done.says(button), "{button}");
                assert_eq!(
                    checking.place(button),
                    done.place(button),
                    "{width}: {button}"
                );
            }
            let card = |drawn: &Drawn| drawn.place("Space: ").map(|at| at.top());
            assert!(card(&done).is_some());
            assert_eq!(card(&checking), card(&done), "{width}");
        }
    }

    #[test]
    fn each_area_card_opens_its_page() {
        let mut drawn = Drawn::new(read_page(), 1000.0);
        for (card, page) in [
            ("Speed: ", "startup"),
            ("Space: ", "space"),
            ("Security: ", "security"),
            ("Privacy: ", "optimizations"),
            ("Up to date: ", "updates"),
        ] {
            match drawn.press(card) {
                Some(Action::Open(opened)) => assert_eq!(opened, page),
                _ => panic!("{card} opened nothing"),
            }
        }
        assert!(matches!(
            drawn.press("Startup apps"),
            Some(Action::Open("startup"))
        ));
    }

    #[test]
    fn the_health_check_opens_to_its_report_and_closes() {
        use fusionpc_core::health::{Finding, HealthReport, Severity};
        let mut page = read_page();
        page.health = crate::checkup::Health::read(HealthReport {
            findings: vec![Finding {
                id: "x",
                severity: Severity::Notice,
                title: "No restore point for 40 days".into(),
                detail: "One lets you undo a bad change.".into(),
                tool: Some(fusionpc_core::health::Tool::RestorePoints),
            }],
            fine: Vec::new(),
        });
        let mut drawn = Drawn::new(page, 1000.0);
        assert!(!drawn.says("Save report"), "closed at first");
        // What it holds is heard while it is closed.
        assert!(
            drawn.says("Health check: 1 more thing is worth a look."),
            "{:?}",
            drawn.heard
        );
        assert!(drawn.press("Show: Health check").is_none());
        assert!(drawn.says("Save report"));
        assert!(drawn.says("Windows 11 Pro 25H2"), "{:?}", drawn.heard);
        drawn.press("Hide: Health check");
        assert!(!drawn.says("Save report"));
    }

    #[test]
    fn the_last_ignition_opens_to_put_back_which_asks_first() {
        let mut page = read_page();
        let measure = |score| lastignition::Measure {
            score: Some(score),
            free: Some(7 << 30),
            startup_on: Some(12),
        };
        page.last = Some(Record {
            at: 1,
            before: measure(70),
            after: Some(measure(77)),
            start_before: None,
            start_after: None,
            done: vec![lastignition::Done::Hibernation { bytes: 8 << 30 }],
            put_back: None,
            restored: Vec::new(),
        });
        page.put_back_said = vec![Err("It could not be put back: busy".into())];
        let mut drawn = Drawn::new(page, 1000.0);
        assert!(!drawn.says("Put back"));
        assert!(drawn.says("Last ignition: "));
        drawn.press("Show: Last ignition");
        assert!(drawn.says("Before") && drawn.says("After"));
        assert!(drawn.says("It could not be put back: busy"));
        assert!(matches!(
            drawn.press("Put back"),
            Some(Action::AskPutBack(_))
        ));
    }

    #[test]
    fn without_the_start_log_the_card_offers_to_run_as_administrator() {
        let mut page = read_page();
        page.facts.boot = fusionpc_core::boot::BootState::NeedsAdmin;
        let mut drawn = Drawn::new(page, 1000.0);
        let elevated = fusionpc_win::is_elevated() == Some(true);
        let link = "Run as administrator: 12 apps start with Windows";
        assert_eq!(drawn.says(link), !elevated, "{:?}", drawn.heard);
        if !elevated {
            assert!(matches!(drawn.press(link), Some(Action::RunAsAdmin)));
        }
    }

    #[test]
    fn the_line_under_the_headline_says_what_ignite_did() {
        let mut page = read_page();
        page.week = Some("Up 2 since last week".into());
        assert_eq!(page.note(Some(77), &[]).0, "Up 2 since last week");
        page.said = vec![Ok("Removed 1 GB.".into())];
        page.before_ignite = Some(70);
        assert_eq!(page.note(Some(77), &[]).0, "Ignite gained 7 points");
        page.before_ignite = Some(77);
        assert_eq!(page.note(Some(77), &[]).0, "Ignite is done");
        page.said = vec![Err("busy".into())];
        assert_eq!(page.note(Some(77), &[]).0, "Ignite could not do any of it");
        let (_keep, receive) = channel();
        page.igniting = Some(receive);
        assert!(page.note(Some(77), &[]).0.starts_with("Doing the steps"));
    }
}
