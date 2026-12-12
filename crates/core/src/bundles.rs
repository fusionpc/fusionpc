//! Bundles: several optimizations applied or taken back together. The catalog's presets, plus
//! "Windows defaults", which switches every optimization off. Nothing changes until a plan has
//! been shown and confirmed; each change saves what it replaces first (see [`crate::tweaks`]).

use std::path::Path;

use crate::registry::Registry;
use crate::tweaks::{self, Preset, State, Tweak};

/// What a bundle does when it is pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Switch on what the bundle lists.
    Apply,
    /// Switch off what the bundle lists, putting each setting back.
    Undo,
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Preset(&'static Preset),
    /// Every optimization, switched off.
    Defaults,
}

#[derive(Clone, Copy, Debug)]
pub struct Bundle {
    kind: Kind,
}

impl Bundle {
    pub fn name(&self) -> &'static str {
        match self.kind {
            Kind::Preset(preset) => preset.name,
            Kind::Defaults => "Windows defaults",
        }
    }

    pub fn description(&self) -> &'static str {
        match self.kind {
            Kind::Preset(preset) => preset.description,
            Kind::Defaults => {
                "Switches every optimization off: back to what was there before FusionPC, or to \
                 Windows' own setting where FusionPC never changed it."
            }
        }
    }

    /// The Segoe Fluent Icons glyph on the bundle's card.
    pub fn glyph(&self) -> &'static str {
        match self.kind {
            Kind::Preset(preset) => match preset.id {
                "quieter-windows" => "\u{E74F}",
                "faster-desktop" => "\u{E945}",
                "privacy-first" => "\u{E72E}",
                "tidy-explorer" => "\u{E8B7}",
                "no-ai" => "\u{E99A}",
                "gaming" => "\u{E7FC}",
                _ => "\u{E713}",
            },
            Kind::Defaults => "\u{E777}",
        }
    }

    /// Windows defaults only goes one way.
    pub fn can_apply(&self) -> bool {
        matches!(self.kind, Kind::Preset(_))
    }

    /// The optimizations this bundle is about that fit this Windows build.
    fn members(&self, build: Option<u32>) -> Vec<&'static Tweak> {
        match self.kind {
            Kind::Preset(preset) => preset
                .tweaks
                .iter()
                .filter_map(|id| tweaks::find(id))
                .filter(|tweak| tweak.fits(build))
                .collect(),
            Kind::Defaults => tweaks::available(build),
        }
    }
}

/// Every preset in the catalog, then Windows defaults.
pub fn all() -> Vec<Bundle> {
    let mut bundles: Vec<Bundle> = tweaks::presets()
        .iter()
        .map(|preset| Bundle {
            kind: Kind::Preset(preset),
        })
        .collect();
    bundles.push(Bundle {
        kind: Kind::Defaults,
    });
    bundles
}

/// How many of a bundle's optimizations are on, out of how many fit this PC. `states` is the id and
/// state of every optimization that fits, as the Optimizations page already holds them.
pub fn counts_in(
    bundle: &Bundle,
    states: impl Iterator<Item = (&'static str, State)>,
) -> (usize, usize) {
    let mut counts = (0, 0);
    for (id, state) in states {
        let member = match bundle.kind {
            Kind::Preset(preset) => preset.tweaks.contains(&id),
            Kind::Defaults => true,
        };
        if member {
            counts.1 += 1;
            if state == State::On {
                counts.0 += 1;
            }
        }
    }
    counts
}

/// What pressing a bundle would do on this PC: what changes, and what it has to leave alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Ids of the optimizations that would change.
    pub change: Vec<&'static str>,
    /// Names that would change, for the person to read.
    pub names: Vec<&'static str>,
    /// Name and why it is left alone.
    pub skip: Vec<(&'static str, &'static str)>,
}

pub fn plan(
    bundle: &Bundle,
    action: Action,
    reg: &dyn Registry,
    build: Option<u32>,
    elevated: bool,
) -> Plan {
    let mut plan = Plan::default();
    // Run as another account, the person's own settings are that account's: left alone.
    let machine_only = crate::elevation::current().machine_only();
    for tweak in bundle.members(build) {
        if machine_only
            && tweak
                .changes
                .iter()
                .any(|c| c.hive == crate::registry::Hive::CurrentUser)
        {
            plan.skip.push((
                tweak.name,
                "a setting of your own, and FusionPC runs as another account",
            ));
            continue;
        }
        let state = tweaks::state(reg, tweak);
        // Already how the bundle wants it: nothing to do, and nothing to explain.
        let already = match action {
            Action::Apply => state == State::On,
            Action::Undo => state == State::Off,
        };
        if already {
            continue;
        }
        if tweak.needs_admin && !elevated {
            plan.skip.push((tweak.name, "needs administrator rights"));
        } else if action == Action::Apply && tweak.needs_activation && !tweaks::activated() {
            plan.skip.push((tweak.name, "needs an activated Windows"));
        } else {
            plan.change.push(tweak.id);
            plan.names.push(tweak.name);
        }
    }
    plan
}

