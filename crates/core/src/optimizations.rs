//! The Optimizations page's list: the small, reversible Windows settings FusionPC knows about
//! ([`crate::tweaks`]), where each one stands on this PC, and switching one, which saves what it
//! replaces first.

use std::path::Path;

use crate::registry::{Registry, SystemRegistry};
use crate::tweaks::{self, Risk, State, Tweak};

/// One optimization and whether it is switched on here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The id in `config/tweaks.json`, which is how the tweak is found again to switch it.
    pub id: &'static str,
    /// Why the last attempt to switch it failed.
    pub error: Option<String>,
    pub name: String,
    pub description: String,
    /// What the person gives up, when there is something to know.
    pub note: Option<String>,
    pub group: String,
    /// How much it can cost the person.
    pub risk: Risk,
    pub state: State,
    pub needs_admin: bool,
    /// Switched just now, and its note says it only shows after a restart or a sign-out.
    pub restart_pending: bool,
    /// How it was when FusionPC opened. Switched back to this, nothing is waiting for a restart.
    pub started_as: State,
    /// A setting of the person's own while FusionPC runs as another account
    /// (`crate::elevation`): what the registry holds is that account's, so it is neither
    /// shown nor changed.
    pub elsewhere: bool,
    /// Windows locks it until it is activated, and it is not: it cannot be switched on (off still
    /// works, putting back what was there). Asked of Windows each time the page reads the list.
    pub locked: bool,
}

/// Why a setting of the person's own cannot be shown or changed in this window.
const ELSEWHERE: &str =
    "Your own setting: FusionPC runs as another account here. Start it normally to change it.";

/// What switching optimization `id` needs before it shows, if anything.
pub fn finish(id: &str) -> Option<tweaks::Finish> {
    tweaks::find(id).and_then(|tweak| tweak.finish)
}

/// What to do to see a change, said next to its switch or after a bundle.
pub fn finish_words(finish: tweaks::Finish) -> &'static str {
    match finish {
        tweaks::Finish::SignOut => "Sign out or restart Explorer to apply",
        tweaks::Finish::Restart => "Restart the PC to apply",
    }
}

/// The optimizations that fit this Windows build, in the catalog's order, with their current state.
pub fn read() -> Vec<Entry> {
    let build = crate::system::read_here().build;
    let machine_only = crate::elevation::current().machine_only();
    tweaks::available(build)
        .into_iter()
        .map(|tweak| {
            let elsewhere = machine_only
                && tweak
                    .changes
                    .iter()
                    .any(|c| c.hive == crate::registry::Hive::CurrentUser);
            let state = if elsewhere {
                State::Off
            } else {
                tweaks::state(&SystemRegistry, tweak)
            };
            let locked = tweak.needs_activation && !tweaks::activated();
            entry(tweak, state, elsewhere, locked)
        })
        .collect()
}

/// One optimization as the page lists it, before anything is switched.
pub(crate) fn entry(tweak: &Tweak, state: State, elsewhere: bool, locked: bool) -> Entry {
    Entry {
        id: tweak.id,
        error: None,
        name: tweak.name.to_string(),
        description: tweak.description.to_string(),
        note: tweak.note.map(str::to_string),
        group: tweak.group.to_string(),
        risk: tweak.risk,
        state,
        needs_admin: tweak.needs_admin,
        restart_pending: false,
        started_as: state,
        elsewhere,
        locked,
    }
}

/// Which optimizations the page lists, by risk. Only narrows the list; nothing is switched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Show {
    #[default]
    Everything,
    /// Cosmetic and Safe.
    SafeOnly,
    /// Everything but Caution.
    NoCaution,
}

impl Show {
    /// In the order the drop-down lists them.
    pub const ALL: [Show; 3] = [Show::Everything, Show::SafeOnly, Show::NoCaution];

    pub fn label(self) -> &'static str {
        match self {
            Show::Everything => "Every risk",
            Show::SafeOnly => "Safe and cosmetic",
            Show::NoCaution => "All but Caution",
        }
    }

    /// The highest risk this choice lists.
    pub fn highest(self) -> Risk {
        match self {
            Show::Everything => Risk::Caution,
            Show::SafeOnly => Risk::Safe,
            Show::NoCaution => Risk::Moderate,
        }
    }

    pub fn admits(self, risk: Risk) -> bool {
        risk <= self.highest()
    }
}

