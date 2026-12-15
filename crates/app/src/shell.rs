//! The window: the navigation pane at the left (the app's menu, `crate::menu`), the page at the
//! right with its title fixed above a scrolling body. With `FUSIONPC_GALLERY=1` two pages for
//! checking come after the footer:
//! Foundations (the type ramp drawn by DirectWrite, the theme read from Windows, egui's own text in
//! a field) and Gallery (every control, in light, dark and high contrast with
//! `FUSIONPC_THEME`).

use eframe::egui::{self, CornerRadius, Frame, Margin, Sense, Stroke, Ui, pos2, vec2};
use fusionpc_core::appsettings::{self, SavedWindow};
use fusionpc_win::window::{self, Placement};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::text::{self, Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{
    Answer, Button, CheckBox, DropDown, Nav, ProgressBar, ProgressRing, Question, RadioButton,
    RingPiece, Row, ScoreRing, Tabs, TextField, Toggle, Tooltip, ask, row,
};

/// The word on About in the menu while a newer FusionPC waits, as PowerToys marks its own.
const UPDATE_BADGE: &str = "Update";

/// Who asked the open question, so its answer goes back there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asker {
    Gallery,
    Ignite,
    /// Put the last ignition back.
    PutBack,
    /// The Overview's Security or Updates jobs, in place.
    Errands,
    Junk,
    Uninstall,
    /// The leftover review after an uninstall.
    Leftovers,
    Update,
    Install,
    /// A Catalog program's details: Install again or Open folder.
    ProgramDetails,
    Startup,
    /// Remove a browser extension's registry entry.
    Extensions,
    Bundle,
    /// A bundle's Details with a box per optimization.
    BundleMembers,
    ClearRuns,
    RemoveRestorePoint,
    RemoveForGood,
    RemoveRule,
    CareOff,
    RestoreDrivers,
    Repair,
    ClearTraces,
    Registry,
    Security,
    Wipe,
    RecycleBig,
    Duplicates,
    RemoveOldCopies,
    Problem,
    /// A notice with nothing to answer.
    Notice,
    /// The window is closing while something still runs: close anyway?
    CloseWhileBusy,
}

/// The window title; a second start finds the first window by it.
pub const TITLE: &str = "FusionPC";

/// How long the window must stay put before its place is saved (a drag moves it every frame).
const SETTLE: std::time::Duration = std::time::Duration::from_millis(600);

pub struct Shell {
    text: Text,
    /// The window's handle, for its place; `None` off Windows.
    hwnd: Option<isize>,
    settings_path: Option<std::path::PathBuf>,
    /// The place last saved, and a newer one waiting to settle.
    saved: Option<Placement>,
    moved: Option<(Placement, std::time::Instant)>,
    theme: Theme,
    /// When Windows' theme was last read, to follow a change while FusionPC is open.
    theme_read: std::time::Instant,
    /// The open page's tag, and the menu's open groups.
    page: &'static str,
    expanded: Vec<&'static str>,
    /// In a narrow window the menu is folded into a strip; this says it is open over the page.
    menu_open: bool,
    sample: String,
    /// Whether the Foundations and Gallery pages are in the menu.
    gallery: bool,
    /// Whether this copy runs without administrator rights (the shield shows then).
    needs_admin: bool,
    /// "Run as administrator" was pressed this frame, in the menu or on a page.
    to_admin: bool,
    /// What the gallery's last click was, to show clicks arrive.
    clicked: Option<&'static str>,
    /// The question waiting for an answer: shown over everything, from this one place, and who
    /// asked it.
    question: Option<Question>,
    asked_by: Asker,
    /// The person said to close although something still runs.
    close_anyway: bool,
    /// What the Gallery's last question was answered with.
    answered: Option<String>,
    /// The Overview, reading the PC from the start.
    overview: crate::overview::Overview,
    /// Junk files, which scans the first time it opens.
    junk: crate::junk::JunkPage,
    /// Applications, which reads the installed programs the first time it opens.
    apps: crate::apps::AppsPage,
    startup: crate::startup::StartupPage,
    optimizations: crate::optimizations::OptimizationsPage,
    context_menu: crate::contextmenu::ContextMenuPage,
    power: crate::power::PowerPage,
    extensions: crate::extensions::ExtensionsPage,
    exclusions: Option<crate::exclusions::ExclusionsPage>,
    about: crate::about::AboutPage,
    activity: crate::activity::ActivityPage,
    restore: crate::restore::RestorePage,
    files: crate::files::FilesPage,
    help: crate::help::HelpPage,
    rules: Option<crate::rules::RulesPage>,
    schedule: Option<crate::schedule::SchedulePage>,
    drivers: Option<crate::drivers::DriversPage>,
    repair: crate::repair::RepairPage,
    traces: crate::traces::TracesPage,
    registry: Option<crate::registry::RegistryPage>,
    security: crate::security::SecurityPage,
    disk: crate::disk::DiskPage,
    space: Option<crate::space::SpacePage>,
    duplicates: crate::duplicates::DuplicatesPage,
    search: crate::search::SearchBox,
    self_update: crate::selfupdate::SelfUpdate,
    /// The pages left, for Back.
    back: crate::back::Back,
    /// The page open before this one, for a problem report.
    previous: &'static str,
    /// What the problem report's preview was last made from.
    problem_seen: (String, bool),
    /// The gallery's toggles, check boxes and radio pick.
    choices: Choices,
}

#[derive(Default)]
struct Choices {
    toggles: [bool; 2],
    checks: [bool; 3],
    pick: usize,
    plan: usize,
    name: String,
    search: String,
    /// How many of the second ring's areas have their reading (0 to 5).
    measured: usize,
    /// The Rows section's switch, check box and drop-down.
    row_on: bool,
    row_checked: bool,
    row_plan: usize,
    /// The open tab of the Tabs section.
    tab: usize,
}