/// What happened when a plan was carried out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub changed: usize,
    /// Name and what went wrong.
    pub failed: Vec<(&'static str, String)>,
    /// Names of the changed optimizations that only show after a sign-out or restart.
    pub restart: Vec<&'static str>,
}

/// Carries out a plan one optimization at a time; one that fails does not stop the others.
pub fn run(plan: &Plan, action: Action, reg: &dyn Registry, undo_dir: &Path) -> Outcome {
    let mut outcome = Outcome::default();
    for id in &plan.change {
        let Some(tweak) = tweaks::find(id) else {
            continue;
        };
        let result = match action {
            Action::Apply => tweaks::apply(reg, tweak, undo_dir),
            Action::Undo => tweaks::revert(reg, tweak, undo_dir),
        };
        match result {
            Ok(()) => {
                outcome.changed += 1;
                if crate::optimizations::needs_restart(tweak.note) {
                    outcome.restart.push(tweak.name);
                }
            }
            Err(error) => outcome.failed.push((tweak.name, error.to_string())),
        }
    }
    outcome
}

/// The sentence shown after a bundle ran.
pub fn summary(bundle: &Bundle, outcome: &Outcome) -> String {
    let mut line = format!("{}: {} changed", bundle.name(), outcome.changed);
    if !outcome.failed.is_empty() {
        line.push_str(&format!(", {} could not be changed", outcome.failed.len()));
    }
    line.push('.');
    if !outcome.restart.is_empty() {
        line.push_str(&format!(
            " Sign out and back in to finish: {}.",
            names_line(&outcome.restart)
        ));
    }
    line
}

/// A bundle waiting for the person to confirm, with the plan that was shown to them.
#[derive(Clone, Debug)]
pub struct Prompt {
    pub bundle: usize,
    pub action: Action,
    pub plan: Plan,
}

pub fn verb(bundle: &Bundle, action: Action) -> &'static str {
    match (bundle.kind, action) {
        (Kind::Defaults, _) => "Restore",
        (_, Action::Apply) => "Apply",
        (_, Action::Undo) => "Undo",
    }
}

/// The first few names, then how many more, so a long list stays readable.
pub fn names_line(names: &[&str]) -> String {
    const SHOWN: usize = 10;
    let mut line = names
        .iter()
        .take(SHOWN)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > SHOWN {
        line.push_str(&format!(" and {} more", names.len() - SHOWN));
    }
    line
}

/// The question and what it would do, line by line.
pub fn prompt_lines(bundle: &Bundle, prompt: &Prompt) -> (String, Vec<String>) {
    let title = format!("{} {}?", verb(bundle, prompt.action), bundle.name());
    let mut lines = Vec::new();
    if prompt.plan.names.is_empty() {
        lines.push("Nothing would change.".to_string());
    } else {
        let what = match prompt.action {
            Action::Apply => "switched on",
            Action::Undo => "switched off",
        };
        lines.push(format!(
            "{} will be {what}: {}.",
            prompt.plan.names.len(),
            names_line(&prompt.plan.names)
        ));
        lines.push(
            "FusionPC keeps what each one replaces, so you can switch them back.".to_string(),
        );
    }
    let restart: Vec<&str> = prompt
        .plan
        .change
        .iter()
        .filter_map(|id| tweaks::find(id))
        .filter(|tweak| crate::optimizations::needs_restart(tweak.note))
        .map(|tweak| tweak.name)
        .collect();
    if !restart.is_empty() {
        lines.push(format!(
            "You will need to sign out and back in to see: {}.",
            names_line(&restart)
        ));
    }
    if !prompt.plan.skip.is_empty() {
        let skipped: Vec<String> = prompt
            .plan
            .skip
            .iter()
            .map(|(name, why)| format!("{name} ({why})"))
            .collect();
        lines.push(format!("Left alone: {}.", skipped.join(", ")));
    }
    (title, lines)
}