/// What a setting's risk says beside its switch: nothing for Safe, which most are, so the
/// others stand out.
pub fn risk_status(risk: Risk) -> &'static str {
    match risk {
        Risk::Safe => "",
        other => other.label(),
    }
}

pub fn subtitle(entries: &[Entry]) -> String {
    let on = entries
        .iter()
        .filter(|entry| entry.state == State::On)
        .count();
    format!("{on} of {} are on.", entries.len())
}

/// Asks Windows again whether it is activated, for the settings it locks without activation, so
/// a page left open sees an activation made meanwhile. Nothing else about an entry changes.
pub fn refresh_locks(entries: &mut [Entry]) {
    let locks = |entry: &Entry| tweaks::find(entry.id).is_some_and(|t| t.needs_activation);
    if !entries.iter().any(locks) {
        return;
    }
    let activated = tweaks::activated();
    for entry in entries.iter_mut().filter(|entry| locks(entry)) {
        entry.locked = !activated;
    }
}

/// Whether the switch can work: some settings are machine-wide and need administrator rights, and
/// FusionPC needs its data folder to keep what a switch replaces.
pub fn can_change(entry: &Entry, elevated: bool, can_keep_undo: bool) -> bool {
    can_keep_undo
        && !entry.elsewhere
        && (!entry.locked || entry.state != State::Off)
        && (elevated || !entry.needs_admin)
}

/// Whether the page should offer to restart FusionPC as administrator: only when that would unlock a
/// switch here.
pub fn offers_admin(entries: &[Entry], elevated: bool) -> bool {
    !elevated && entries.iter().any(|entry| entry.needs_admin)
}

/// Switches optimization `index` on or off, then reads its state again so the page shows what Windows
/// now holds. What it replaced is saved in `undo_dir` first, so switching it off puts that back.
pub fn set(reg: &dyn Registry, undo_dir: &Path, entries: &mut [Entry], index: usize, on: bool) {
    let Some(entry) = entries.get_mut(index) else {
        return;
    };
    let Some(tweak) = tweaks::find(entry.id) else {
        return;
    };
    // A setting only partly on shows its switch on, so switching it off puts back what it changed.
    if (entry.state != State::Off) == on {
        return;
    }
    let result = if on {
        tweaks::apply(reg, tweak, undo_dir)
    } else {
        tweaks::revert(reg, tweak, undo_dir)
    };
    entry.state = tweaks::state(reg, tweak);
    entry.error = result
        .err()
        .map(|error| format!("Could not change it: {error}"));
    // Said next to the switch, where the note under the name may be cut off.
    // Back where it started means Windows already shows it that way, so there is nothing to restart.
    entry.restart_pending =
        entry.error.is_none() && entry.state != entry.started_as && finish(entry.id).is_some();
}

/// The line under a name: what it does, what it costs, and whether it needs administrator rights.
pub fn detail(entry: &Entry) -> String {
    if entry.elsewhere {
        return ELSEWHERE.to_string();
    }
    if let Some(error) = &entry.error {
        return error.clone();
    }
    if entry.locked && entry.state == State::Off {
        return tweaks::NEEDS_ACTIVATION.to_string();
    }
    // Why it is not recommended comes first, so a narrow row cannot cut it off.
    let mut line = match warning(entry) {
        Some(warning) => format!("{warning} {}", entry.description),
        None => entry.description.clone(),
    };
    if let Some(note) = &entry.note {
        line.push_str(&format!(" {note}"));
    }
    if entry.needs_admin {
        line.push_str(" · Needs administrator rights");
    }
    line
}

/// Why FusionPC does not recommend this one, if it does not.
pub fn warning(entry: &Entry) -> Option<&'static str> {
    tweaks::find(entry.id).and_then(|t| t.warning)
}

/// How many of the "Privacy first" bundle's settings that fit this PC are not fully switched on,
/// so Windows still shares that data. The bundle is the reviewed, safe list; the score counts it.
pub fn privacy_left_on(entries: &[Entry]) -> usize {
    let Some(bundle) = tweaks::presets().iter().find(|p| p.id == "privacy-first") else {
        return 0;
    };
    entries
        .iter()
        .filter(|e| bundle.tweaks.contains(&e.id) && e.state != State::On)
        .count()
}