impl Shell {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let theme = Theme::from_windows();
        let gallery = std::env::var("FUSIONPC_GALLERY").is_ok_and(|v| v == "1");
        text::install_egui_fonts(&cc.egui_ctx);
        let fade = animation_time(fusionpc_win::animations_enabled());
        // A notch of the wheel scrolls as far as in Windows' own apps, not egui's 40 points.
        let wheel = wheel_points(fusionpc_win::wheel_scroll_lines());
        cc.egui_ctx
            .options_mut(|options| options.input_options.line_scroll_speed = wheel);
        cc.egui_ctx
            .all_styles_mut(|style| style.animation_time = fade);
        apply_theme(&cc.egui_ctx, &theme);
        // For checking larger scaling in a debug build: FUSIONPC_ZOOM=1.5 draws everything as at
        // 50 % more than Windows' own scaling.
        if cfg!(debug_assertions)
            && let Some(zoom) = std::env::var("FUSIONPC_ZOOM")
                .ok()
                .and_then(|z| z.parse::<f32>().ok())
                .filter(|z| (0.5..=4.0).contains(z))
        {
            cc.egui_ctx.set_zoom_factor(zoom);
        }
        let settings_path = appsettings::default_path();
        let settings = settings_path
            .as_deref()
            .map(appsettings::load)
            .unwrap_or_default();
        let hwnd = window_handle(cc);
        if let Some(hwnd) = hwnd {
            // The taskbar's icon, which Windows does not take from the exe when FusionPC runs as
            // administrator.
            let _ = window::set_exe_icon(hwnd);
            // Open where the window was last; the first run (or a damaged file) keeps the default.
            if let Some(saved) = settings.window.filter(SavedWindow::is_usable) {
                let _ = window::place(hwnd, &from_saved(saved));
            }
        }
        let saved = hwnd.and_then(|h| window::placement(h).ok());
        Self {
            text: Text::new(),
            hwnd,
            settings_path,
            saved,
            moved: None,
            theme,
            theme_read: std::time::Instant::now(),
            page: start_page(gallery),
            expanded: start_groups(start_page(gallery)),
            menu_open: false,
            sample: "Type here: text fields use egui's own text".into(),
            gallery,
            needs_admin: fusionpc_win::is_elevated() != Some(true),
            to_admin: false,
            clicked: None,
            question: None,
            asked_by: Asker::Gallery,
            close_anyway: false,
            answered: None,
            overview: crate::overview::Overview::start(&cc.egui_ctx),
            junk: crate::junk::JunkPage::default(),
            apps: crate::apps::AppsPage::default(),
            startup: crate::startup::StartupPage::default(),
            optimizations: crate::optimizations::OptimizationsPage::default(),
            context_menu: crate::contextmenu::ContextMenuPage::default(),
            power: crate::power::PowerPage::default(),
            extensions: crate::extensions::ExtensionsPage::default(),
            exclusions: None,
            about: crate::about::AboutPage::default(),
            activity: crate::activity::ActivityPage::default(),
            restore: crate::restore::RestorePage::default(),
            files: crate::files::FilesPage::default(),
            help: crate::help::HelpPage::default(),
            rules: None,
            schedule: None,
            drivers: None,
            repair: crate::repair::RepairPage::default(),
            traces: crate::traces::TracesPage::default(),
            registry: None,
            security: crate::security::SecurityPage::default(),
            disk: crate::disk::DiskPage::default(),
            space: None,
            duplicates: crate::duplicates::DuplicatesPage::default(),
            search: crate::search::SearchBox::default(),
            self_update: crate::selfupdate::SelfUpdate::start(&cc.egui_ctx),
            back: crate::back::Back::default(),
            previous: "about",
            problem_seen: (String::new(), false),
            choices: Choices {
                toggles: [false, true],
                checks: [true, false, true],
                pick: 0,
                plan: 1,
                name: String::new(),
                search: String::new(),
                measured: 0,
                row_on: true,
                row_checked: false,
                row_plan: 0,
                tab: 0,
            },
        }
    }

    /// Saves the window's place once it has stayed put for [`SETTLE`]. Cheap enough to call
    /// every frame: one GetWindowPlacement.
    fn remember_place(&mut self, ctx: &egui::Context) {
        let Some(now) = self.hwnd.and_then(|h| window::placement(h).ok()) else {
            return;
        };
        if Some(now) == self.saved {
            self.moved = None;
            return;
        }
        match self.moved {
            Some((pending, since)) if pending == now => {
                if since.elapsed() >= SETTLE {
                    // Read the file again and change only the window: the WinUI app shares it.
                    if let Some(path) = &self.settings_path {
                        let mut current = appsettings::load(path);
                        current.window = Some(to_saved(now));
                        let _ = appsettings::save(path, &current);
                    }
                    self.saved = Some(now);
                    self.moved = None;
                } else {
                    ctx.request_repaint_after(SETTLE);
                }
            }
            _ => {
                self.moved = Some((now, std::time::Instant::now()));
                ctx.request_repaint_after(SETTLE);
            }
        }
    }

    fn card(&mut self, ui: &mut Ui, contents: impl FnOnce(&mut Self, &mut Ui)) {
        let t = self.theme;
        let frame = Frame::new()
            .fill(t.card)
            .stroke(Stroke::new(1.0, t.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(16));
        let mut prepared = frame.begin(ui);
        prepared
            .content_ui
            .set_width(prepared.content_ui.available_width());
        contents(self, &mut prepared.content_ui);
        prepared.end(ui);
    }

    fn foundations(&mut self, ui: &mut Ui) {
        let t = self.theme;
        let width = ui.available_width();
        let on_card = Ink::new(t.text, t.card);
        let quiet = Ink::new(t.secondary, t.card);
        self.card(ui, |s, ui| {
            s.text.label(
                ui,
                "Type ramp, drawn by DirectWrite",
                Role::BodyStrong,
                on_card,
                None,
            );
            ui.add_space(12.0);
            for role in Role::ALL {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(110.0, 20.0), Sense::hover());
                    s.text
                        .paint(ui, rect.min, role.name(), Role::Caption, quiet, None);
                    let sample = if role.is_icon() {
                        "\u{E80F} \u{E74D} \u{E72E} \u{E71D} \u{E713}"
                    } else {
                        "Clean, tune and put back"
                    };
                    s.text.label(ui, sample, role, on_card, None);
                });
                ui.add_space(6.0);
            }
        });
        ui.add_space(12.0);
        self.card(ui, |s, ui| {
            s.text.label(ui, "Wrapping", Role::BodyStrong, on_card, None);
            ui.add_space(8.0);
            let long = "FusionPC cleans junk, tunes Windows and puts everything back. Each change keeps an undo record, \
                        and nothing runs until you have seen the list. This paragraph wraps at the card's width, \
                        so resize the window to see DirectWrite lay it out again.";
            s.text.label(ui, long, Role::Body, quiet, Some(width - 40.0));
        });
        ui.add_space(12.0);
        self.card(ui, |s, ui| {
            s.text.label(ui, "This PC", Role::BodyStrong, on_card, None);
            ui.add_space(8.0);
            let families = s.text.families().clone();
            let rows = [
                ("Theme", format!("{:?}", t.mode)),
                (
                    "Scale",
                    format!("{:.0}%", ui.ctx().pixels_per_point() * 100.0),
                ),
                (
                    "Text smoothing",
                    if s.text.cleartype {
                        "ClearType, as Windows"
                    } else {
                        "Grayscale, as Windows"
                    }
                    .to_string(),
                ),
                ("Text font", families.text),
                ("Icon font", families.icons),
                ("Cached text runs", s.text.cached_runs().to_string()),
            ];
            for (name, value) in rows {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(140.0, 20.0), Sense::hover());
                    s.text.paint(ui, rect.min, name, Role::Body, quiet, None);
                    s.text.label(ui, &value, Role::Body, on_card, None);
                });
            }
            ui.add_space(4.0);
            let swatches = [
                ("Accent", t.accent),
                ("Text", t.text),
                ("Card", t.card),
                ("Selected", t.selected),
            ];
            ui.horizontal(|ui| {
                for (name, color) in swatches {
                    let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                    ui.painter().rect(
                        rect,
                        CornerRadius::same(4),
                        color,
                        Stroke::new(1.0, t.control_border),
                        egui::StrokeKind::Inside,
                    );
                    s.text.label(ui, name, Role::Caption, quiet, None);
                    ui.add_space(12.0);
                }
            });
        });
        ui.add_space(12.0);
        self.card(ui, |s, ui| {
            s.text.label(
                ui,
                "Text field (egui's own text, in Segoe UI from Windows)",
                Role::BodyStrong,
                on_card,
                None,
            );
            ui.add_space(8.0);
            // The gallery shows egui's own text field beside the app's controls.
            #[allow(clippy::disallowed_types)]
            ui.add(egui::TextEdit::singleline(&mut s.sample).desired_width(f32::INFINITY));
        });
    }
}