/// Which buttons a bundle shows: a preset switches on only while something in it is off, and
/// Undo only once something is on; Windows defaults has only its Restore, always shown.
pub fn shown_actions(can_apply: bool, on: usize, total: usize) -> Vec<Action> {
    if !can_apply {
        return vec![Action::Undo];
    }
    let mut actions = Vec::new();
    if on < total {
        actions.push(Action::Apply);
    }
    if on > 0 {
        actions.push(Action::Undo);
    }
    actions
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::io;
    use std::path::PathBuf;

    use crate::registry::{Hive, Value, View};

    use super::*;

    #[test]
    fn a_bundle_offers_only_the_buttons_that_do_something() {
        assert_eq!(shown_actions(true, 0, 6), [Action::Apply]);
        assert_eq!(shown_actions(true, 3, 6), [Action::Apply, Action::Undo]);
        assert_eq!(shown_actions(true, 6, 6), [Action::Undo]);
        // Windows defaults always shows its Restore (greyed while nothing is on).
        assert_eq!(shown_actions(false, 0, 92), [Action::Undo]);
        assert_eq!(shown_actions(false, 51, 92), [Action::Undo]);
    }

    /// A registry that lives in memory, so no test touches the real one. It can be told to refuse.
    #[derive(Default)]
    struct Memory {
        values: RefCell<HashMap<(String, String), Value>>,
        refuse: bool,
    }

    impl Registry for Memory {
        fn subkeys(&self, _: Hive, _: View, _: &str) -> io::Result<Vec<String>> {
            Ok(Vec::new())
        }
        fn values(&self, _: Hive, _: View, _: &str) -> io::Result<Vec<(String, Value)>> {
            Ok(Vec::new())
        }
        fn get(&self, _: Hive, _: View, path: &str, name: &str) -> io::Result<Option<Value>> {
            let key = (path.to_string(), name.to_string());
            Ok(self.values.borrow().get(&key).cloned())
        }
        fn set(&self, _: Hive, _: View, path: &str, name: &str, value: &Value) -> io::Result<()> {
            if self.refuse {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            let key = (path.to_string(), name.to_string());
            self.values.borrow_mut().insert(key, value.clone());
            Ok(())
        }
        fn delete_value(&self, _: Hive, _: View, path: &str, name: &str) -> io::Result<()> {
            let key = (path.to_string(), name.to_string());
            self.values.borrow_mut().remove(&key);
            Ok(())
        }
        fn delete_key(&self, _: Hive, _: View, _: &str) -> io::Result<()> {
            Ok(())
        }
    }

    fn undo_dir(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        // The time makes it new: a process id comes back on Windows, with what an earlier run left.
        std::env::temp_dir().join(format!(
            "fusionpc-bundles-{}-{stamp}-{name}",
            std::process::id()
        ))
    }

    /// The states the Optimizations page would hold for this build.
    fn states(reg: &dyn Registry, build: Option<u32>) -> Vec<(&'static str, State)> {
        tweaks::available(build)
            .into_iter()
            .map(|tweak| (tweak.id, tweaks::state(reg, tweak)))
            .collect()
    }

    fn counts(bundle: &Bundle, reg: &dyn Registry, build: Option<u32>) -> (usize, usize) {
        counts_in(bundle, states(reg, build).into_iter())
    }

    fn bundle(id: &str) -> Bundle {
        all()
            .into_iter()
            .find(|b| match b.kind {
                Kind::Preset(preset) => preset.id == id,
                Kind::Defaults => id == "defaults",
            })
            .expect("bundle exists")
    }

    #[test]
    fn the_catalogs_presets_come_first_and_windows_defaults_last() {
        let bundles = all();
        assert_eq!(bundles.len(), tweaks::presets().len() + 1);
        assert_eq!(bundles.last().map(Bundle::name), Some("Windows defaults"));
        assert!(bundles.last().is_some_and(|b| !b.can_apply()));
        assert!(bundles[0].can_apply());
    }

    #[test]
    fn applying_then_undoing_a_bundle_switches_its_members_on_and_off_again() {
        let reg = Memory::default();
        let dir = undo_dir("round-trip");
        let faster = bundle("faster-desktop");
        let (on_before, total) = counts(&faster, &reg, Some(26_200));
        assert_eq!(on_before, 0);
        assert!(total > 0);

        let apply = plan(&faster, Action::Apply, &reg, Some(26_200), true);
        assert_eq!(apply.change.len(), total);
        assert!(apply.skip.is_empty());
        let outcome = run(&apply, Action::Apply, &reg, &dir);
        assert_eq!(outcome.changed, total);
        assert!(outcome.failed.is_empty());
        assert_eq!(counts(&faster, &reg, Some(26_200)).0, total);
        // Nothing is left to apply the second time.
        assert!(
            plan(&faster, Action::Apply, &reg, Some(26_200), true)
                .change
                .is_empty()
        );

        let undo = plan(&faster, Action::Undo, &reg, Some(26_200), true);
        assert_eq!(undo.change.len(), total);
        run(&undo, Action::Undo, &reg, &dir);
        assert_eq!(counts(&faster, &reg, Some(26_200)).0, 0);
        assert!(
            reg.values.borrow().is_empty(),
            "nothing was there before, so nothing is left"
        );
    }

    #[test]
    fn settings_that_need_administrator_rights_are_left_out_and_explained() {
        let reg = Memory::default();
        let privacy = bundle("privacy-first");
        let without = plan(&privacy, Action::Apply, &reg, Some(26_200), false);
        let with = plan(&privacy, Action::Apply, &reg, Some(26_200), true);
        assert!(
            !without.skip.is_empty(),
            "this bundle has settings that need administrator rights"
        );
        assert!(
            without
                .skip
                .iter()
                .all(|(_, why)| *why == "needs administrator rights")
        );
        assert_eq!(without.change.len() + without.skip.len(), with.change.len());
    }

    #[test]
    fn windows_defaults_switches_off_whatever_is_on_and_nothing_else() {
        let reg = Memory::default();
        let dir = undo_dir("defaults");
        let defaults = bundle("defaults");
        // Nothing is on, so there is nothing to do.
        assert!(
            plan(&defaults, Action::Undo, &reg, Some(26_200), true)
                .change
                .is_empty()
        );
        // Switch two on by hand, then restore.
        for id in ["show-file-extensions", "no-transparency"] {
            let tweak = tweaks::find(id).expect("tweak");
            tweaks::apply(&reg, tweak, &dir).expect("apply");
        }
        let restore = plan(&defaults, Action::Undo, &reg, Some(26_200), true);
        assert_eq!(restore.names.len(), 2);
        let outcome = run(&restore, Action::Undo, &reg, &dir);
        assert_eq!(outcome.changed, 2);
        assert!(reg.values.borrow().is_empty());
    }

    #[test]
    fn a_refused_change_is_reported_and_the_others_still_run() {
        let reg = Memory {
            refuse: true,
            ..Memory::default()
        };
        let faster = bundle("faster-desktop");
        let apply = plan(&faster, Action::Apply, &reg, Some(26_200), true);
        let outcome = run(&apply, Action::Apply, &reg, &undo_dir("refused"));
        assert_eq!(outcome.changed, 0);
        assert_eq!(outcome.failed.len(), apply.change.len());
        assert!(summary(&faster, &outcome).contains("could not be changed"));
    }

    #[test]
    fn the_confirmation_names_what_changes_and_what_is_left_alone() {
        let reg = Memory::default();
        let privacy = bundle("privacy-first");
        let plan = plan(&privacy, Action::Apply, &reg, Some(26_200), false);
        let prompt = Prompt {
            bundle: 0,
            action: Action::Apply,
            plan,
        };
        let (title, lines) = prompt_lines(&privacy, &prompt);
        assert_eq!(title, "Apply Privacy first?");
        assert!(lines[0].contains("will be switched on"));
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("Left alone:") && l.contains("administrator"))
        );

        let nothing = Prompt {
            bundle: 0,
            action: Action::Undo,
            plan: Plan::default(),
        };
        assert_eq!(
            prompt_lines(&privacy, &nothing).1,
            ["Nothing would change."]
        );
        assert_eq!(verb(&bundle("defaults"), Action::Undo), "Restore");
        assert_eq!(verb(&privacy, Action::Undo), "Undo");
    }

    #[test]
    fn a_long_list_of_names_is_cut_after_ten() {
        let names: Vec<&str> = (0..13).map(|_| "x").collect();
        assert!(names_line(&names).ends_with("and 3 more"));
        assert_eq!(names_line(&["a", "b"]), "a, b");
    }

    #[test]
    fn the_summary_says_how_many_changed() {
        let faster = bundle("faster-desktop");
        let outcome = Outcome {
            changed: 5,
            failed: Vec::new(),
            restart: vec!["Visual effects for speed"],
        };
        assert_eq!(
            summary(&faster, &outcome),
            "Faster desktop: 5 changed. Sign out and back in to finish: Visual effects for speed."
        );
        let plain = Outcome {
            changed: 2,
            ..Outcome::default()
        };
        assert_eq!(summary(&faster, &plain), "Faster desktop: 2 changed.");
    }
}