/// Whether "Stop automatic updates" is on; `None` before the page's settings are read.
pub fn updates_stopped(entries: &[Entry]) -> Option<bool> {
    entries
        .iter()
        .find(|e| e.id == "no-automatic-updates")
        .map(|e| e.state == State::On)
}

/// The list read again after several settings changed at once (a bundle, a settings file): each
/// keeps how it was when FusionPC opened, so one switched and not yet shown still says it waits
/// for a sign-out or restart, and one back where it started no longer does.
pub fn carry_over(old: &[Entry], fresh: Vec<Entry>) -> Vec<Entry> {
    fresh
        .into_iter()
        .map(|mut entry| {
            if let Some(before) = old.iter().find(|o| o.id == entry.id) {
                entry.started_as = before.started_as;
            }
            entry.restart_pending = entry.state != entry.started_as && finish(entry.id).is_some();
            entry
        })
        .collect()
}

/// The id and state of every optimization on the page, which is what the bundles count from.
pub fn states(entries: &[Entry]) -> Vec<(&'static str, State)> {
    entries
        .iter()
        .map(|entry| (entry.id, entry.state))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::io;
    use std::path::PathBuf;

    use crate::registry::{Hive, Value, View};

    use super::*;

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

    /// A folder for the undo file that no other test shares.
    fn undo_dir(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        // The time makes it new: a process id comes back on Windows, with what an earlier run left.
        std::env::temp_dir().join(format!(
            "fusionpc-core-optimizations-undo-{}-{stamp}-{name}",
            std::process::id()
        ))
    }

    /// An entry for a real catalog tweak that needs no administrator rights and sets plain values.
    fn real_entry() -> Entry {
        let tweak = tweaks::all()
            .iter()
            .find(|t| !t.needs_admin && t.created_keys.is_empty())
            .expect("a simple tweak");
        Entry {
            id: tweak.id,
            error: None,
            name: tweak.name.into(),
            description: tweak.description.into(),
            note: None,
            group: tweak.group.into(),
            risk: tweak.risk,
            state: State::Off,
            needs_admin: false,
            restart_pending: false,
            started_as: State::Off,
            elsewhere: false,
            locked: false,
        }
    }

    #[test]
    fn a_change_that_needs_a_restart_says_so_until_the_app_is_opened_again() {
        let tweak = tweaks::find("classic-context-menu").expect("the full right-click menu tweak");
        let mut list = vec![Entry {
            id: tweak.id,
            note: tweak.note.map(str::to_string),
            ..real_entry()
        }];
        assert!(!list[0].restart_pending);
        set(&Memory::default(), &undo_dir("restart"), &mut list, 0, true);
        assert_eq!(list[0].state, State::On);
        assert!(list[0].restart_pending);

        // Switched back to how it was when FusionPC opened, nothing waits for a restart any more.
        set(
            &Memory::default(),
            &undo_dir("restart"),
            &mut list,
            0,
            false,
        );
        assert_eq!(list[0].state, State::Off);
        assert!(!list[0].restart_pending);
        // And again, as many times as the person likes.
        set(&Memory::default(), &undo_dir("restart"), &mut list, 0, true);
        assert!(list[0].restart_pending);
        set(
            &Memory::default(),
            &undo_dir("restart"),
            &mut list,
            0,
            false,
        );
        assert!(!list[0].restart_pending);

        // A refused switch changed nothing, so there is nothing to restart for.
        let refusing = Memory {
            refuse: true,
            ..Memory::default()
        };
        let mut refused = vec![Entry {
            id: tweak.id,
            note: tweak.note.map(str::to_string),
            ..real_entry()
        }];
        set(
            &refusing,
            &undo_dir("restart-refused"),
            &mut refused,
            0,
            true,
        );
        assert!(!refused[0].restart_pending);

        // A change without such a note never asks for one.
        let mut plain = vec![real_entry()];
        set(
            &Memory::default(),
            &undo_dir("no-restart"),
            &mut plain,
            0,
            true,
        );
        assert!(!plain[0].restart_pending);
    }

    #[test]
    fn what_a_change_needs_comes_from_the_catalog() {
        assert_eq!(finish("gpu-scheduling"), Some(tweaks::Finish::Restart));
        assert_eq!(finish("faster-menus"), Some(tweaks::Finish::SignOut));
        assert_eq!(
            finish("taskbar-last-active-click"),
            Some(tweaks::Finish::SignOut)
        );
        assert_eq!(
            finish("clipboard-history"),
            None,
            "its note mentions a restart, but it shows at once"
        );
        assert_eq!(
            finish("quiet-edge-start"),
            None,
            "Edge, not Windows, restarts"
        );
        assert_eq!(
            finish("edge-closes-fully"),
            None,
            "Edge, not Windows, restarts"
        );
    }

    #[test]
    fn switching_on_and_off_changes_the_state_and_puts_back_what_was_there() {
        let reg = Memory::default();
        let dir = undo_dir("round-trip");
        let mut list = vec![real_entry()];
        set(&reg, &dir, &mut list, 0, true);
        assert_eq!(list[0].state, State::On);
        assert_eq!(list[0].error, None);
        assert!(
            dir.join("tweaks-undo.json").is_file(),
            "what it replaced is kept"
        );
        set(&reg, &dir, &mut list, 0, false);
        assert_eq!(list[0].state, State::Off);
        assert!(
            reg.values.borrow().is_empty(),
            "nothing was there before, so nothing is left"
        );
    }

    #[test]
    fn a_setting_only_partly_on_switches_off_directly() {
        // After an update gave "No delay for startup apps" a second value, the first is set and
        // the second is not: the switch shows on, and switching off removes what is set.
        let reg = Memory::default();
        let dir = undo_dir("partly");
        let tweak = tweaks::find("no-startup-delay").expect("tweak");
        let first = &tweak.changes[0];
        reg.set(
            first.hive,
            View::Native,
            first.key,
            first.name,
            &Value::dword(0),
        )
        .expect("set");
        let mut list = vec![Entry {
            id: tweak.id,
            state: tweaks::state(&reg, tweak),
            ..real_entry()
        }];
        assert_eq!(list[0].state, State::Partly);
        set(&reg, &dir, &mut list, 0, false);
        assert_eq!(list[0].state, State::Off);
        assert!(reg.values.borrow().is_empty());
    }

    #[test]
    fn a_refused_switch_keeps_the_state_and_says_why() {
        let reg = Memory {
            refuse: true,
            ..Memory::default()
        };
        let mut list = vec![real_entry()];
        set(&reg, &undo_dir("refused"), &mut list, 0, true);
        assert_eq!(list[0].state, State::Off);
        assert!(
            list[0]
                .error
                .as_deref()
                .is_some_and(|e| e.starts_with("Could not change it"))
        );
        assert!(detail(&list[0]).starts_with("Could not change it"));
    }

    #[test]
    fn an_unknown_row_or_no_change_writes_nothing() {
        let reg = Memory::default();
        let mut list = vec![real_entry()];
        set(&reg, &undo_dir("noop"), &mut list, 7, true);
        set(&reg, &undo_dir("noop"), &mut list, 0, false);
        assert!(reg.values.borrow().is_empty());
        assert!(!undo_dir("noop").exists());
    }

    #[test]
    fn switches_need_administrator_rights_and_a_folder_for_the_undo_file_when_asked() {
        let plain = entry(State::Off, None, false);
        let machine = entry(State::Off, None, true);
        assert!(can_change(&plain, false, true));
        assert!(!can_change(&machine, false, true));
        assert!(can_change(&machine, true, true));
        assert!(!can_change(&plain, true, false));
        assert!(offers_admin(&[plain.clone(), machine], false));
        assert!(!offers_admin(&[plain], false));
        assert!(!offers_admin(&[entry(State::Off, None, true)], true));
        // Run as another account, a setting of the person's own is neither changed nor shown.
        let mine = Entry {
            elsewhere: true,
            locked: false,
            ..entry(State::Off, None, false)
        };
        assert!(!can_change(&mine, true, true));
        assert!(detail(&mine).starts_with("Your own setting"));
    }

    #[test]
    fn a_list_read_again_keeps_what_each_setting_started_as() {
        // classic-context-menu only shows after a sign-out; taskbar-no-badges at once.
        let started = |id, state| Entry {
            id,
            ..entry(state, None, false)
        };
        let old = vec![
            started("classic-context-menu", State::Off),
            started("taskbar-no-badges", State::Off),
        ];
        let now = |id, state| Entry {
            id,
            started_as: state,
            ..entry(state, None, false)
        };
        let fresh = vec![
            now("classic-context-menu", State::On),
            now("taskbar-no-badges", State::On),
        ];
        let list = carry_over(&old, fresh);
        assert_eq!(list[0].started_as, State::Off);
        assert!(
            list[0].restart_pending,
            "switched on, shows after a sign-out"
        );
        assert!(!list[1].restart_pending, "shows at once");
        // Switched back to how it started: nothing waits any more.
        let back = carry_over(&list, vec![now("classic-context-menu", State::Off)]);
        assert!(!back[0].restart_pending);
    }

    #[test]
    fn locks_are_asked_again_and_nothing_else_changes() {
        let mut entries = vec![
            Entry {
                id: "dark-mode",
                locked: true,
                restart_pending: true,
                ..entry(State::Off, None, false)
            },
            entry(State::On, None, false),
        ];
        // Activated meanwhile (tests say activated).
        refresh_locks(&mut entries);
        assert!(!entries[0].locked);
        assert!(entries[0].restart_pending, "kept");
        assert_eq!(entries[0].started_as, State::Off);
        assert!(!entries[1].locked);
    }

    #[test]
    fn a_setting_windows_locks_can_only_be_switched_off() {
        let locked = Entry {
            locked: true,
            ..entry(State::Off, None, false)
        };
        assert!(!can_change(&locked, true, true));
        assert_eq!(detail(&locked), tweaks::NEEDS_ACTIVATION);
        let on = Entry {
            state: State::On,
            ..locked.clone()
        };
        assert!(
            can_change(&on, true, true),
            "switching off puts back what was there"
        );
        assert_ne!(detail(&on), tweaks::NEEDS_ACTIVATION);
    }

    fn entry(state: State, note: Option<&str>, needs_admin: bool) -> Entry {
        Entry {
            id: "game-mode",
            error: None,
            name: "Game Mode".into(),
            description: "Gives games priority.".into(),
            note: note.map(str::to_string),
            group: "Gaming".into(),
            risk: Risk::Safe,
            state,
            needs_admin,
            restart_pending: false,
            started_as: state,
            elsewhere: false,
            locked: false,
        }
    }

    #[test]
    fn the_sentence_counts_what_is_on() {
        let list = vec![
            entry(State::On, None, false),
            entry(State::Off, None, false),
            entry(State::Partly, None, false),
        ];
        assert!(subtitle(&list).starts_with("1 of 3 are on."));
    }

    #[test]
    fn the_detail_adds_the_cost_and_the_administrator_note_only_when_there_are_any() {
        assert_eq!(
            detail(&entry(State::Off, None, false)),
            "Gives games priority."
        );
        assert_eq!(
            detail(&entry(State::Off, Some("Uses more power."), true)),
            "Gives games priority. Uses more power. · Needs administrator rights"
        );
    }

    /// Reads this PC's real registry (read-only); run with `--ignored --nocapture`.
    #[test]
    #[ignore = "reads the real registry"]
    fn the_real_states_can_be_read() {
        let entries = read();
        for item in &entries {
            println!("{:<10?} [{}] {}", item.state, item.group, item.name);
        }
        assert!(!entries.is_empty());
    }

    #[test]
    fn the_risk_choice_narrows_the_list_and_never_hides_safe_ones() {
        assert_eq!(Show::default(), Show::Everything);
        for risk in Risk::ALL {
            assert!(Show::Everything.admits(risk));
        }
        assert!(Show::SafeOnly.admits(Risk::Cosmetic) && Show::SafeOnly.admits(Risk::Safe));
        assert!(!Show::SafeOnly.admits(Risk::Moderate));
        assert!(Show::NoCaution.admits(Risk::Moderate) && !Show::NoCaution.admits(Risk::Caution));
        let labels: Vec<&str> = Show::ALL.iter().map(|s| s.label()).collect();
        assert_eq!(labels.len(), 3);
        assert!(labels.iter().all(|l| !l.is_empty()));
        assert_eq!(risk_status(Risk::Safe), "");
        assert_eq!(risk_status(Risk::Caution), "Caution");
    }
}