impl Shell {
    /// Every control in each of its states, for checking by eye.
    fn gallery_page(&mut self, ui: &mut Ui) {
        let t = self.theme;
        let on_card = Ink::new(t.text, t.card);
        let quiet = Ink::new(t.secondary, t.card);
        self.card(ui, |s, ui| {
            s.text.label(ui, "Buttons", Role::BodyStrong, on_card, None);
            ui.add_space(12.0);
            let buttons = [
                ("Standard", Button::new("Scan")),
                ("Accent", Button::new("Clean now").accent()),
                ("Needs administrator", Button::new("Repair").shield(true)),
                (
                    "Accent with shield",
                    Button::new("Fix 3 things").accent().shield(true),
                ),
                (
                    "As this copy runs",
                    Button::new("Repair").shield(s.needs_admin),
                ),
                ("Standard, disabled", Button::new("Scan").enabled(false)),
                (
                    "Accent, disabled",
                    Button::new("Clean now").accent().enabled(false),
                ),
            ];
            for (name, button) in buttons {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(180.0, 32.0), Sense::hover());
                    let size = s.text.measure(ui.ctx(), name, Role::Body, quiet, None);
                    s.text.paint(
                        ui,
                        pos2(rect.left(), rect.center().y - size.y / 2.0),
                        name,
                        Role::Body,
                        quiet,
                        None,
                    );
                    if button.show(ui, &mut s.text, &t).clicked() {
                        s.clicked = Some(name);
                    }
                });
                ui.add_space(8.0);
            }
            let said = match s.clicked {
                Some(name) => format!("Last clicked: {name}"),
                None => "Nothing clicked yet".to_string(),
            };
            s.text.label(ui, &said, Role::Caption, quiet, None);
        });
        ui.add_space(12.0);
        self.card(ui, |s, ui| {
            s.text.label(ui, "Toggles", Role::BodyStrong, on_card, None);
            ui.add_space(4.0);
            let [a, b] = &mut s.choices.toggles;
            Toggle::new(a, "Start FusionPC with Windows").show(ui, &mut s.text, &t);
            Toggle::new(b, "Check for updates").show(ui, &mut s.text, &t);
            let mut off = false;
            let mut on = true;
            Toggle::new(&mut off, "Disabled, off")
                .enabled(false)
                .show(ui, &mut s.text, &t);
            Toggle::new(&mut on, "Disabled, on")
                .enabled(false)
                .show(ui, &mut s.text, &t);
        });
        ui.add_space(12.0);
        self.card(ui, |s, ui| {
            s.text
                .label(ui, "Check boxes", Role::BodyStrong, on_card, None);
            ui.add_space(4.0);
            let names = ["Temporary files", "Browser caches", "Recycle Bin"];
            for (checked, name) in s.choices.checks.iter_mut().zip(names) {
                CheckBox::new(checked, name).show(ui, &mut s.text, &t);
            }
            let mut off = false;
            let mut on = true;
            CheckBox::new(&mut off, "Disabled, clear")
                .enabled(false)
                .show(ui, &mut s.text, &t);
            CheckBox::new(&mut on, "Disabled, selected")
                .enabled(false)
                .show(ui, &mut s.text, &t);
        });
        ui.add_space(12.0);
        self.card(ui, |s, ui| {
            s.text
                .label(ui, "Radio buttons", Role::BodyStrong, on_card, None);
            ui.add_space(4.0);
            let names = ["Balanced", "Best performance", "Best battery life"];
            for (index, name) in names.into_iter().enumerate() {
                if RadioButton::new(s.choices.pick == index, name)
                    .show(ui, &mut s.text, &t)
                    .clicked()
                {
                    s.choices.pick = index;
                }
            }
            RadioButton::new(false, "Disabled")
                .enabled(false)
                .show(ui, &mut s.text, &t);
        });
        ui.add_space(12.0);
        self.card(ui, |s, ui| {
            s.text
                .label(ui, "Lists and fields", Role::BodyStrong, on_card, None);
            ui.add_space(8.0);
            const PLANS: [&str; 4] = [
                "Balanced",
                "Best performance",
                "Best battery life",
                "Ultimate performance",
            ];
            DropDown::new("plan", &mut s.choices.plan, &PLANS)
                .width(240.0)
                .show(ui, &mut s.text, &t);
            ui.add_space(8.0);
            let mut fixed = 0;
            DropDown::new("plan-off", &mut fixed, &PLANS)
                .width(240.0)
                .enabled(false)
                .show(ui, &mut s.text, &t);
            ui.add_space(8.0);
            TextField::new(&mut s.choices.name, "Name of the rule")
                .width(320.0)
                .show(ui, &mut s.text, &t);
            ui.add_space(8.0);
            TextField::new(&mut s.choices.search, "Search programs")
                .search()
                .width(320.0)
                .show(ui, &mut s.text, &t);
            ui.add_space(8.0);
            let mut locked = "Only an administrator can change this".to_string();
            TextField::new(&mut locked, "Locked")
                .width(320.0)
                .enabled(false)
                .show(ui, &mut s.text, &t);
        });
        ui.add_space(12.0);
        self.card(ui, |s, ui| {
            s.text
                .label(ui, "Progress", Role::BodyStrong, on_card, None);
            ui.add_space(8.0);
            for value in [Some(0.0), Some(0.4), Some(1.0), None] {
                ProgressBar::new(value).width(320.0).show(ui, &t);
                ui.add_space(4.0);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ProgressRing::new(Some(0.25)).show(ui, &t);
                ui.add_space(16.0);
                ProgressRing::new(Some(0.75)).show(ui, &t);
                ui.add_space(16.0);
                ProgressRing::new(None).show(ui, &t);
                ui.add_space(16.0);
                ProgressRing::new(None).size(16.0).show(ui, &t);
                ui.add_space(16.0);
                ProgressRing::new(None).size(64.0).show(ui, &t);
            });
        });
        ui.add_space(12.0);
        self.card(ui, |s, ui| {
            use crate::theme::{AREA_FINE, AREA_LOOK, AREA_MINOR, AREA_NEEDS_ACTION};
            s.text
                .label(ui, "Score ring", Role::BodyStrong, on_card, None);
            ui.add_space(8.0);
            let full = [
                RingPiece {
                    name: "Speed",
                    color: Some(AREA_FINE),
                    note: "nothing to do",
                    points: 20,
                    of: 20,
                },
                RingPiece {
                    name: "Space",
                    color: Some(AREA_MINOR),
                    note: "2 GB of junk",
                    points: 15,
                    of: 20,
                },
                RingPiece {
                    name: "Security",
                    color: Some(AREA_FINE),
                    note: "all protections on",
                    points: 20,
                    of: 20,
                },
                RingPiece {
                    name: "Privacy",
                    color: Some(AREA_LOOK),
                    note: "3 settings share data",
                    points: 17,
                    of: 20,
                },
                RingPiece {
                    name: "Up to date",
                    color: Some(AREA_NEEDS_ACTION),
                    note: "Windows updates failed",
                    points: 10,
                    of: 20,
                },
            ];
            let arriving: Vec<RingPiece<'_>> = full
                .iter()
                .enumerate()
                .map(|(i, p)| RingPiece {
                    color: if i < s.choices.measured {
                        p.color
                    } else {
                        None
                    },
                    ..*p
                })
                .collect();
            ui.horizontal(|ui| {
                ScoreRing::new("ring-full", &full, Some(82)).show(ui, &mut s.text, &t);
                ui.add_space(32.0);
                let score = (s.choices.measured == full.len()).then_some(82);
                ScoreRing::new("ring-arriving", &arriving, score).show(ui, &mut s.text, &t);
                ui.add_space(32.0);
                ScoreRing::new("ring-small", &full, Some(82))
                    .size(64.0)
                    .show(ui, &mut s.text, &t);
            });
            ui.add_space(8.0);
            let next = if s.choices.measured >= full.len() {
                "Start again"
            } else {
                "Next reading"
            };
            if Button::new(next).show(ui, &mut s.text, &t).clicked() {
                s.choices.measured = if s.choices.measured >= full.len() {
                    0
                } else {
                    s.choices.measured + 1
                };
            }
        });
        ui.add_space(24.0);
        self.rows(ui);
        ui.add_space(24.0);
        self.tabs(ui);
        ui.add_space(24.0);
        self.tooltips(ui);
        ui.add_space(12.0);
        self.dialogs(ui);
    }

    /// The open question, if any, over the whole window; its answer closes it.
    fn ask(&mut self, ctx: &egui::Context) {
        let t = self.theme;
        let Some(question) = &mut self.question else {
            return;
        };
        // The report's preview follows what is written and the box, made again only when they change.
        if self.asked_by == Asker::Problem {
            let seen = (
                question
                    .input
                    .as_ref()
                    .map_or(String::new(), |(_, v)| v.clone()),
                question.option.as_ref().is_some_and(|(_, on)| *on),
            );
            if seen != self.problem_seen {
                crate::problem::refresh(question, self.previous);
                self.problem_seen = seen;
            }
        }
        if let Some(answer) = ask(ctx, &mut self.text, &t, question) {
            match (self.asked_by, answer) {
                (Asker::Ignite, Answer::Yes) => {
                    let picked: Vec<bool> = question.choices.iter().map(|(_, on)| *on).collect();
                    self.overview.ignite(ctx, &picked);
                }
                (Asker::PutBack, Answer::Yes) => self.overview.put_back(ctx),
                (Asker::Errands, Answer::Yes) => {
                    let picked: Vec<bool> = question.choices.iter().map(|(_, on)| *on).collect();
                    self.overview.run_errands(ctx, &picked);
                }
                (Asker::Errands, Answer::Also) => {
                    let page = self.overview.errands_page();
                    self.go_to(page);
                }
                (Asker::Errands, Answer::Cancel) => {}
                (Asker::CloseWhileBusy, Answer::Yes) => {
                    self.close_anyway = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                (Asker::CloseWhileBusy, Answer::Cancel) => {}
                (Asker::Ignite | Asker::PutBack | Asker::Junk, Answer::Cancel) => {}
                (Asker::Junk, Answer::Yes) => self.junk.clean(ctx),
                (Asker::Uninstall, Answer::Yes) => self.apps.uninstall(ctx),
                (Asker::Uninstall, Answer::Cancel) => self.apps.uninstall_cancelled(),
                (Asker::Leftovers, Answer::Yes) => {
                    let picked: Vec<bool> = question.choices.iter().map(|(_, on)| *on).collect();
                    self.apps.remove_leftovers(ctx, &picked);
                }
                (Asker::Leftovers, _) => self.apps.leftovers_kept(),
                (Asker::Update | Asker::Install | Asker::Startup, Answer::Cancel) => {}
                (Asker::Extensions, Answer::Yes) => {
                    if self.extensions.answered() {
                        self.overview.check(ctx);
                    }
                }
                (Asker::Extensions, Answer::Cancel) => {}
                (Asker::Startup, Answer::Yes) => {
                    if self.startup.answered() {
                        self.overview.check(ctx);
                    }
                }
                (Asker::Install, Answer::Yes) => self.apps.install(ctx),
                (Asker::ProgramDetails, answer) => self.apps.details_answered(ctx, answer),
                (Asker::Update, Answer::Yes) => self.apps.update(ctx),
                (Asker::Notice, _)
                | (Asker::Bundle, Answer::Cancel)
                | (Asker::BundleMembers, Answer::Cancel)
                | (Asker::ClearRuns, Answer::Cancel)
                | (Asker::RemoveForGood, Answer::Cancel)
                | (Asker::RemoveRule, Answer::Cancel)
                | (Asker::CareOff, Answer::Cancel)
                | (Asker::RestoreDrivers, Answer::Cancel)
                | (Asker::Repair, Answer::Cancel)
                | (Asker::ClearTraces, Answer::Cancel)
                | (Asker::Registry, Answer::Cancel) => {}
                (Asker::Security, Answer::Yes) => self.security.confirmed(ctx),
                (Asker::Security, Answer::Cancel) => self.security.cancelled(),
                (Asker::Wipe, Answer::Yes) => self.disk.wipe(ctx),
                (Asker::Wipe, Answer::Cancel) => self.disk.cancelled(),
                (Asker::Duplicates, Answer::Yes) => self.duplicates.remove(ctx),
                (Asker::RemoveOldCopies, Answer::Yes) => self.self_update.remove_old(),
                (Asker::RemoveOldCopies, Answer::Cancel) => {}
                (Asker::Problem, answer) => {
                    if answer != Answer::Cancel {
                        self.about.report_note =
                            crate::problem::answered(question, answer, self.previous);
                    }
                }
                // Only the problem report and the Overview's jobs have a second way to go ahead.
                (_, Answer::Also) => {}
                (Asker::Duplicates, Answer::Cancel) => self.duplicates.cancelled(),
                (Asker::RecycleBig, answer) => {
                    if let Some(page) = &mut self.space {
                        if answer == Answer::Yes {
                            page.recycle();
                        } else {
                            page.cancelled();
                        }
                    }
                }
                (Asker::Registry, Answer::Yes) => {
                    if let Some(page) = &mut self.registry {
                        page.go(ctx);
                    }
                }
                (Asker::ClearTraces, Answer::Yes) => {
                    if self.traces.clear() {
                        self.overview.check(ctx);
                    }
                }
                (Asker::Repair, Answer::Yes) => self.repair.start(ctx),
                (Asker::RestoreDrivers, Answer::Yes) => {
                    if let Some(page) = &mut self.drivers {
                        page.restore(ctx);
                    }
                }
                (Asker::CareOff, Answer::Yes) => {
                    if let Some(page) = &mut self.schedule {
                        page.turn_off(ctx);
                    }
                }
                (Asker::RemoveRule, Answer::Yes) => {
                    if let Some(rules) = &mut self.rules {
                        rules.remove();
                    }
                }
                (Asker::RemoveForGood, Answer::Yes) => self.files.go(ctx),
                (Asker::RemoveRestorePoint, Answer::Yes) => self.restore.remove_asked(ctx),
                (Asker::RemoveRestorePoint, Answer::Cancel) => self.restore.cancelled(),
                (Asker::ClearRuns, Answer::Yes) => self.activity.clear_runs(ctx),
                (Asker::BundleMembers, Answer::Yes) => {
                    if self.optimizations.save_members(&question.choices) {
                        self.overview.check(ctx);
                    }
                }
                (Asker::Bundle, Answer::Yes) => {
                    if self.optimizations.run_bundle() {
                        self.overview.check(ctx);
                    }
                }
                (Asker::Gallery, _) => {
                    let said = match (answer, &question.yes) {
                        (Answer::Yes, Some(yes)) => yes.clone(),
                        _ => "Cancel".to_string(),
                    };
                    self.answered = Some(format!("\u{201C}{}\u{201D}: {said}", question.title));
                }
            }
            self.question = None;
        }
    }

    /// Three questions: an everyday one, a final step behind a box, and one with nothing to do.
    fn dialogs(&mut self, ui: &mut Ui) {
        let t = self.theme;
        let on_card = Ink::new(t.text, t.card);
        let quiet = Ink::new(t.secondary, t.card);
        self.card(ui, |s, ui| {
            s.text.label(ui, "Dialogs", Role::BodyStrong, on_card, None);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if Button::new("Ask to clean")
                    .show(ui, &mut s.text, &t)
                    .clicked()
                {
                    s.asked_by = Asker::Gallery;
                    s.question = Some(Question::new(
                        "Clean 1.2 GB?",
                        vec![
                            "Temporary files: 1.1 GB".to_string(),
                            "Recycle Bin: 96 MB".to_string(),
                            "Files in use are left where they are.".to_string(),
                        ],
                        "Clean",
                    ));
                }
                if Button::new("A final step")
                    .show(ui, &mut s.text, &t)
                    .clicked()
                {
                    s.asked_by = Asker::Gallery;
                    s.question = Some(Question {
                        warning: Some(
                            "This cannot be undone: the files do not go to the Recycle Bin."
                                .to_string(),
                        ),
                        check: Some(("I have copies of what I need".to_string(), false)),
                        final_step: true,
                        ..Question::new(
                            "Remove 3 folders for good?",
                            vec![
                                "C:\\Windows.old (18 GB)".to_string(),
                                "C:\\$WinREAgent (320 MB)".to_string(),
                                "C:\\ESD (2.4 GB)".to_string(),
                            ],
                            "Remove for good",
                        )
                    });
                }
                if Button::new("Just tell").show(ui, &mut s.text, &t).clicked() {
                    s.asked_by = Asker::Gallery;
                    s.question = Some(Question {
                        yes: None,
                        ..Question::new(
                            "Nothing to clean",
                            vec!["The last scan found no junk on this PC.".to_string()],
                            "",
                        )
                    });
                }
            });
            ui.add_space(8.0);
            let said = s
                .answered
                .clone()
                .unwrap_or_else(|| "No answer yet".to_string());
            s.text.label(ui, &said, Role::Caption, quiet, None);
        });
    }

    /// Buttons with tips: one line, a bold title over a wrapped text, and the shield's own.
    fn tooltips(&mut self, ui: &mut Ui) {
        let t = self.theme;
        let on_card = Ink::new(t.text, t.card);
        let quiet = Ink::new(t.secondary, t.card);
        self.card(ui, |s, ui| {
            s.text
                .label(ui, "Tooltips", Role::BodyStrong, on_card, None);
            ui.add_space(4.0);
            s.text.label(
                ui,
                "Rest the pointer on a button, or reach it with the Tab key.",
                Role::Caption,
                quiet,
                None,
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let r = Button::new("One line").show(ui, &mut s.text, &t);
                Tooltip::new("Opens the cleaning history").show(ui, &r, &mut s.text, &t);
                let r = Button::new("With a title").show(ui, &mut s.text, &t);
                Tooltip::new(
                    "Windows keeps a copy of every driver it has installed. Removing the old \
                     copies frees space; the drivers in use stay.",
                )
                .title("Old driver copies")
                .show(ui, &r, &mut s.text, &t);
                Button::new("Repair").shield(true).show(ui, &mut s.text, &t);
            });
        });
    }

    /// A tab bar on the page, as on Applications.
    fn tabs(&mut self, ui: &mut Ui) {
        let t = self.theme;
        let on_page = Ink::new(t.text, t.window);
        let quiet = Ink::new(t.secondary, t.window);
        self.text.label(ui, "Tabs", Role::BodyStrong, on_page, None);
        ui.add_space(8.0);
        const TABS: [(&str, &str); 3] = [
            ("\u{E71D}", "Installed"),
            ("\u{E777}", "Updates"),
            ("\u{E719}", "Catalog"),
        ];
        Tabs::new("gallery-tabs", &mut self.choices.tab, &TABS).show(ui, &mut self.text, &t);
        ui.add_space(8.0);
        let name = TABS.get(self.choices.tab).map_or("", |(_, n)| n);
        let said = format!("{name} is open");
        self.text.label(ui, &said, Role::Body, quiet, None);
    }

    /// Rows sit on the page, not on a card, as in Windows Settings.
    fn rows(&mut self, ui: &mut Ui) {
        let t = self.theme;
        let on_page = Ink::new(t.text, t.window);
        self.text.label(ui, "Rows", Role::BodyStrong, on_page, None);
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = row::SPACING;
        let text = &mut self.text;
        let c = &mut self.choices;
        let title = "Start FusionPC with Windows";
        Row::new(
            "\u{E7E8}",
            title,
            "It opens in the notification area when you sign in",
        )
        .show(ui, text, &t, |ui, text| {
            Toggle::new(&mut c.row_on, "")
                .name(title)
                .show(ui, text, &t)
        });
        let title = "Temporary files";
        Row::new(
            "\u{E74D}",
            title,
            "1.2 GB that apps left behind; Windows makes new ones as needed",
        )
        .show(ui, text, &t, |ui, text| {
            Button::new("Clean").show(ui, text, &t)
        });
        let title = "Power plan";
        const PLANS: [&str; 3] = ["Balanced", "Best performance", "Best battery life"];
        Row::new(
            "\u{E945}",
            title,
            "How Windows trades battery life for speed",
        )
        .show(ui, text, &t, |ui, text| {
            DropDown::new("row-plan", &mut c.row_plan, &PLANS)
                .name(title)
                .show(ui, text, &t)
        });
        let title = "Recycle Bin";
        Row::new("\u{E74D}", title, "").show(ui, text, &t, |ui, text| {
            CheckBox::new(&mut c.row_checked, "")
                .name(title)
                .show(ui, text, &t)
        });
        let title = "Turn off the tips, tricks, suggestions and offers Windows shows on the lock screen, in Start, in Settings and after updates";
        let mut fixed = false;
        Row::new(
            "\u{E72E}",
            title,
            "Only an administrator can change this. A title or line too long for the row ends in an ellipsis, and the row's tooltip then says all of it, so nothing is lost when the window is narrow",
        )
        .show(ui, text, &t, |ui, text| {
            Toggle::new(&mut fixed, "")
                .name(title)
                .enabled(false)
                .show(ui, text, &t)
        });
        Row::new(
            "",
            "A row with no icon and no control",
            "Its title lines up with the others",
        )
        .show(ui, text, &t, |_, _| ());
    }
}

/// The question before closing while something runs: what is running, and why waiting is
/// safer. Cancel is the default, so Enter keeps FusionPC open.
fn close_question(running: &[&str]) -> Question {
    let what = match running.split_last() {
        None => String::new(),
        Some((last, [])) => (*last).to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    };
    Question {
        final_step: true,
        ..Question::new(
            "Close FusionPC?",
            vec![
                format!("FusionPC is still {what}."),
                "Closing now stops it partway, which can leave it half done. Waiting until it finishes is safer."
                    .to_string(),
            ],
            "Close anyway",
        )
    }
}

/// Below this window width the menu folds into a strip (Windows Settings does the same), so
/// the page is not squeezed or cut off.
const FOLD_BELOW: f32 = 860.0;

fn folds_menu(window: f32) -> bool {
    window < FOLD_BELOW
}

impl Shell {
    /// The full menu over the page, from the strip's menu button. It closes when a page is
    /// chosen (the caller sees the page change), on Esc, or on a click outside it.
    fn menu_over_page(
        &mut self,
        ctx: &egui::Context,
        t: &Theme,
        go_back: &mut bool,
        can_go_back: bool,
    ) {
        let height = ctx.content_rect().height();
        let width = crate::widgets::nav::WIDTH;
        let shown = egui::Area::new(egui::Id::NULL.with("menu-over-page"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(0.0, 0.0))
            .show(ctx, |ui| {
                Frame::new()
                    .fill(t.pane)
                    .shadow(egui::Shadow {
                        offset: [4, 0],
                        blur: 24,
                        spread: 0,
                        color: crate::theme::black(70),
                    })
                    .show(ui, |ui| {
                        let size = egui::vec2(width, height);
                        ui.allocate_ui_with_layout(
                            size,
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_min_size(size);
                                let mut nav =
                                    Nav::new(&mut self.page, &mut self.expanded).dev(self.gallery);
                                if self.needs_admin {
                                    nav = nav.admin(&mut self.to_admin);
                                }
                                if self.self_update.update_available() {
                                    nav = nav.badge("about", UPDATE_BADGE);
                                }
                                nav = nav.back(go_back, can_go_back);
                                nav.show(ui, &mut self.text, t);
                            },
                        );
                    });
            });
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|p| {
                    !shown.response.rect.contains(p) && p.x > crate::widgets::nav::RAIL
                })
        });
        if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.menu_open = false;
        }
    }
}

/// The smallest window: wide enough that the Overview's reactor stays beside its readings, only
/// shrinking as the window narrows, never moving above them.
pub const MIN_SIZE: [f32; 2] = [660.0, 420.0];

/// The widest the page's column grows, in points.
const COLUMN: f32 = 1000.0;
/// The least space at each side of the column.
const MARGIN: f32 = 40.0;

/// The space at the left of the page's column and the column's width, for `width` of window
/// beside the menu: the column centred, at most [`COLUMN`] wide, at least [`MARGIN`] from each side.
fn column(width: f32) -> (f32, f32) {
    let column = (width - 2.0 * MARGIN).clamp(200.0, COLUMN);
    let side = ((width - column) / 2.0).max(MARGIN);
    (side, column)
}

/// How often Windows' theme is read again while FusionPC is open.
const THEME_READ: std::time::Duration = std::time::Duration::from_secs(2);

/// Puts `theme` on egui's own widgets and on the window's title bar, which Windows draws light
/// or dark as the window is told (otherwise as Windows' own setting, whatever FusionPC shows).
fn apply_theme(ctx: &egui::Context, theme: &Theme) {
    let (egui_theme, system) = if theme.dark_mode() {
        (egui::Theme::Dark, egui::SystemTheme::Dark)
    } else {
        (egui::Theme::Light, egui::SystemTheme::Light)
    };
    ctx.set_theme(egui_theme);
    ctx.set_visuals(if theme.dark_mode() {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    });
    ctx.all_styles_mut(|style| theme.apply_to(style));
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(system));
}

/// How far one notch of the wheel scrolls, in points: Windows' lines per notch (3 unless changed
/// in Mouse settings) at about a third of a hundred points each, as browsers and Windows' own
/// apps scroll.
fn wheel_points(lines: Option<u32>) -> f32 {
    lines.unwrap_or(3).clamp(1, 20) as f32 * 100.0 / 3.0
}

impl eframe::App for Shell {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::from(self.theme.window).to_array()
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        // With the log's times, how long the window took to open.
        static FIRST_FRAME: std::sync::Once = std::sync::Once::new();
        FIRST_FRAME.call_once(|| crate::applog::info("first frame drawn"));
        // While a frame is drawn the window answers nothing, its close button included: a
        // slow one goes in the log with its page, to be found and moved off this thread.
        let started = std::time::Instant::now();
        self.frame(ui);
        let took = started.elapsed();
        let page = self.page;
        if took >= SLOW_FRAME {
            crate::applog::info(&format!("slow frame: {} ms on {page}", took.as_millis()));
        }
    }
}

/// A frame that keeps the window from answering this long is noted in the log.
const SLOW_FRAME: std::time::Duration = std::time::Duration::from_millis(250);

impl Shell {
    fn frame(&mut self, ui: &mut Ui) {
        self.text.begin_frame();
        self.hold_close_while_busy(ui.ctx());
        crate::widgets::note_input(ui.ctx());
        self.remember_place(ui.ctx());
        self.follow_theme(ui.ctx());
        let t = self.theme;
        let before = self.page;
        let mut go_back = false;
        let can_go_back = self.back.can();
        // A narrow window folds the menu into a strip with Back and a menu button, so the page
        // keeps the room; the menu then opens over the page.
        let compact = folds_menu(ui.ctx().content_rect().width());
        if !compact {
            self.menu_open = false;
        }
        egui::Panel::left("nav")
            .exact_size(if compact {
                crate::widgets::nav::RAIL
            } else {
                crate::widgets::nav::WIDTH
            })
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(t.pane))
            .show(ui, |ui| {
                if compact {
                    ui.add_space(12.0);
                    ui.vertical_centered(|ui| {
                        use crate::widgets::nav::{BACK, MENU, rail_button};
                        let text = &mut self.text;
                        let back =
                            rail_button(ui, text, &t, BACK, "Back", "Back (Alt+Left)", can_go_back);
                        go_back |= back.clicked();
                        ui.add_space(8.0);
                        let label = if self.menu_open {
                            "Close navigation"
                        } else {
                            "Open navigation"
                        };
                        if rail_button(ui, text, &t, MENU, label, label, true).clicked() {
                            self.menu_open = !self.menu_open;
                        }
                    });
                    return;
                }
                let mut nav = Nav::new(&mut self.page, &mut self.expanded).dev(self.gallery);
                if self.needs_admin {
                    nav = nav.admin(&mut self.to_admin);
                }
                if self.self_update.update_available() {
                    nav = nav.badge("about", UPDATE_BADGE);
                }
                nav = nav.back(&mut go_back, can_go_back);
                nav.show(ui, &mut self.text, &t);
            });
        if compact && self.menu_open {
            self.menu_over_page(ui.ctx(), &t, &mut go_back, can_go_back);
        }
        self.self_update.poll();
        // WinGet's answer reaches Ignite even when Applications was left before it came.
        self.apps.take_in_answer();
        if let Some((asked, list)) = self.apps.take_fresh_updates() {
            self.overview.take_updates(list, asked);
        }
        // Keys and the mouse's back button go back too, but never from an open question.
        let asked = self.question.is_none() && crate::back::Back::asked(ui.ctx());
        // On Space the keys and the mouse go back a folder first, as in File Explorer.
        let asked = asked
            && !(self.page == "space"
                && self
                    .space
                    .as_mut()
                    .is_some_and(|page| page.step_folder(ui.ctx(), false)));
        if self.page == "space" && self.question.is_none() {
            let forward = ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowRight)
                    || i.pointer.button_pressed(egui::PointerButton::Extra2)
            });
            if forward && let Some(page) = self.space.as_mut() {
                page.step_folder(ui.ctx(), true);
            }
        }
        if (go_back || asked)
            && let Some(page) = self.back.take()
        {
            self.go_to(page);
        }
        self.back.saw(self.page);
        if self.page != before && before != "about" {
            self.previous = before;
        }
        if self.page != before {
            self.menu_open = false;
        }
        egui::CentralPanel::no_frame()
            .frame(Frame::new().fill(t.window))
            .show(ui, |ui| {
                let name = crate::menu::label_of(self.page)
                    .or_else(|| {
                        crate::menu::DEV
                            .iter()
                            .find(|p| p.tag == self.page)
                            .map(|p| p.label)
                    })
                    .unwrap_or("Overview");
                // The page sits in a centred column; its title stays put and only the body scrolls.
                let (side, column) = column(ui.available_width());
                ui.add_space(24.0);
                let mut chosen = None;
                let ink = Ink::new(t.text, t.window);
                let title = self.text.measure(ui.ctx(), name, Role::Title, ink, None).x;
                // The search box takes what the title leaves, up to its usual width; when that is
                // too little it goes under the title, so the title is never covered.
                let room = column - title - SEARCH_GAP;
                let beside = room >= SEARCH_NARROWEST;
                let sources = crate::search::Sources {
                    security: self.security.findings(),
                    junk: self.junk.rows(),
                    programs: self.apps.programs(),
                    here: self.page,
                };
                ui.horizontal(|ui| {
                    ui.add_space(side);
                    self.text.label(ui, name, Role::Title, ink, None);
                    if beside {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(side);
                            chosen = self.search.show(
                                ui,
                                &mut self.text,
                                &t,
                                &sources,
                                room.min(SEARCH_WIDTH),
                            );
                        });
                    }
                });
                if !beside {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add_space(side);
                        chosen = self.search.show(
                            ui,
                            &mut self.text,
                            &t,
                            &sources,
                            column.min(SEARCH_WIDTH),
                        );
                    });
                }
                if let Some(hit) = chosen {
                    self.open_hit(&hit);
                    match crate::widgets::highlight::title_of(&hit.label) {
                        Some(title) => crate::widgets::highlight::choose(ui.ctx(), title),
                        None => crate::widgets::highlight::clear(ui.ctx()),
                    }
                }
                ui.add_space(16.0);
                // The page's top panel stays here; the page hands its list to
                // `widgets::body`, which scrolls from there to the window's bottom.
                let area = ui.available_rect_before_wrap();
                crate::widgets::set_frame(
                    ui.ctx(),
                    crate::widgets::PageFrame {
                        left: area.left(),
                        right: area.right(),
                        bottom: area.bottom(),
                        side,
                        column,
                        page: self.page,
                    },
                );
                {
                    ui.horizontal(|ui| {
                        ui.add_space(side);
                        ui.vertical(|ui| {
                            ui.set_width(column);
                            if self.page == "home" {
                                let t = self.theme;
                                let notice = self.self_update.notice();
                                let asked = crate::widgets::body(ui, |ui| {
                                    self.overview.show(ui, &mut self.text, &t, notice)
                                });
                                match asked {
                                    Some(crate::overview::Action::Open(tag)) => {
                                        self.go_to(tag);
                                    }
                                    Some(crate::overview::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    Some(crate::overview::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Ignite;
                                    }
                                    Some(crate::overview::Action::AskPutBack(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::PutBack;
                                    }
                                    Some(crate::overview::Action::AskErrands(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Errands;
                                    }
                                    None => {}
                                }
                            } else if self.page == "apps" {
                                let t = self.theme;
                                self.apps.set_dialog_open(self.question.is_some());
                                self.apps.set_own_update(self.self_update.notice());
                                let shown = self.apps.show(ui, &mut self.text, &t);
                                if self.apps.take_asked_updates() {
                                    self.self_update.check_now(ui.ctx());
                                }
                                match shown {
                                    Some(crate::apps::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Uninstall;
                                    }
                                    Some(crate::apps::Action::AskUpdate(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Update;
                                    }
                                    Some(crate::apps::Action::AskInstall(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Install;
                                    }
                                    Some(crate::apps::Action::Details(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::ProgramDetails;
                                    }
                                    Some(crate::apps::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    Some(crate::apps::Action::AskLeftovers(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Leftovers;
                                    }
                                    Some(crate::apps::Action::OpenAbout) => {
                                        self.go_to("about");
                                    }
                                    None => {}
                                }
                            } else if self.page == "startup" {
                                let t = self.theme;
                                let (action, changed) = self.startup.show(ui, &mut self.text, &t);
                                match action {
                                    Some(crate::startup::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Startup;
                                    }
                                    Some(crate::startup::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    None => {}
                                }
                                if changed {
                                    self.overview.check(ui.ctx());
                                }
                            } else if self.page == "optimizations" || self.page == "taskbar" {
                                let t = self.theme;
                                let group = (self.page == "taskbar")
                                    .then_some(crate::optimizations::TASKBAR_GROUP);
                                let (action, changed) =
                                    self.optimizations.show(ui, &mut self.text, &t, group);
                                match action {
                                    Some(crate::optimizations::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    Some(crate::optimizations::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Bundle;
                                    }
                                    Some(crate::optimizations::Action::Members(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::BundleMembers;
                                    }
                                    Some(crate::optimizations::Action::Details(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Notice;
                                    }
                                    None => {}
                                }
                                if changed {
                                    self.overview.check(ui.ctx());
                                }
                            } else if self.page == "contextmenu" {
                                let t = self.theme;
                                if let Some(crate::contextmenu::Action::RunAsAdmin) =
                                    self.context_menu.show(ui, &mut self.text, &t)
                                {
                                    self.to_admin = true;
                                }
                            } else if self.page == "extensions" {
                                let t = self.theme;
                                let (asked, changed) = self.extensions.show(ui, &mut self.text, &t);
                                if let Some(q) = asked {
                                    self.question = Some(q);
                                    self.asked_by = Asker::Extensions;
                                }
                                if changed {
                                    self.overview.check(ui.ctx());
                                }
                            } else if self.page == "exclusions" {
                                let t = self.theme;
                                // Read when the page opens, so a change from the command line shows.
                                self.exclusions.get_or_insert_with(Default::default).show(
                                    ui,
                                    &mut self.text,
                                    &t,
                                );
                            } else if self.page == "history" {
                                let t = self.theme;
                                if let Some(crate::activity::Action::Ask(q)) =
                                    self.activity.show(ui, &mut self.text, &t)
                                {
                                    self.question = Some(q);
                                    self.asked_by = Asker::ClearRuns;
                                }
                            } else if self.page == "restore" {
                                let t = self.theme;
                                match self.restore.show(ui, &mut self.text, &t) {
                                    Some(crate::restore::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::RemoveRestorePoint;
                                    }
                                    Some(crate::restore::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    None => {}
                                }
                            } else if self.page == "files" {
                                let t = self.theme;
                                if let Some(crate::files::Action::Ask(q)) =
                                    self.files.show(ui, &mut self.text, &t)
                                {
                                    self.question = Some(q);
                                    self.asked_by = Asker::RemoveForGood;
                                }
                            } else if self.page == "help" {
                                let t = self.theme;
                                if let Some(tag) = self.help.show(ui, &mut self.text, &t) {
                                    self.page = tag;
                                    for group in start_groups(tag) {
                                        if !self.expanded.contains(&group) {
                                            self.expanded.push(group);
                                        }
                                    }
                                }
                            } else if self.page == "rules" {
                                let t = self.theme;
                                let rules = self.rules.get_or_insert_with(Default::default);
                                if let Some(crate::rules::Action::Ask(q)) =
                                    rules.show(ui, &mut self.text, &t)
                                {
                                    self.question = Some(q);
                                    self.asked_by = Asker::RemoveRule;
                                }
                            } else if self.page == "schedule" {
                                let t = self.theme;
                                let page = self.schedule.get_or_insert_with(Default::default);
                                match page.show(ui, &mut self.text, &t) {
                                    Some(crate::schedule::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::CareOff;
                                    }
                                    Some(crate::schedule::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    None => {}
                                }
                            } else if self.page == "drivers" {
                                let t = self.theme;
                                let page = self.drivers.get_or_insert_with(Default::default);
                                match page.show(ui, &mut self.text, &t) {
                                    Some(crate::drivers::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::RestoreDrivers;
                                    }
                                    Some(crate::drivers::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    None => {}
                                }
                            } else if self.page == "repair" {
                                let t = self.theme;
                                match self.repair.show(ui, &mut self.text, &t) {
                                    Some(crate::repair::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Repair;
                                    }
                                    Some(crate::repair::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    None => {}
                                }
                            } else if self.page == "privacy" {
                                let t = self.theme;
                                let (action, changed) = self.traces.show(ui, &mut self.text, &t);
                                if let Some(crate::traces::Action::Ask(q)) = action {
                                    self.question = Some(q);
                                    self.asked_by = Asker::ClearTraces;
                                }
                                if changed {
                                    self.overview.check(ui.ctx());
                                }
                            } else if self.page == "registry" {
                                let t = self.theme;
                                let page = self.registry.get_or_insert_with(Default::default);
                                let (action, changed) = page.show(ui, &mut self.text, &t);
                                match action {
                                    Some(crate::registry::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Registry;
                                    }
                                    Some(crate::registry::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    None => {}
                                }
                                if changed {
                                    self.overview.check(ui.ctx());
                                }
                            } else if self.page == "security" {
                                let t = self.theme;
                                match self.security.show(ui, &mut self.text, &t) {
                                    Some(crate::security::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Security;
                                    }
                                    Some(crate::security::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    Some(crate::security::Action::Catalog) => {
                                        self.page = "apps";
                                        self.apps.open_tab(crate::apps::CATALOG);
                                    }
                                    None => {}
                                }
                            } else if self.page == "disk" {
                                let t = self.theme;
                                match self.disk.show(ui, &mut self.text, &t) {
                                    Some(crate::disk::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Wipe;
                                    }
                                    Some(crate::disk::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    None => {}
                                }
                            } else if self.page == "space" {
                                let t = self.theme;
                                let page = self.space.get_or_insert_with(Default::default);
                                match page.show(ui, &mut self.text, &t) {
                                    Some(crate::space::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::RecycleBig;
                                    }
                                    Some(crate::space::Action::RunAsAdmin) => {
                                        self.to_admin = true;
                                    }
                                    None => {}
                                }
                            } else if self.page == "duplicates" {
                                let t = self.theme;
                                if let Some(crate::duplicates::Action::Ask(q)) =
                                    self.duplicates.show(ui, &mut self.text, &t)
                                {
                                    self.question = Some(q);
                                    self.asked_by = Asker::Duplicates;
                                }
                            } else if self.page == "about" {
                                let t = self.theme;
                                match self
                                    .about
                                    .show(ui, &mut self.text, &t, &mut self.self_update)
                                {
                                    Some(crate::about::Action::Update(
                                        crate::selfupdate::Action::Ask(q),
                                    )) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::RemoveOldCopies;
                                    }
                                    Some(crate::about::Action::Report) => {
                                        self.question =
                                            Some(crate::problem::question(self.previous));
                                        self.problem_seen = (String::new(), false);
                                        self.asked_by = Asker::Problem;
                                    }
                                    None => {}
                                }
                            } else if self.page == "power" {
                                let t = self.theme;
                                self.power.show(ui, &mut self.text, &t);
                            } else if self.page == "cleanup" {
                                let t = self.theme;
                                let (action, cleaned) = self.junk.show(ui, &mut self.text, &t);
                                match action {
                                    Some(crate::junk::Action::Ask(q)) => {
                                        self.question = Some(q);
                                        self.asked_by = Asker::Junk;
                                    }
                                    Some(crate::junk::Action::RunAsAdmin) => self.to_admin = true,
                                    None => {}
                                }
                                if cleaned {
                                    self.overview.check(ui.ctx());
                                }
                            } else if self.gallery && self.page == "foundations" {
                                crate::widgets::body(ui, |ui| self.foundations(ui));
                            } else if self.gallery && self.page == "gallery" {
                                crate::widgets::body(ui, |ui| self.gallery_page(ui));
                            } else {
                                self.text.label(
                                    ui,
                                    "This page is not available.",
                                    Role::Body,
                                    Ink::new(t.secondary, t.window),
                                    None,
                                );
                            }
                        });
                    });
                }
            });
        if std::mem::take(&mut self.to_admin) {
            self.run_as_admin(ui.ctx());
        }
        self.ask(ui.ctx());
    }
}

impl Shell {
    /// Follows Windows when its theme (light, dark, high contrast or the accent colour) changes
    /// while FusionPC is open, reading it every couple of seconds.
    fn follow_theme(&mut self, ctx: &egui::Context) {
        if self.theme_read.elapsed() >= THEME_READ {
            self.theme_read = std::time::Instant::now();
            let now = Theme::from_windows();
            if now != self.theme {
                self.theme = now;
                apply_theme(ctx, &now);
            }
        }
        ctx.request_repaint_after(THEME_READ);
    }

    /// What the pages are doing that closing would cut short, each once.
    fn running_now(&self) -> Vec<&'static str> {
        let mut all = vec![
            self.overview.running_now(),
            self.junk.running_now(),
            self.apps.running_now(),
            self.startup.running_now(),
            self.disk.running_now(),
            self.duplicates.running_now(),
            self.files.running_now(),
            self.power.running_now(),
            self.restore.running_now(),
            self.security.running_now(),
            self.self_update.running_now(),
            self.drivers.as_ref().and_then(|page| page.running_now()),
            self.registry.as_ref().and_then(|page| page.running_now()),
            self.schedule.as_ref().and_then(|page| page.running_now()),
            self.space.as_ref().and_then(|page| page.running_now()),
        ];
        let mut said = Vec::new();
        for work in all.drain(..).flatten() {
            if !said.contains(&work) {
                said.push(work);
            }
        }
        said
    }

    /// Keeps the window open when it is asked to close while something still runs (installing,
    /// cleaning, Ignite, an update), and asks first; "Close anyway" closes it.
    fn hold_close_while_busy(&mut self, ctx: &egui::Context) {
        if self.close_anyway || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let running = self.running_now();
        if running.is_empty() {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        if self.question.is_none() || self.asked_by != Asker::CloseWhileBusy {
            self.question = Some(close_question(&running));
            self.asked_by = Asker::CloseWhileBusy;
        }
    }

    /// Starts FusionPC again as administrator on the page that is open, and closes this copy
    /// once Windows has started it. A no at Windows' prompt leaves everything as it was.
    fn run_as_admin(&mut self, ctx: &egui::Context) {
        let arguments = fusionpc_core::elevation::arguments_for(self.page);
        match fusionpc_win::relaunch_elevated(&arguments) {
            Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(_) => {
                let mut notice = Question::new(
                    "FusionPC stays as it was",
                    vec![
                        "Windows did not start it as administrator, so nothing changed. Pages that need administrator rights still say so."
                            .to_string(),
                    ],
                    "",
                );
                notice.yes = None;
                self.question = Some(notice);
                self.asked_by = Asker::Notice;
            }
        }
    }
}

impl Shell {
    /// Opens the page a search hit belongs to, with its group opened, and its tab for one of
    /// Applications.
    /// Opens a page by its tag (the WinUI app's names are understood), opening its menu group.
    fn go_to(&mut self, tag: &str) {
        self.page = crate::menu::chosen_static(tag);
        // A link to an app page that became a tab of Applications opens that tab.
        if let Some(tab) = crate::menu::apps_tab(tag) {
            self.apps.open_tab(tab);
        }
        for group in start_groups(self.page) {
            if !self.expanded.contains(&group) {
                self.expanded.push(group);
            }
        }
    }

    fn open_hit(&mut self, hit: &fusionpc_core::search::Hit) {
        self.go_to(hit.page);
        if let Some(tab) = hit
            .setting
            .as_deref()
            .and_then(|s| s.strip_prefix("tab:"))
            .and_then(|n| n.parse().ok())
        {
            self.apps.open_tab(tab);
        }
    }
}

/// The page to open: the one "Run as administrator" was pressed on, for the copy it started;
/// else Foundations with the gallery, else the Overview.
/// The search box's usual width beside a page's title, the least it may shrink to there, and
/// the room kept between them.
const SEARCH_WIDTH: f32 = 360.0;
const SEARCH_NARROWEST: f32 = 220.0;
const SEARCH_GAP: f32 = 24.0;

fn start_page(gallery: bool) -> &'static str {
    let arguments: Vec<String> = std::env::args().collect();
    // For looking at one page in a debug build: FUSIONPC_PAGE=<menu tag>.
    let looking = if cfg!(debug_assertions) {
        std::env::var("FUSIONPC_PAGE").ok()
    } else {
        None
    };
    let asked = fusionpc_core::elevation::page_after_elevation(&arguments).or(looking);
    let known = asked.and_then(|tag| {
        crate::menu::pages()
            .into_iter()
            .find(|p| p.tag == tag)
            .map(|p| p.tag)
    });
    known.unwrap_or(if gallery { "foundations" } else { "home" })
}

/// The groups to open so `page` shows in the menu.
fn start_groups(page: &str) -> Vec<&'static str> {
    crate::menu::GROUPS
        .iter()
        .filter(|g| crate::menu::holds(g, page))
        .map(|g| g.tag)
        .collect()
}

fn from_saved(w: SavedWindow) -> Placement {
    Placement {
        x: w.x,
        y: w.y,
        width: w.width,
        height: w.height,
        maximized: w.maximized,
    }
}

fn to_saved(p: Placement) -> SavedWindow {
    SavedWindow {
        x: p.x,
        y: p.y,
        width: p.width,
        height: p.height,
        maximized: p.maximized,
    }
}

/// How long egui's fades (a drop-down list appearing) take: none when Windows' animation effects
/// are off, as Windows' own menus then appear at once; otherwise Windows 11's quick 83 ms, not
/// egui's 200 ms, which felt slow.
fn animation_time(windows_animates: bool) -> f32 {
    if windows_animates { 0.083 } else { 0.0 }
}

/// The window's handle, for the title bar and the window's place.
fn window_handle(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{animation_time, close_question, folds_menu, start_groups};

    #[test]
    fn closing_while_busy_names_what_runs_and_keeps_cancel_the_default() {
        let one = close_question(&["installing apps"]);
        assert_eq!(one.title, "Close FusionPC?");
        assert_eq!(one.lines[0], "FusionPC is still installing apps.");
        assert_eq!(one.yes.as_deref(), Some("Close anyway"));
        assert!(one.final_step, "Enter must not close");
        let two = close_question(&["running Ignite", "cleaning junk files", "updating apps"]);
        assert_eq!(
            two.lines[0],
            "FusionPC is still running Ignite, cleaning junk files and updating apps."
        );
    }

    #[test]
    fn the_menu_folds_only_in_a_narrow_window() {
        // FusionPC's usual window keeps the full menu; its narrowest folds it.
        assert!(!folds_menu(1100.0));
        assert!(folds_menu(super::MIN_SIZE[0]));
    }

    #[test]
    fn every_window_keeps_the_reactor_beside_its_readings() {
        // Every width from the smallest, with the menu folded or not as it would be: the column
        // beside the menu, less the reactor card's margins and a scroll bar. Just above the fold
        // the full menu leaves the page less room than the strip does just below it.
        use crate::widgets::nav::{RAIL, WIDTH};
        for window in (super::MIN_SIZE[0] as u32)..=2400 {
            let window = window as f32;
            let menu = if folds_menu(window) { RAIL } else { WIDTH };
            let (_, column) = super::column(window - menu);
            let room = column - 2.0 * 24.0 - 16.0;
            assert!(
                crate::overview::reactor_layout(room).0,
                "window {window}, room {room}"
            );
        }
    }

    #[test]
    fn the_page_column_is_centred_and_keeps_its_margins() {
        let (side, column) = super::column(1600.0);
        assert_eq!(column, super::COLUMN);
        assert_eq!(side, 300.0);
        assert_eq!(side * 2.0 + column, 1600.0);
        let (side, column) = super::column(800.0);
        assert_eq!((side, column), (40.0, 720.0));
        let (side, _) = super::column(100.0);
        assert_eq!(side, super::MARGIN);
    }

    #[test]
    fn a_wheel_notch_follows_windows_lines_per_notch() {
        assert_eq!(super::wheel_points(Some(3)), 100.0);
        assert_eq!(super::wheel_points(None), 100.0);
        assert!(super::wheel_points(Some(6)) > super::wheel_points(Some(3)));
        assert_eq!(super::wheel_points(Some(0)), super::wheel_points(Some(1)));
    }

    #[test]
    fn the_page_asked_for_opens_with_its_group() {
        assert_eq!(start_groups("startup"), ["group-speed"]);
        assert!(start_groups("home").is_empty());
        assert!(start_groups("nowhere").is_empty());
    }

    #[test]
    fn fades_follow_windows_and_stay_quick() {
        assert_eq!(animation_time(false), 0.0);
        assert!(animation_time(true) > 0.0 && animation_time(true) < 0.1);
    }
}
