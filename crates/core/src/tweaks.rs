//! Optimizations: small, well-known Windows settings that make it quieter or faster, each one
//! reversible.
//!
//! The tweaks are data: `config/tweaks.json` lists each one with the registry values it sets,
//! the Windows builds it applies to and what it costs. Every tweak is a handful of registry
//! values. Before one is applied, the values it will change are saved (what was there, or that
//! nothing was); switching it off puts exactly those back. Tweaks only touch documented
//! per-user settings, plus a few machine settings that need administrator rights. Nothing here
//! removes a program or turns off security features.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::registry::{Hive, Registry, Value, View};

/// The tweak catalog shipped with FusionPC.
pub const DEFAULT_TWEAKS_JSON: &str = include_str!("../../../config/tweaks.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Dword(u32),
    Text(&'static str),
    /// The location of FusionPC's blank icon (`blank_icon` in the file), written to
    /// `%ProgramData%` when the tweak is switched on, for overlays such as the shortcut arrow.
    BlankIcon,
}

/// Where the blank icon lives: in ProgramData, so every account can read it, as the setting that
/// points to it is machine-wide. Explorer reads it whenever it draws a shortcut, so it stays there.
pub fn blank_icon_path() -> PathBuf {
    let base = std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into());
    PathBuf::from(base).join(r"FusionPC\icons\blank.ico")
}

/// A 32 by 32 icon that is fully transparent: 32-bit pixels with no alpha, and an AND mask with
/// every bit set (transparent), so Windows draws nothing, not a black square.
pub fn blank_icon() -> Vec<u8> {
    const SIDE: u32 = 32;
    let pixels = SIDE * SIDE * 4;
    let mask = SIDE / 8 * SIDE;
    let image = 40 + pixels + mask;
    let mut ico = Vec::with_capacity(22 + image as usize);
    // ICONDIR: reserved, type 1 (icon), one image.
    for word in [0u16, 1, 1] {
        ico.extend(word.to_le_bytes());
    }
    // ICONDIRENTRY: width, height, no palette, reserved, planes, bits, size, offset.
    ico.extend([SIDE as u8, SIDE as u8, 0, 0]);
    ico.extend(1u16.to_le_bytes());
    ico.extend(32u16.to_le_bytes());
    ico.extend(image.to_le_bytes());
    ico.extend(22u32.to_le_bytes());
    // BITMAPINFOHEADER: the height counts the image and its mask.
    ico.extend(40u32.to_le_bytes());
    ico.extend(SIDE.to_le_bytes());
    ico.extend((SIDE * 2).to_le_bytes());
    ico.extend(1u16.to_le_bytes());
    ico.extend(32u16.to_le_bytes());
    ico.extend([0u8; 24]);
    ico.resize(ico.len() + pixels as usize, 0);
    ico.resize(ico.len() + mask as usize, 0xFF);
    ico
}

/// Writes the blank icon unless it is already there as it should be.
fn ensure_blank_icon(path: &Path) -> io::Result<()> {
    let icon = blank_icon();
    if fs::read(path).is_ok_and(|found| found == icon) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, icon)
}

impl Setting {
    fn value(self) -> Value {
        match self {
            Setting::Dword(n) => Value::dword(n),
            Setting::Text(t) => Value::string(t),
            Setting::BlankIcon => Value::string(&format!("{},0", blank_icon_path().display())),
        }
    }

    fn matches(self, found: &Value) -> bool {
        self.value() == *found
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Change {
    pub hive: Hive,
    pub key: &'static str,
    pub name: &'static str,
    pub setting: Setting,
    /// A value other settings and tools also set (`shared` in the file), like Windows Update's
    /// install schedule: it alone never makes the tweak count as on, and switching off without
    /// FusionPC's record of what was there leaves it in place.
    pub shared: bool,
}

/// How much a tweak can cost the person, from least to most. Every tweak has one, chosen by a
/// person in `config/tweaks.json`, never guessed.
/// What a change needs before it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Finish {
    /// Signing out and back in (or Explorer restarting).
    SignOut,
    /// Restarting the PC.
    Restart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    /// Changes only how Windows looks or where things are.
    Cosmetic,
    /// Changes how Windows behaves; nothing a person relies on stops working.
    Safe,
    /// Something some people use stops working or works differently; the note says what.
    Moderate,
    /// Can leave the PC less protected, or cause trouble when used for the wrong reason. Never in
    /// a preset; a tweak FusionPC does not recommend is always this.
    Caution,
}

impl Risk {
    /// Least first.
    pub const ALL: [Risk; 4] = [Risk::Cosmetic, Risk::Safe, Risk::Moderate, Risk::Caution];

    /// The word the app and the command line show.
    pub fn label(self) -> &'static str {
        match self {
            Risk::Cosmetic => "Cosmetic",
            Risk::Safe => "Safe",
            Risk::Moderate => "Moderate",
            Risk::Caution => "Caution",
        }
    }

    /// What the level means, in one sentence.
    pub fn meaning(self) -> &'static str {
        match self {
            Risk::Cosmetic => "Changes only how Windows looks or where things are.",
            Risk::Safe => "Changes how Windows behaves; nothing you rely on stops working.",
            Risk::Moderate => {
                "Something some people use stops working or works differently; its note says what."
            }
            Risk::Caution => {
                "Can leave the PC less protected, or cause trouble when used for the wrong reason. Never in a bundle."
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Tweak {
    pub id: &'static str,
    pub name: &'static str,
    /// How much it can cost the person.
    pub risk: Risk,
    pub description: &'static str,
    /// What the person gives up or has to know.
    pub note: Option<&'static str>,
    /// Why FusionPC does not recommend it; the switch says "Not recommended". Never in a preset.
    pub warning: Option<&'static str>,
    pub group: &'static str,
    pub changes: &'static [Change],
    pub needs_admin: bool,
    /// A setting Windows locks until it is activated (Personalization): FusionPC never changes it
    /// on a Windows that is not, and asks Windows again each time it would.
    pub needs_activation: bool,
    /// What it needs before it shows, when it does not show at once.
    pub finish: Option<Finish>,
    /// Needs at least this Windows build.
    pub min_build: Option<u32>,
    /// Does not apply to builds after this one.
    pub max_build: Option<u32>,
    /// Keys the tweak creates. Switching it off removes each one, and the keys below it that hold
    /// its values, when nothing else was put there.
    pub created_keys: &'static [(Hive, &'static str)],
}

/// A named list of existing tweaks, previewed before it is applied.
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub tweaks: &'static [&'static str],
}

#[derive(Debug, Default)]
pub struct TweakCatalog {
    pub tweaks: Vec<Tweak>,
    pub presets: Vec<Preset>,
}

// ----- the file format -----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileCatalog {
    #[serde(default, rename = "$schema")]
    _schema: Option<String>,
    tweaks: Vec<FileTweak>,
    #[serde(default)]
    presets: Vec<FilePreset>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileTweak {
    id: String,
    name: String,
    group: String,
    risk: Risk,
    description: String,
    note: Option<String>,
    warning: Option<String>,
    #[serde(default)]
    needs_admin: bool,
    #[serde(default)]
    needs_activation: bool,
    finish: Option<Finish>,
    min_build: Option<u32>,
    max_build: Option<u32>,
    #[serde(default)]
    created_keys: Vec<FileKey>,
    changes: Vec<FileChange>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileKey {
    hive: String,
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileChange {
    hive: String,
    key: String,
    name: String,
    dword: Option<u32>,
    string: Option<String>,
    #[serde(default)]
    blank_icon: bool,
    #[serde(default)]
    shared: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePreset {
    id: String,
    name: String,
    description: String,
    tweaks: Vec<String>,
}

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn hive(text: &str, id: &str) -> Result<Hive, String> {
    match text {
        "current_user" => Ok(Hive::CurrentUser),
        "local_machine" => Ok(Hive::LocalMachine),
        other => Err(format!("{id}: unknown hive {other:?}")),
    }
}

fn kebab(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && !text.ends_with('-')
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn check_key(id: &str, key: &str) -> Result<(), String> {
    if key.is_empty() || key.starts_with('\\') || key.ends_with('\\') {
        return Err(format!("{id}: bad registry key {key:?}"));
    }
    Ok(())
}

/// Reads and checks a tweak catalog. Unknown fields, duplicate ids, a machine-wide change that
/// does not say it needs administrator rights, and presets naming unknown or not recommended
/// tweaks are all errors.
pub fn from_json(text: &str) -> Result<TweakCatalog, String> {
    let file: FileCatalog = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    let mut catalog = TweakCatalog::default();
    for t in file.tweaks {
        if !kebab(&t.id) || !seen.insert(t.id.clone()) {
            return Err(format!("{}: id must be unique kebab-case", t.id));
        }
        if t.name.trim().is_empty() || t.description.trim().len() < 20 || t.group.trim().is_empty()
        {
            return Err(format!(
                "{}: needs a name, a group and a real description",
                t.id
            ));
        }
        if t.changes.is_empty() {
            return Err(format!("{}: no changes", t.id));
        }
        if t.warning.is_some() && t.risk != Risk::Caution {
            return Err(format!(
                "{}: a tweak FusionPC does not recommend must be caution",
                t.id
            ));
        }
        if let (Some(min), Some(max)) = (t.min_build, t.max_build)
            && min > max
        {
            return Err(format!("{}: min_build is above max_build", t.id));
        }
        let mut changes = Vec::new();
        for c in &t.changes {
            check_key(&t.id, &c.key)?;
            let hive = hive(&c.hive, &t.id)?;
            if hive == Hive::LocalMachine && !t.needs_admin {
                return Err(format!(
                    "{}: a machine setting must say it needs administrator rights",
                    t.id
                ));
            }
            let setting = match (c.dword, &c.string, c.blank_icon) {
                (Some(n), None, false) => Setting::Dword(n),
                (None, Some(s), false) => Setting::Text(leak(s.clone())),
                (None, None, true) => Setting::BlankIcon,
                _ => {
                    return Err(format!(
                        "{}: each change needs exactly one of dword, string or blank_icon",
                        t.id
                    ));
                }
            };
            changes.push(Change {
                hive,
                key: leak(c.key.clone()),
                name: leak(c.name.clone()),
                setting,
                shared: c.shared,
            });
        }
        let mut created_keys = Vec::new();
        for k in &t.created_keys {
            check_key(&t.id, &k.key)?;
            let hive = hive(&k.hive, &t.id)?;
            // A created key is removed on switching off, so it must hold one of the tweak's own
            // values: otherwise nothing ties it to the tweak.
            if !changes
                .iter()
                .any(|c| c.hive == hive && is_under(c.key, &k.key))
            {
                return Err(format!(
                    "{}: created key {:?} holds none of its changes",
                    t.id, k.key
                ));
            }
            created_keys.push((hive, leak(k.key.clone())));
        }
        catalog.tweaks.push(Tweak {
            id: leak(t.id),
            name: leak(t.name),
            risk: t.risk,
            description: leak(t.description),
            note: t.note.map(leak),
            warning: t.warning.map(leak),
            group: leak(t.group),
            changes: Box::leak(changes.into_boxed_slice()),
            needs_admin: t.needs_admin,
            needs_activation: t.needs_activation,
            finish: t.finish,
            min_build: t.min_build,
            max_build: t.max_build,
            created_keys: Box::leak(created_keys.into_boxed_slice()),
        });
    }
    // Keep each group together, in the order the groups first appear in the file.
    let mut groups: Vec<&str> = Vec::new();
    for t in &catalog.tweaks {
        if !groups.contains(&t.group) {
            groups.push(t.group);
        }
    }
    catalog
        .tweaks
        .sort_by_key(|t| groups.iter().position(|g| *g == t.group).unwrap_or(0));
    let mut preset_ids = HashSet::new();
    for p in file.presets {
        if !kebab(&p.id) || !preset_ids.insert(p.id.clone()) {
            return Err(format!("preset {}: id must be unique kebab-case", p.id));
        }
        if p.tweaks.is_empty() || p.description.trim().len() < 20 {
            return Err(format!("preset {}: needs tweaks and a description", p.id));
        }
        let mut members = HashSet::new();
        for member in &p.tweaks {
            let Some(tweak) = catalog.tweaks.iter().find(|t| t.id == member) else {
                return Err(format!("preset {}: {member:?} is unknown", p.id));
            };
            if tweak.risk == Risk::Caution {
                return Err(format!(
                    "preset {}: {member:?} is caution, so no preset may include it",
                    p.id
                ));
            }
            if !members.insert(member.clone()) {
                return Err(format!("preset {}: {member:?} is listed twice", p.id));
            }
        }
        catalog.presets.push(Preset {
            id: leak(p.id),
            name: leak(p.name),
            description: leak(p.description),
            tweaks: Box::leak(
                p.tweaks
                    .into_iter()
                    .map(leak)
                    .collect::<Vec<_>>()
                    .into_boxed_slice(),
            ),
        });
    }
    Ok(catalog)
}

static CATALOG: OnceLock<TweakCatalog> = OnceLock::new();

/// The shipped catalog. A test checks that it always parses; if it somehow did not, the
/// Optimizations page would simply be empty.
pub fn catalog() -> &'static TweakCatalog {
    CATALOG.get_or_init(|| from_json(DEFAULT_TWEAKS_JSON).unwrap_or_default())
}

pub fn all() -> &'static [Tweak] {
    &catalog().tweaks
}

pub fn presets() -> &'static [Preset] {
    &catalog().presets
}

pub fn find(id: &str) -> Option<&'static Tweak> {
    all().iter().find(|t| t.id == id)
}

pub fn find_preset(id: &str) -> Option<&'static Preset> {
    presets().iter().find(|p| p.id == id)
}

impl Tweak {
    /// Whether this tweak applies to a Windows build (unknown builds see everything).
    pub fn fits(&self, build: Option<u32>) -> bool {
        match build {
            Some(have) => {
                self.min_build.is_none_or(|min| have >= min)
                    && self.max_build.is_none_or(|max| have <= max)
            }
            None => true,
        }
    }
}

/// The tweaks that make sense on a Windows build.
pub fn available(build: Option<u32>) -> Vec<&'static Tweak> {
    all().iter().filter(|t| t.fits(build)).collect()
}

fn hive_name(hive: Hive) -> &'static str {
    match hive {
        Hive::CurrentUser => "HKEY_CURRENT_USER",
        Hive::LocalMachine => "HKEY_LOCAL_MACHINE",
    }
}

fn builds(tweak: &Tweak) -> String {
    match (tweak.min_build, tweak.max_build) {
        (None, None) => "every supported version of Windows".to_string(),
        (Some(min), None) => format!("Windows build {min} and newer"),
        (None, Some(max)) => format!("Windows build {max} and older"),
        (Some(min), Some(max)) => format!("Windows builds {min} to {max}"),
    }
}

/// Every optimization and preset, as Markdown (this is `docs/tweaks.md`).
pub fn markdown() -> String {
    let mut out = String::from(
        "# Optimizations\n\n<!-- Generated by `cargo xtask guide` from config/tweaks.json. Do not edit by hand. -->\n\nEach optimization is a few registry values. Before one is switched on, FusionPC saves what was there; switching it off puts exactly that back. Nothing here removes a program or turns off a security feature.\n\n",
    );
    out.push_str("Each one has a risk level, from least to most:\n\n");
    for level in Risk::ALL {
        out.push_str(&format!("- **{}:** {}\n", level.label(), level.meaning()));
    }
    out.push('\n');
    out.push_str(
        "## Settings file\n\nSave on the Optimizations page (or `fusionpc-cli tweaks save <file>`) writes which optimizations are fully on to a `.fusionpc.json` file: their ids, the FusionPC version, the Windows build and the day, nothing else. Load (or `fusionpc-cli tweaks load <file>`) looks each id up in this catalog and shows what will switch on, what is already on, and what is left alone and why (not for this version of Windows, needs administrator rights or an activated Windows, or not in this version of FusionPC). Nothing changes until you confirm, and loading never switches anything off.\n\n",
    );
    let mut groups: Vec<&str> = Vec::new();
    for t in all() {
        if !groups.contains(&t.group) {
            groups.push(t.group);
        }
    }
    for group in groups {
        out.push_str(&format!("## {group}\n\n"));
        for t in all().iter().filter(|t| t.group == group) {
            out.push_str(&format!("### {}\n\n{}\n\n", t.name, t.description));
            out.push_str(&format!(
                "- **Id:** `{}`\n- **Risk:** {}\n- **Applies to:** {}\n",
                t.id,
                t.risk.label(),
                builds(t)
            ));
            if t.needs_admin {
                out.push_str("- **Needs administrator rights:** yes\n");
            }
            if t.needs_activation {
                out.push_str(
                    "- **Needs an activated Windows:** yes, Windows locks this setting until it is activated\n",
                );
            }
            if let Some(note) = t.note {
                out.push_str(&format!("- **Good to know:** {note}\n"));
            }
            if let Some(warning) = t.warning {
                out.push_str(&format!("- **Not recommended:** {warning}\n"));
            }
            out.push_str("- **Registry values it sets:**\n");
            for c in t.changes {
                let name = value_name(c.name);
                let value = match c.setting {
                    Setting::Dword(n) => format!("{n} (number)"),
                    Setting::Text(s) => format!("\"{s}\" (text)"),
                    Setting::BlankIcon => {
                        r"`%ProgramData%\FusionPC\icons\blank.ico,0` (text; FusionPC writes the transparent icon there)".into()
                    }
                };
                out.push_str(&format!(
                    "  - `{}\\{}` \u{2192} `{name}` = {value}\n",
                    hive_name(c.hive),
                    c.key
                ));
            }
            out.push('\n');
        }
    }
    out.push_str("## Presets\n\nA preset is only a named list of the optimizations above, previewed before it is applied. Ones that need administrator rights or a newer Windows are skipped when they do not fit.\n\n");
    for p in presets() {
        out.push_str(&format!("### {}\n\n{}\n\n", p.name, p.description));
        out.push_str(&format!("- **Id:** `{}`\n- **Contains:** ", p.id));
        let names: Vec<&str> = p
            .tweaks
            .iter()
            .filter_map(|id| find(id).map(|t| t.name))
            .collect();
        out.push_str(&names.join("; "));
        out.push_str("\n\n");
    }
    out
}

/// What a preset would do on this PC: the tweaks it will apply, and the ones it must skip and why.
pub struct PresetPlan {
    pub apply: Vec<&'static Tweak>,
    pub skip: Vec<(&'static Tweak, &'static str)>,
}

pub fn plan_preset(preset: &Preset, build: Option<u32>, elevated: bool) -> PresetPlan {
    plan_for(preset, build, elevated, true)
}

/// What switching a preset on (`switching_on`) or off would do. Off is never stopped by
/// Windows' activation: putting back what was there is always allowed.
fn plan_for(preset: &Preset, build: Option<u32>, elevated: bool, switching_on: bool) -> PresetPlan {
    let mut plan = PresetPlan {
        apply: Vec::new(),
        skip: Vec::new(),
    };
    for id in preset.tweaks {
        let Some(tweak) = find(id) else { continue };
        if !tweak.fits(build) {
            plan.skip
                .push((tweak, "does not apply to this version of Windows"));
        } else if tweak.needs_admin && !elevated {
            plan.skip.push((tweak, "needs administrator rights"));
        } else if switching_on && tweak.needs_activation && !activated() {
            plan.skip.push((tweak, "needs an activated Windows"));
        } else {
            plan.apply.push(tweak);
        }
    }
    plan
}

/// What happened when a preset was applied or taken back.
#[derive(Debug, Default)]
pub struct PresetOutcome {
    pub done: Vec<&'static str>,
    pub failed: Vec<(&'static str, String)>,
    pub skipped: Vec<(&'static str, &'static str)>,
}

/// Applies every tweak of a preset that fits this PC. Each one saves its own undo record first.
pub fn apply_preset(
    reg: &dyn Registry,
    preset: &Preset,
    undo_dir: &Path,
    build: Option<u32>,
    elevated: bool,
) -> PresetOutcome {
    let plan = plan_preset(preset, build, elevated);
    let mut outcome = PresetOutcome {
        skipped: plan.skip.iter().map(|(t, why)| (t.id, *why)).collect(),
        ..PresetOutcome::default()
    };
    for tweak in plan.apply {
        match apply(reg, tweak, undo_dir) {
            Ok(()) => outcome.done.push(tweak.id),
            Err(e) => outcome.failed.push((tweak.id, e.to_string())),
        }
    }
    outcome
}

/// Switches off every tweak of a preset that is on, putting each one back as it was.
pub fn revert_preset(
    reg: &dyn Registry,
    preset: &Preset,
    undo_dir: &Path,
    build: Option<u32>,
    elevated: bool,
) -> PresetOutcome {
    let plan = plan_for(preset, build, elevated, false);
    let mut outcome = PresetOutcome {
        skipped: plan.skip.iter().map(|(t, why)| (t.id, *why)).collect(),
        ..PresetOutcome::default()
    };
    for tweak in plan.apply {
        if state(reg, tweak) == State::Off {
            continue;
        }
        match revert(reg, tweak, undo_dir) {
            Ok(()) => outcome.done.push(tweak.id),
            Err(e) => outcome.failed.push((tweak.id, e.to_string())),
        }
    }
    outcome
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum State {
    /// Every value is set as the tweak wants.
    On,
    Off,
    /// Some of the values are set (changed by hand, or by another tool).
    Partly,
}

pub fn state(reg: &dyn Registry, tweak: &Tweak) -> State {
    let set = |c: &&Change| {
        reg.get(c.hive, View::Native, c.key, c.name)
            .ok()
            .flatten()
            .is_some_and(|found| c.setting.matches(&found))
    };
    // A shared value may have been set by someone else, so only the tweak's own values say
    // whether it is on at all.
    let own = tweak
        .changes
        .iter()
        .filter(|c| !c.shared)
        .filter(set)
        .count();
    let all = tweak.changes.iter().filter(set).count();
    match (own, all) {
        (0, _) => State::Off,
        (_, n) if n == tweak.changes.len() => State::On,
        _ => State::Partly,
    }
}

// ----- undo records -----

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Saved {
    hive: Hive,
    key: String,
    name: String,
    /// What was there before; `None` if there was no such value.
    previous: Option<Value>,
    /// The highest key that did not exist before and was created to hold the value. Switching
    /// off removes it, and the keys between it and the value's key, if they are left empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    created: Option<String>,
}

/// The highest key on the way to `key` that does not exist, if any.
fn first_missing(reg: &dyn Registry, hive: Hive, key: &str) -> io::Result<Option<String>> {
    let mut missing = None;
    let mut path = key;
    // Never consider a top-level key such as `Software`.
    while path.contains('\\') && !reg.key_exists(hive, View::Native, path)? {
        missing = Some(path.to_string());
        path = &path[..path.rfind('\\').unwrap_or(0)];
    }
    Ok(missing)
}

/// Whether `key` is `parent` or a key below it.
fn is_under(key: &str, parent: &str) -> bool {
    key.len() >= parent.len()
        && key.is_char_boundary(parent.len())
        && key[..parent.len()].eq_ignore_ascii_case(parent)
        && (key.len() == parent.len() || key[parent.len()..].starts_with('\\'))
}

/// Removes `key` and its parents up to `created`, each only if it holds nothing.
fn remove_if_empty(reg: &dyn Registry, hive: Hive, key: &str, created: &str) -> io::Result<()> {
    let mut path = key;
    loop {
        let empty = reg.values(hive, View::Native, path)?.is_empty()
            && reg.subkeys(hive, View::Native, path)?.is_empty();
        if !empty || !reg.key_exists(hive, View::Native, path)? {
            return Ok(());
        }
        reg.delete_key(hive, View::Native, path)?;
        if path.eq_ignore_ascii_case(created) {
            return Ok(());
        }
        match path.rfind('\\') {
            Some(i) => path = &path[..i],
            None => return Ok(()),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct UndoFile {
    /// Tweak id and what it replaced.
    tweaks: Vec<(String, Vec<Saved>)>,
}

fn undo_path(dir: &Path) -> PathBuf {
    dir.join("tweaks-undo.json")
}

fn load_undo(dir: &Path) -> io::Result<UndoFile> {
    match fs::read_to_string(undo_path(dir)) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the undo file is damaged: {e}"),
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(UndoFile::default()),
        Err(e) => Err(e),
    }
}

fn save_undo(dir: &Path, undo: &UndoFile) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = undo_path(dir);
    let temporary = path.with_extension("json.tmp");
    fs::write(
        &temporary,
        serde_json::to_string_pretty(undo).map_err(io::Error::other)?,
    )?;
    fs::rename(&temporary, path)
}

/// Refuses a tweak with a per-user setting while FusionPC runs as another account than the person
/// at the desktop ([`crate::elevation`]): it would change that account's settings.
/// Why a setting Windows locks until it is activated is not changed.
pub const NEEDS_ACTIVATION: &str =
    "Needs an activated Windows: Windows locks this setting until it is activated.";

#[cfg(test)]
thread_local! {
    /// What [`activated`] says in tests, whatever the PC running them.
    pub(crate) static ACTIVATED: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Whether Windows says it is activated, asked now: it changes when the person activates it. A
/// Windows that cannot say counts as not activated, so nothing it locks is changed.
pub fn activated() -> bool {
    #[cfg(test)]
    {
        ACTIVATED.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        fusionpc_win::is_activated() == Some(true)
    }
}

/// Switching on what Windows locks without activation is refused, asked of Windows right before
/// anything is written. Switching it off stays allowed: that only puts back what was there.
fn refuse_without_activation(tweak: &Tweak) -> io::Result<()> {
    if tweak.needs_activation && !activated() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            NEEDS_ACTIVATION,
        ));
    }
    Ok(())
}

fn refuse_for_another_account(tweak: &Tweak) -> io::Result<()> {
    let per_user = tweak.changes.iter().any(|c| c.hive == Hive::CurrentUser);
    match crate::elevation::current().note() {
        Some(note) if per_user => Err(io::Error::new(io::ErrorKind::PermissionDenied, note)),
        _ => Ok(()),
    }
}

/// Switches a tweak on. What it replaces is saved first in `undo_dir`; if that cannot be saved,
/// nothing is changed. Switching on a tweak that is already on keeps the original undo record and
/// adds to it only the changes it does not hold yet (a newer FusionPC can give a tweak a change it
/// did not have when it was switched on), so switching off still puts back every value.
pub fn apply(reg: &dyn Registry, tweak: &Tweak, undo_dir: &Path) -> io::Result<()> {
    refuse_for_another_account(tweak)?;
    refuse_without_activation(tweak)?;
    let mut undo = load_undo(undo_dir)?;
    let index = match undo.tweaks.iter().position(|(id, _)| id == tweak.id) {
        Some(index) => index,
        None => {
            undo.tweaks.push((tweak.id.to_string(), Vec::new()));
            undo.tweaks.len() - 1
        }
    };
    let mut added = Vec::new();
    if let Some((_, saved)) = undo.tweaks.get(index) {
        for change in tweak.changes {
            let held = saved.iter().any(|s| {
                s.hive == change.hive
                    && s.key.eq_ignore_ascii_case(change.key)
                    && s.name.eq_ignore_ascii_case(change.name)
            });
            if !held {
                added.push(Saved {
                    hive: change.hive,
                    key: change.key.to_string(),
                    name: change.name.to_string(),
                    previous: reg.get(change.hive, View::Native, change.key, change.name)?,
                    created: first_missing(reg, change.hive, change.key)?,
                });
            }
        }
    }
    if !added.is_empty() {
        if let Some((_, saved)) = undo.tweaks.get_mut(index) {
            saved.extend(added);
        }
        save_undo(undo_dir, &undo)?;
    }
    // The file comes first, so the setting never points to an icon that is not there.
    if tweak
        .changes
        .iter()
        .any(|c| matches!(c.setting, Setting::BlankIcon))
    {
        ensure_blank_icon(&blank_icon_path())?;
    }
    for change in tweak.changes {
        reg.set(
            change.hive,
            View::Native,
            change.key,
            change.name,
            &change.setting.value(),
        )?;
    }
    Ok(())
}

/// Switches a tweak off, putting back what was there before it was switched on. If there is no
/// record (it was set some other way), the values it sets are removed, which returns Windows to
/// its default.
pub fn revert(reg: &dyn Registry, tweak: &Tweak, undo_dir: &Path) -> io::Result<()> {
    refuse_for_another_account(tweak)?;
    let mut undo = load_undo(undo_dir)?;
    let record = undo.tweaks.iter().position(|(id, _)| id == tweak.id);
    match record.map(|i| undo.tweaks[i].1.clone()) {
        Some(saved) => {
            for item in &saved {
                match &item.previous {
                    Some(value) => {
                        reg.set(item.hive, View::Native, &item.key, &item.name, value)?
                    }
                    None => reg.delete_value(item.hive, View::Native, &item.key, &item.name)?,
                }
            }
            for item in &saved {
                if let Some(created) = &item.created {
                    remove_if_empty(reg, item.hive, &item.key, created)?;
                }
            }
        }
        None => {
            // Without a record, a shared value may not be FusionPC's: it stays.
            for change in tweak.changes.iter().filter(|c| !c.shared) {
                reg.delete_value(change.hive, View::Native, change.key, change.name)?;
            }
            // With no record of what was there, the keys the tweak declares it creates go too,
            // unless something else was put there. A record says which keys were created, so a
            // key that was there before, even empty, stays.
            for &(hive, created) in tweak.created_keys {
                for change in tweak.changes {
                    if change.hive == hive && is_under(change.key, created) {
                        remove_if_empty(reg, hive, change.key, created)?;
                    }
                }
            }
        }
    }
    if let Some(index) = record {
        undo.tweaks.remove(index);
        save_undo(undo_dir, &undo)?;
    }
    Ok(())
}

// ----- what exactly changes -----

/// What switching a tweak off does to one of its values, as [`revert`] will do it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutBack {
    /// The value saved when the tweak was switched on (as [`crate::registry::describe`] says
    /// it), or `None` when there was no value then, so switching off removes it.
    Saved(Option<String>),
    /// The tweak is off and nothing is saved yet: switching on saves what is there now.
    SavedWhenOn,
    /// The tweak is on without a record (set some other way): switching off removes the value.
    Removed,
    /// The record was written before FusionPC gave the tweak this value: switching off leaves it.
    Left,
    /// The undo file cannot be read, so nobody can say.
    Unknown,
}

/// One registry value a tweak sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueChange {
    /// `HKEY_CURRENT_USER\…\Key`.
    pub key: String,
    /// The value's name, `(Default)` for the unnamed one.
    pub name: String,
    /// What switching on writes.
    pub sets: String,
    /// What is there now; `Ok(None)` when there is no such value, `Err` when it cannot be read.
    pub now: Result<Option<String>, String>,
    pub put_back: PutBack,
}

/// A key a tweak creates to hold its values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedKey {
    /// `HKEY_CURRENT_USER\…\Key`.
    pub key: String,
    /// Whether switching off removes it (when nothing else was put there): `Some(false)` when it
    /// was there before or the record predates it, `None` when the record or the key cannot be
    /// read.
    pub removed: Option<bool>,
}

/// Everything a tweak touches on this PC, read from the catalog, the registry and the undo record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatChanges {
    /// The Windows builds it is for.
    pub applies_to: String,
    pub values: Vec<ValueChange>,
    /// Keys it creates.
    pub created_keys: Vec<CreatedKey>,
    /// Why the undo record could not be read, when it could not.
    pub undo_problem: Option<String>,
}

/// What `tweak` changes and what switching it off puts back. `undo_dir` is `None` when FusionPC
/// has nowhere to keep its files; a missing or damaged record is said, never an error.
pub fn what_changes(reg: &dyn Registry, tweak: &Tweak, undo_dir: Option<&Path>) -> WhatChanges {
    let undo = match undo_dir.map(load_undo) {
        Some(Ok(undo)) => Ok(undo),
        Some(Err(e)) => Err(e.to_string()),
        None => Err("Windows does not say where FusionPC keeps its files".to_string()),
    };
    let record = undo.as_ref().ok().and_then(|undo| {
        undo.tweaks
            .iter()
            .find(|(id, _)| id == tweak.id)
            .map(|(_, saved)| saved)
    });
    let off = state(reg, tweak) == State::Off;
    let values = tweak
        .changes
        .iter()
        .map(|c| {
            let put_back = match (&undo, record) {
                (Err(_), _) => PutBack::Unknown,
                (Ok(_), Some(saved)) => saved
                    .iter()
                    .find(|s| {
                        s.hive == c.hive
                            && s.key.eq_ignore_ascii_case(c.key)
                            && s.name.eq_ignore_ascii_case(c.name)
                    })
                    .map_or(PutBack::Left, |s| {
                        PutBack::Saved(s.previous.as_ref().map(crate::registry::describe))
                    }),
                (Ok(_), None) if off => PutBack::SavedWhenOn,
                // As `revert` does: without a record, a shared value stays.
                (Ok(_), None) if c.shared => PutBack::Left,
                (Ok(_), None) => PutBack::Removed,
            };
            ValueChange {
                key: format!("{}\\{}", hive_name(c.hive), c.key),
                name: value_name(c.name).to_string(),
                sets: crate::registry::describe(&c.setting.value()),
                now: reg
                    .get(c.hive, View::Native, c.key, c.name)
                    .map(|found| found.as_ref().map(crate::registry::describe))
                    .map_err(|e| e.to_string()),
                put_back,
            }
        })
        .collect();
    WhatChanges {
        applies_to: builds(tweak),
        values,
        created_keys: tweak
            .created_keys
            .iter()
            .map(|&(hive, key)| CreatedKey {
                key: format!("{}\\{key}", hive_name(hive)),
                // As `revert` does: a record removes only the keys it says were created, and
                // without one the declared keys go; a key there already is never created.
                removed: match (&undo, record) {
                    (Err(_), _) => None,
                    (Ok(_), Some(saved)) => Some(saved.iter().any(|s| {
                        s.hive == hive
                            && is_under(&s.key, key)
                            && s.created.as_deref().is_some_and(|c| is_under(key, c))
                    })),
                    (Ok(_), None) if off => reg
                        .key_exists(hive, View::Native, key)
                        .ok()
                        .map(|there| !there),
                    (Ok(_), None) => Some(true),
                },
            })
            .collect(),
        undo_problem: undo.err(),
    }
}

impl WhatChanges {
    /// The lines the app's Details dialog and `fusionpc-cli tweaks show` print, one per fact.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!("For {}.", self.applies_to)];
        for v in &self.values {
            let now = match &v.now {
                Ok(Some(found)) => format!("now {found}"),
                Ok(None) => "now not set".to_string(),
                Err(e) => format!("what is there now cannot be read ({e})"),
            };
            let back = match &v.put_back {
                PutBack::Saved(Some(old)) => format!("switching off puts back {old}"),
                PutBack::Saved(None) => {
                    "switching off removes it, as it was not there before".to_string()
                }
                PutBack::SavedWhenOn => {
                    "switching on saves what is there now, and switching off puts it back"
                        .to_string()
                }
                PutBack::Removed => {
                    "it was set without FusionPC, so switching off removes it (Windows' default)"
                        .to_string()
                }
                PutBack::Left => "switching off leaves it as it is".to_string(),
                PutBack::Unknown => "what switching off puts back is not known".to_string(),
            };
            lines.push(format!(
                "{}\\{}: sets {}, {now}; {back}.",
                v.key, v.name, v.sets
            ));
        }
        for k in &self.created_keys {
            let what = match k.removed {
                Some(true) => "switching off removes it if nothing else was put there",
                Some(false) => "switching off leaves it",
                None => "whether switching off removes it is not known",
            };
            lines.push(format!("Creates the key {}; {what}.", k.key));
        }
        if let Some(problem) = &self.undo_problem {
            lines.push(format!("The undo record cannot be read: {problem}."));
        }
        lines
    }
}

/// A value's name as people read it: `(Default)` for the unnamed one.
fn value_name(name: &str) -> &str {
    if name.is_empty() { "(Default)" } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::fake::FakeRegistry;
    use crate::testutil::TempDir;

    const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    const CLASSIC_MENU: &str = r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}";
    const CLASSIC_MENU_26H2: &str =
        r"Software\Classes\CLSID\{51668040-5e31-4023-bbe3-149163bd80f1}";

    fn tweak(id: &str) -> &'static Tweak {
        find(id).expect("tweak exists")
    }

    #[test]
    fn the_blank_icon_is_one_transparent_32_pixel_image() {
        let icon = blank_icon();
        assert_eq!(&icon[..6], &[0, 0, 1, 0, 1, 0]);
        assert_eq!((icon[6], icon[7]), (32, 32));
        let size = u32::from_le_bytes(icon[14..18].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(icon[18..22].try_into().unwrap()) as usize;
        assert_eq!(offset + size, icon.len());
        let pixels = &icon[offset + 40..offset + 40 + 32 * 32 * 4];
        assert!(pixels.iter().all(|&b| b == 0));
        assert!(icon[offset + 40 + 32 * 32 * 4..].iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn the_shortcut_arrow_points_to_the_blank_icon_and_needs_admin() {
        let arrow = tweak("no-shortcut-arrow");
        assert!(arrow.needs_admin);
        assert!(matches!(arrow.changes[0].setting, Setting::BlankIcon));
        let text = arrow.changes[0]
            .setting
            .value()
            .as_string()
            .expect("a text value");
        assert!(text.ends_with(r"FusionPC\icons\blank.ico,0"), "{text}");
        let both = r#"{"tweaks":[{"id":"x","name":"X","group":"G","risk":"safe","description":"long enough description here","needs_admin":true,"changes":[{"hive":"local_machine","key":"SOFTWARE\\X","name":"29","string":"a","blank_icon":true}]}]}"#;
        assert!(from_json(both).is_err());
    }

    #[test]
    fn edge_ai_policies_are_switched_off_for_the_whole_pc() {
        // Microsoft's Edge policy pages: disabling BuiltInAIAPIsEnabled blocks websites from the
        // built-in AI APIs; disabling AIGenThemesEnabled takes away AI-made themes.
        for (id, name) in [
            ("no-edge-ai-model", "BuiltInAIAPIsEnabled"),
            ("no-ai-themes-in-edge", "AIGenThemesEnabled"),
        ] {
            let t = tweak(id);
            let c = t
                .changes
                .iter()
                .find(|c| c.name == name)
                .unwrap_or_else(|| panic!("{id} sets {name}"));
            assert_eq!(c.hive, Hive::LocalMachine, "{id}");
            assert_eq!(c.key, r"SOFTWARE\Policies\Microsoft\Edge", "{id}");
            assert!(matches!(c.setting, Setting::Dword(0)), "{id}");
            assert!(t.needs_admin, "{id}");
        }
        assert!(
            presets()
                .iter()
                .any(|p| p.id == "no-ai" && p.tweaks.contains(&"no-ai-themes-in-edge"))
        );
    }

    #[test]
    fn no_restart_while_signed_in_also_schedules_the_installs() {
        // Microsoft: NoAutoRebootWithLoggedOnUsers "applies only when automatic updates are
        // configured to perform scheduled installations of updates" (AUOptions 4). Alone, it
        // does nothing.
        let t = tweak("no-restart-while-signed-in");
        let dword = |name: &str| {
            t.changes
                .iter()
                .find(|c| c.name == name)
                .and_then(|c| match c.setting {
                    Setting::Dword(n) => Some(n),
                    _ => None,
                })
        };
        assert_eq!(dword("AUOptions"), Some(4));
        assert_eq!(dword("NoAutoRebootWithLoggedOnUsers"), Some(1));
        assert!(
            t.changes
                .iter()
                .all(|c| c.hive == Hive::LocalMachine && c.key.ends_with(r"WindowsUpdate\AU"))
        );
    }

    #[test]
    fn an_edge_policy_that_skips_personal_accounts_says_so() {
        // Microsoft's policy pages: "Applies to a profile that is signed in with a Microsoft
        // account: No". Such a switch can read On while that profile still has the feature.
        const SKIP_PERSONAL: [&str; 5] = [
            "AIGenThemesEnabled",
            "BuiltInAIAPIsEnabled",
            "EdgeHistoryAISearchEnabled",
            "HubsSidebarEnabled",
            "CopilotPageContext",
        ];
        for t in all() {
            if t.changes.iter().any(|c| SKIP_PERSONAL.contains(&c.name)) {
                assert!(
                    t.note
                        .is_some_and(|n| n.contains("personal Microsoft account")),
                    "{}: the note must say Edge ignores it there",
                    t.id
                );
            }
        }
        let no_ai = presets().iter().find(|p| p.id == "no-ai").expect("preset");
        assert!(no_ai.description.contains("personal Microsoft account"));
    }

    #[test]
    fn a_schedule_fusionpc_did_not_set_neither_counts_as_on_nor_goes_on_switching_off() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("no-restart-while-signed-in");
        let au = r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU";
        let schedule = || {
            reg.get(Hive::LocalMachine, View::Native, au, "AUOptions")
                .expect("get")
                .and_then(|v| v.as_dword())
        };
        // The person's IT (or another tool) set the same schedule.
        reg.set(
            Hive::LocalMachine,
            View::Native,
            au,
            "AUOptions",
            &Value::dword(4),
        )
        .expect("set");
        assert_eq!(state(&reg, t), State::Off);
        revert(&reg, t, dir.path()).expect("nothing to switch off");
        assert_eq!(schedule(), Some(4));
        // Both set by someone else: the preview says what switching off does, which leaves the
        // schedule and removes the other.
        let reboot = "NoAutoRebootWithLoggedOnUsers";
        reg.set(
            Hive::LocalMachine,
            View::Native,
            au,
            reboot,
            &Value::dword(1),
        )
        .expect("set");
        let shown = what_changes(&reg, t, Some(dir.path()));
        let put_back = |name: &str| {
            shown
                .values
                .iter()
                .find(|v| v.name == name)
                .map(|v| v.put_back.clone())
        };
        assert_eq!(put_back("AUOptions"), Some(PutBack::Left));
        assert_eq!(put_back(reboot), Some(PutBack::Removed));
        revert(&reg, t, dir.path()).expect("switched off");
        assert_eq!(schedule(), Some(4));
        assert_eq!(
            reg.get(Hive::LocalMachine, View::Native, au, reboot)
                .expect("get"),
            None
        );
        // Switched on and off by FusionPC, the record puts back what was there.
        apply(&reg, t, dir.path()).expect("applied");
        assert_eq!(state(&reg, t), State::On);
        revert(&reg, t, dir.path()).expect("reverted");
        assert_eq!(schedule(), Some(4));
        assert_eq!(state(&reg, t), State::Off);
    }

    #[test]
    fn least_diagnostics_also_stops_app_telemetry_and_feedback_questions() {
        // Microsoft's Policy CSP: "Turn off Application Telemetry" is AppCompat\AITEnable = 0;
        // "Do not show feedback notifications" is DataCollection\DoNotShowFeedbackNotifications = 1.
        let t = tweak("minimal-diagnostics");
        for (key, name, want) in [
            (
                r"SOFTWARE\Policies\Microsoft\Windows\DataCollection",
                "AllowTelemetry",
                0,
            ),
            (
                r"SOFTWARE\Policies\Microsoft\Windows\DataCollection",
                "DoNotShowFeedbackNotifications",
                1,
            ),
            (
                r"SOFTWARE\Policies\Microsoft\Windows\AppCompat",
                "AITEnable",
                0,
            ),
        ] {
            let c = t
                .changes
                .iter()
                .find(|c| c.name == name)
                .unwrap_or_else(|| panic!("minimal-diagnostics sets {name}"));
            assert_eq!((c.hive, c.key), (Hive::LocalMachine, key), "{name}");
            assert!(
                matches!(c.setting, Setting::Dword(n) if n == want),
                "{name}"
            );
        }
        assert!(t.needs_admin);
    }

    #[test]
    fn no_two_tweaks_change_the_same_value() {
        // Registry names ignore case. Two owners of one value undo each other: switching both
        // off in turn could leave the first one's value behind.
        let mut seen: Vec<(Hive, String, String, &str)> = Vec::new();
        for t in all() {
            for c in t.changes {
                let value = (c.hive, c.key.to_lowercase(), c.name.to_lowercase());
                if let Some(other) = seen
                    .iter()
                    .find(|s| (s.0, &s.1, &s.2) == (value.0, &value.1, &value.2))
                {
                    panic!(
                        "{} and {} both change {} value \"{}\"",
                        other.3, t.id, c.key, c.name
                    );
                }
                seen.push((value.0, value.1, value.2, t.id));
            }
        }
    }

    #[test]
    fn every_tweak_has_unique_id_changes_and_is_described() {
        let mut ids: Vec<&str> = all().iter().map(|t| t.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), before, "ids are unique");
        for t in all() {
            assert!(
                !t.changes.is_empty() && !t.name.is_empty() && t.description.len() > 20,
                "{}",
                t.id
            );
            assert!(
                t.id.chars().all(|c| c.is_ascii_lowercase() || c == '-'),
                "{}",
                t.id
            );
            for c in t.changes {
                assert!(
                    !c.key.is_empty() && !c.key.starts_with('\\'),
                    "{} {}",
                    t.id,
                    c.key
                );
                assert!(
                    t.needs_admin || c.hive == Hive::CurrentUser,
                    "{}: a machine setting must say it needs administrator rights",
                    t.id
                );
            }
        }
    }

    #[test]
    fn click_to_do_is_off_for_the_whole_pc_and_recall_only_for_the_person() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let places = [
            (
                Hive::CurrentUser,
                r"Software\Policies\Microsoft\Windows\WindowsAI",
            ),
            (
                Hive::LocalMachine,
                r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
            ),
        ];
        let click = tweak("no-click-to-do");
        apply(&reg, click, dir.path()).expect("applied");
        for (hive, key) in places {
            let set = reg.get(hive, View::Native, key, "DisableClickToDo");
            assert_eq!(set.expect("read"), Some(Value::dword(1)), "{hive:?}");
        }
        revert(&reg, click, dir.path()).expect("reverted");
        for (hive, key) in places {
            let left = reg.get(hive, View::Native, key, "DisableClickToDo");
            assert_eq!(left.expect("read"), None, "{hive:?}");
        }
        // Windows deletes saved snapshots when this policy comes on, and no undo brings them
        // back, so it never reaches other accounts on the PC (the review of PR #14).
        let recall = tweak("no-recall-snapshots");
        assert!(recall.changes.iter().all(|c| c.hive == Hive::CurrentUser));
        let note = recall.note.expect("note");
        assert!(
            note.contains("deletes the snapshots already saved"),
            "{note}"
        );
    }

    #[test]
    fn what_windows_locks_without_activation_is_only_switched_off_there() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("dark-mode");
        assert!(t.needs_activation);
        // On before Windows lost its activation: switching off still puts back what was there.
        apply(&reg, t, dir.path()).expect("applied while activated");
        ACTIVATED.with(|a| a.set(false));
        revert(&reg, t, dir.path()).expect("switching off is allowed");
        let refused = apply(&reg, t, dir.path()).expect_err("refused");
        assert_eq!(refused.to_string(), NEEDS_ACTIVATION);
        assert_eq!(state(&reg, t), State::Off, "nothing was written");
        // Not locked by Windows: changed as ever.
        apply(&reg, tweak("faster-menus"), dir.path()).expect("not locked");
        ACTIVATED.with(|a| a.set(true));
        apply(&reg, t, dir.path()).expect("activated now, asked again");
    }

    #[test]
    fn a_preset_puts_back_what_windows_locks_even_without_activation() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let preset = Preset {
            id: "looks",
            name: "Looks",
            description: "Dark mode, for a test of switching a preset off.",
            tweaks: &["dark-mode"],
        };
        let done = apply_preset(&reg, &preset, dir.path(), None, true);
        assert_eq!(done.done, ["dark-mode"]);
        ACTIVATED.with(|a| a.set(false));
        let refused = apply_preset(&reg, &preset, dir.path(), None, true);
        assert_eq!(
            refused.skipped,
            [("dark-mode", "needs an activated Windows")]
        );
        let back = revert_preset(&reg, &preset, dir.path(), None, true);
        ACTIVATED.with(|a| a.set(true));
        assert_eq!(back.done, ["dark-mode"], "switching off is never stopped");
        assert_eq!(state(&reg, tweak("dark-mode")), State::Off);
    }

    #[test]
    fn what_a_change_needs_before_it_shows_matches_its_note() {
        for t in all() {
            let note = t
                .note
                .unwrap_or_default()
                .to_lowercase()
                .replace("signing out", "sign out");
            match t.finish {
                Some(Finish::SignOut) => assert!(note.contains("sign out"), "{}", t.id),
                Some(Finish::Restart) => assert!(note.contains("restart"), "{}", t.id),
                None => assert!(
                    !note.contains("sign out") && !note.contains("takes effect after"),
                    "{}: its note says it needs a sign-out or a restart; say which in finish",
                    t.id
                ),
            }
        }
    }

    #[test]
    fn only_personalization_settings_need_activation() {
        let locked: Vec<_> = all()
            .iter()
            .filter(|t| t.needs_activation)
            .map(|t| t.id)
            .collect();
        assert_eq!(locked, ["dark-mode", "accent-on-taskbar"]);
    }

    #[test]
    fn applying_sets_the_values_and_reverting_puts_back_what_was_there() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("faster-menus");
        // The person had set 250 by hand before.
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Control Panel\Desktop",
            "MenuShowDelay",
            "250",
        );
        assert_eq!(state(&reg, t), State::Off);
        apply(&reg, t, dir.path()).expect("applied");
        assert_eq!(state(&reg, t), State::On);
        revert(&reg, t, dir.path()).expect("reverted");
        let back = reg
            .get(
                Hive::CurrentUser,
                View::Native,
                r"Control Panel\Desktop",
                "MenuShowDelay",
            )
            .expect("get")
            .and_then(|v| v.as_string());
        assert_eq!(
            back.as_deref(),
            Some("250"),
            "their own value comes back, not the default"
        );
        assert_eq!(state(&reg, t), State::Off);
    }

    #[test]
    fn what_changes_follows_the_undo_record_through_on_and_off() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("faster-menus");
        reg.put_string(
            Hive::CurrentUser,
            View::Native,
            r"Control Panel\Desktop",
            "MenuShowDelay",
            "250",
        );
        let before = what_changes(&reg, t, Some(dir.path()));
        let v = &before.values[0];
        assert_eq!(v.key, r"HKEY_CURRENT_USER\Control Panel\Desktop");
        assert_eq!(v.name, "MenuShowDelay");
        assert_eq!(v.sets, "\"100\"");
        assert_eq!(v.now, Ok(Some("\"250\"".into())));
        assert_eq!(v.put_back, PutBack::SavedWhenOn);
        assert_eq!(before.undo_problem, None);

        apply(&reg, t, dir.path()).expect("applied");
        let on = what_changes(&reg, t, Some(dir.path()));
        assert_eq!(on.values[0].now, Ok(Some("\"100\"".into())));
        assert_eq!(
            on.values[0].put_back,
            PutBack::Saved(Some("\"250\"".into()))
        );
        assert!(
            on.lines()[1].ends_with("switching off puts back \"250\"."),
            "{:?}",
            on.lines()
        );

        revert(&reg, t, dir.path()).expect("reverted");
        assert_eq!(what_changes(&reg, t, Some(dir.path())), before);
    }

    #[test]
    fn what_changes_says_a_value_that_was_not_there_is_removed() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("no-advertising-id");
        apply(&reg, t, dir.path()).expect("applied");
        let on = what_changes(&reg, t, Some(dir.path()));
        assert_eq!(on.values[0].put_back, PutBack::Saved(None));
        // Set the same way without FusionPC: no record, so switching off removes it.
        let elsewhere = TempDir::new();
        let set_by_hand = what_changes(&reg, t, Some(elsewhere.path()));
        assert_eq!(set_by_hand.values[0].put_back, PutBack::Removed);
    }

    #[test]
    fn what_changes_says_when_the_record_cannot_be_read_or_misses_a_value() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("classic-context-menu");
        assert_eq!(t.changes.len(), 2);
        apply(&reg, t, dir.path()).expect("applied");
        // A record written before FusionPC gave the tweak its second value.
        let mut undo = load_undo(dir.path()).expect("undo");
        undo.tweaks[0].1.truncate(1);
        save_undo(dir.path(), &undo).expect("saved");
        let older = what_changes(&reg, t, Some(dir.path()));
        assert_eq!(older.values[0].put_back, PutBack::Saved(None));
        assert_eq!(older.values[1].put_back, PutBack::Left);
        assert_eq!(older.values[0].name, "(Default)");
        let removed: Vec<Option<bool>> = older.created_keys.iter().map(|k| k.removed).collect();
        assert_eq!(
            removed,
            [Some(true), Some(false)],
            "only the recorded key goes"
        );
        // Off, with one key already there: switching on will not create it, so it stays.
        let fresh = FakeRegistry::default();
        fresh.put_string(Hive::CurrentUser, View::Native, CLASSIC_MENU, "other", "x");
        let off = what_changes(&fresh, t, Some(TempDir::new().path()));
        let removed: Vec<Option<bool>> = off.created_keys.iter().map(|k| k.removed).collect();
        assert_eq!(removed, [Some(false), Some(true)]);
        assert!(older.applies_to.contains("22000"), "{}", older.applies_to);

        fs::write(undo_path(dir.path()), "not json").expect("damaged");
        let damaged = what_changes(&reg, t, Some(dir.path()));
        assert!(
            damaged
                .values
                .iter()
                .all(|v| v.put_back == PutBack::Unknown)
        );
        assert!(damaged.undo_problem.is_some());
        let nowhere = what_changes(&reg, t, None);
        assert_eq!(nowhere.values[0].put_back, PutBack::Unknown);
        assert!(
            nowhere
                .lines()
                .last()
                .is_some_and(|l| l.contains("cannot be read")),
            "{:?}",
            nowhere.lines()
        );
    }

    /// A registry whose reads fail, as one the user may not read does.
    struct Unreadable;

    impl Registry for Unreadable {
        fn subkeys(&self, _: Hive, _: View, _: &str) -> io::Result<Vec<String>> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
        fn values(&self, _: Hive, _: View, _: &str) -> io::Result<Vec<(String, Value)>> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
        fn get(&self, _: Hive, _: View, _: &str, _: &str) -> io::Result<Option<Value>> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
        fn set(&self, _: Hive, _: View, _: &str, _: &str, _: &Value) -> io::Result<()> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
        fn delete_value(&self, _: Hive, _: View, _: &str, _: &str) -> io::Result<()> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
        fn delete_key(&self, _: Hive, _: View, _: &str) -> io::Result<()> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
        fn key_exists(&self, _: Hive, _: View, _: &str) -> io::Result<bool> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
    }

    #[test]
    fn what_changes_says_a_read_that_failed_not_that_nothing_is_there() {
        let t = tweak("classic-context-menu");
        let said = what_changes(&Unreadable, t, Some(TempDir::new().path()));
        assert!(said.values.iter().all(|v| v.now.is_err()));
        assert!(said.created_keys.iter().all(|k| k.removed.is_none()));
        let lines = said.lines();
        assert!(
            lines[1].contains("what is there now cannot be read") && !lines[1].contains("not set"),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .all(|l| !l.contains("switching off leaves it;")),
            "{lines:?}"
        );
        // Nothing there, read without a failure, is still said as not set.
        let empty = what_changes(&FakeRegistry::default(), t, Some(TempDir::new().path()));
        assert!(
            empty.lines()[1].contains("now not set"),
            "{:?}",
            empty.lines()
        );
    }

    #[test]
    fn what_changes_has_a_line_for_every_value_and_key_of_every_tweak() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        for t in all() {
            let said = what_changes(&reg, t, Some(dir.path()));
            assert_eq!(
                said.lines().len(),
                1 + t.changes.len() + t.created_keys.len(),
                "{}",
                t.id
            );
            assert!(
                said.values
                    .iter()
                    .all(|v| v.put_back == PutBack::SavedWhenOn && v.now == Ok(None)),
                "{}",
                t.id
            );
        }
    }

    #[test]
    fn a_value_that_did_not_exist_is_deleted_again_on_revert() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("no-advertising-id");
        apply(&reg, t, dir.path()).expect("applied");
        assert_eq!(state(&reg, t), State::On);
        revert(&reg, t, dir.path()).expect("reverted");
        assert!(
            reg.get(Hive::CurrentUser, View::Native, t.changes[0].key, "Enabled")
                .expect("get")
                .is_none()
        );
    }

    const EDGE: &str = r"Software\Policies\Microsoft\Edge";

    #[test]
    fn keys_created_on_apply_are_removed_on_revert_when_left_empty() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("no-copilot-in-edge");
        // Policies\Microsoft is there already; Edge is not.
        let microsoft = r"Software\Policies\Microsoft";
        reg.put(
            Hive::CurrentUser,
            View::Native,
            microsoft,
            "Keep",
            Value::dword(1),
        );
        apply(&reg, t, dir.path()).expect("applied");
        assert!(reg.has_key(Hive::CurrentUser, View::Native, EDGE));
        revert(&reg, t, dir.path()).expect("reverted");
        assert!(!reg.has_key(Hive::CurrentUser, View::Native, EDGE));
        assert!(reg.has_key(Hive::CurrentUser, View::Native, microsoft));
    }

    #[test]
    fn a_created_key_that_gained_other_values_stays() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("no-copilot-in-edge");
        apply(&reg, t, dir.path()).expect("applied");
        // Something else (a company policy, another tool) wrote there meanwhile.
        reg.put(
            Hive::CurrentUser,
            View::Native,
            EDGE,
            "HomepageLocation",
            Value::string("x"),
        );
        revert(&reg, t, dir.path()).expect("reverted");
        assert!(reg.has_key(Hive::CurrentUser, View::Native, EDGE));
        assert!(
            reg.get(Hive::CurrentUser, View::Native, EDGE, "HubsSidebarEnabled")
                .expect("get")
                .is_none()
        );
    }

    #[test]
    fn a_key_that_existed_before_stays_even_when_empty() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("no-copilot-in-edge");
        reg.put(
            Hive::CurrentUser,
            View::Native,
            EDGE,
            "Old",
            Value::dword(1),
        );
        reg.delete_value(Hive::CurrentUser, View::Native, EDGE, "Old")
            .expect("delete");
        apply(&reg, t, dir.path()).expect("applied");
        revert(&reg, t, dir.path()).expect("reverted");
        assert!(reg.has_key(Hive::CurrentUser, View::Native, EDGE));
    }

    #[test]
    fn undo_records_written_before_keys_were_tracked_still_read() {
        let dir = TempDir::new();
        fs::write(
            undo_path(dir.path()),
            r#"{"tweaks":[["x",[{"hive":"CurrentUser","key":"A\\B","name":"N","previous":null}]]]}"#,
        )
        .expect("write");
        let undo = load_undo(dir.path()).expect("read");
        assert!(undo.tweaks[0].1[0].created.is_none());
    }

    #[test]
    fn applying_twice_keeps_the_first_undo_record() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("show-hidden-files");
        reg.put(
            Hive::CurrentUser,
            View::Native,
            ADVANCED,
            "Hidden",
            Value::dword(2),
        );
        apply(&reg, t, dir.path()).expect("first");
        apply(&reg, t, dir.path()).expect("second");
        revert(&reg, t, dir.path()).expect("reverted");
        let back = reg
            .get(Hive::CurrentUser, View::Native, ADVANCED, "Hidden")
            .expect("get");
        assert_eq!(
            back.and_then(|v| v.as_dword()),
            Some(2),
            "the original, not the first tweak value"
        );
    }

    #[test]
    fn a_tweak_that_creates_a_key_removes_it_on_revert() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("classic-context-menu");
        apply(&reg, t, dir.path()).expect("applied");
        assert!(reg.has_key(Hive::CurrentUser, View::Native, CLASSIC_MENU));
        assert!(reg.has_key(Hive::CurrentUser, View::Native, CLASSIC_MENU_26H2));
        assert_eq!(state(&reg, t), State::On);
        revert(&reg, t, dir.path()).expect("reverted");
        assert!(!reg.has_key(Hive::CurrentUser, View::Native, CLASSIC_MENU));
        assert!(!reg.has_key(Hive::CurrentUser, View::Native, CLASSIC_MENU_26H2));
    }

    #[test]
    fn switching_on_again_after_an_update_records_the_new_change_too() {
        // Switched on by 0.1.0, whose record holds only the first key; this version also writes
        // the 26H2 key, which switching off must take away as well.
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let old = format!(r"{CLASSIC_MENU}\InprocServer32");
        reg.put(Hive::CurrentUser, View::Native, &old, "", Value::string(""));
        let record = UndoFile {
            tweaks: vec![(
                "classic-context-menu".to_string(),
                vec![Saved {
                    hive: Hive::CurrentUser,
                    key: old.clone(),
                    name: String::new(),
                    previous: None,
                    created: Some(CLASSIC_MENU.to_string()),
                }],
            )],
        };
        save_undo(dir.path(), &record).expect("saved");
        let t = tweak("classic-context-menu");
        apply(&reg, t, dir.path()).expect("applied");
        assert_eq!(state(&reg, t), State::On);
        revert(&reg, t, dir.path()).expect("reverted");
        assert!(!reg.has_key(Hive::CurrentUser, View::Native, CLASSIC_MENU));
        assert!(!reg.has_key(Hive::CurrentUser, View::Native, CLASSIC_MENU_26H2));
    }

    #[test]
    fn keys_that_were_there_before_stay_after_switching_off_even_empty() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let inproc = format!(r"{CLASSIC_MENU}\InprocServer32");
        // Both keys there, empty, before the tweak.
        reg.put(
            Hive::CurrentUser,
            View::Native,
            &inproc,
            "x",
            Value::dword(1),
        );
        reg.delete_value(Hive::CurrentUser, View::Native, &inproc, "x")
            .expect("emptied");
        let t = tweak("classic-context-menu");
        apply(&reg, t, dir.path()).expect("applied");
        revert(&reg, t, dir.path()).expect("reverted");
        assert!(reg.has_key(Hive::CurrentUser, View::Native, &inproc));
        assert!(!reg.has_key(Hive::CurrentUser, View::Native, CLASSIC_MENU_26H2));
    }

    #[test]
    fn the_full_menu_set_only_the_old_way_reads_as_partly_on() {
        // Windows 11 26H2 also needs the second key, so a menu set the 0.1.0 way is not all on.
        let reg = FakeRegistry::default();
        let old = format!(r"{CLASSIC_MENU}\InprocServer32");
        reg.put(Hive::CurrentUser, View::Native, &old, "", Value::string(""));
        assert_eq!(state(&reg, tweak("classic-context-menu")), State::Partly);
    }

    #[test]
    fn a_created_key_something_else_filled_stays_on_revert() {
        for record in [true, false] {
            let reg = FakeRegistry::default();
            let dir = TempDir::new();
            let t = tweak("classic-context-menu");
            if record {
                apply(&reg, t, dir.path()).expect("applied");
            } else {
                for c in t.changes {
                    reg.put(c.hive, View::Native, c.key, c.name, Value::string(""));
                }
            }
            let other = format!(r"{CLASSIC_MENU_26H2}\InprocServer32");
            reg.put(
                Hive::CurrentUser,
                View::Native,
                &other,
                "ThreadingModel",
                Value::string("Both"),
            );
            revert(&reg, t, dir.path()).expect("reverted");
            assert!(
                !reg.has_key(Hive::CurrentUser, View::Native, CLASSIC_MENU),
                "{record}"
            );
            assert!(
                reg.has_key(Hive::CurrentUser, View::Native, &other),
                "{record}"
            );
            assert!(
                reg.get(Hive::CurrentUser, View::Native, &other, "")
                    .expect("get")
                    .is_none(),
                "{record}"
            );
        }
    }

    #[test]
    fn a_created_key_must_hold_one_of_the_changes() {
        let stray = r#"{"tweaks":[{"id":"x","name":"X","group":"G","risk":"safe","description":"long enough description here","created_keys":[{"hive":"current_user","key":"Software\\Y"}],"changes":[{"hive":"current_user","key":"Software\\X","name":"a","dword":1}]}]}"#;
        assert!(from_json(stray).unwrap_err().contains("holds none"));
        assert!(is_under(r"Software\X\Sub", r"software\x"));
        assert!(!is_under(r"Software\XY", r"Software\X"));
    }

    #[test]
    fn partly_applied_tweaks_are_reported_as_such_and_reverting_without_a_record_restores_defaults()
    {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let t = tweak("no-game-recording");
        reg.put(
            Hive::CurrentUser,
            View::Native,
            r"System\GameConfigStore",
            "GameDVR_Enabled",
            Value::dword(0),
        );
        assert_eq!(state(&reg, t), State::Partly);
        revert(&reg, t, dir.path()).expect("reverted without a record");
        assert_eq!(state(&reg, t), State::Off);
    }

    #[test]
    fn nothing_is_changed_if_the_undo_record_cannot_be_saved() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let blocker = dir.write("blocked", 1);
        let t = tweak("faster-menus");
        assert!(apply(&reg, t, &blocker).is_err());
        assert!(reg.writes.borrow().is_empty());
    }

    #[test]
    fn a_damaged_undo_file_stops_changes_instead_of_overwriting_it() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        fs::write(undo_path(dir.path()), "{ nope").expect("write");
        assert!(apply(&reg, tweak("faster-menus"), dir.path()).is_err());
        assert!(reg.writes.borrow().is_empty());
        assert_eq!(
            fs::read_to_string(undo_path(dir.path())).expect("read"),
            "{ nope"
        );
    }

    #[test]
    fn tweaks_for_newer_windows_are_hidden_on_older_builds() {
        let ids = |build| available(build).iter().map(|t| t.id).collect::<Vec<_>>();
        assert!(!ids(Some(19_045)).contains(&"classic-context-menu"));
        assert!(ids(Some(26_200)).contains(&"classic-context-menu"));
        assert!(
            ids(None).contains(&"classic-context-menu"),
            "unknown build: show everything"
        );
    }

    #[test]
    fn the_shipped_catalog_parses_and_is_large_enough_to_be_useful() {
        let parsed = from_json(DEFAULT_TWEAKS_JSON).expect("the shipped catalog is valid");
        assert!(parsed.tweaks.len() >= 30, "{}", parsed.tweaks.len());
        assert!(parsed.presets.len() >= 4);
        assert_eq!(
            all().len(),
            parsed.tweaks.len(),
            "catalog() reads the same file"
        );
        for group in [
            "Explorer",
            "Taskbar",
            "Speed",
            "Gaming",
            "Privacy",
            "Notifications",
            "Behaviour",
            "AI",
            "Updates",
        ] {
            assert!(all().iter().any(|t| t.group == group), "{group}");
        }
    }

    #[test]
    fn a_catalog_with_a_mistake_is_refused_with_the_reason() {
        let good = r#"{"tweaks":[{"id":"a-b","name":"A","group":"G","risk":"safe","description":"A long enough description.","changes":[{"hive":"current_user","key":"Software\\X","name":"V","dword":1}]}]}"#;
        assert!(from_json(good).is_ok());
        let bad = [
            (good.replace("a-b", "A_B"), "id"),
            (good.replace("current_user", "local_machine"), "administrator"),
            (good.replace(r#""dword":1"#, r#""dword":1,"string":"x""#), "exactly one"),
            (good.replace("A long enough description.", "short"), "description"),
            (good.replace(r#""changes":[{"hive":"current_user","key":"Software\\X","name":"V","dword":1}]"#, r#""changes":[]"#), "no changes"),
            (good.replace("Software\\\\X", "\\\\Software"), "key"),
            (good.replace(r#""description""#, r#""surprise":1,"description""#), "unknown field"),
            (good.replace(r#""group":"G""#, r#""group":"G","min_build":200,"max_build":100"#), "min_build"),
            (good.replace(r#""risk":"safe","#, ""), "risk"),
            (good.replace(r#""risk":"safe""#, r#""risk":"risky""#), "unknown variant"),
        ];
        for (text, word) in bad {
            let err = from_json(&text).expect_err("refused");
            assert!(err.contains(word), "{word}: {err}");
        }
        let direct = format!(
            "{},\"presets\":[{{\"id\":\"p\",\"name\":\"P\",\"description\":\"A long enough description.\",\"tweaks\":[\"a-b\"]}}]}}",
            &good[..good.len() - 1]
        );
        assert_eq!(from_json(&direct).expect("valid preset").presets.len(), 1);
        assert!(from_json(&direct.replace(r#"["a-b"]"#, r#"["nope"]"#)).is_err());
        assert!(from_json(&direct.replace(r#"["a-b"]"#, r#"["a-b","a-b"]"#)).is_err());
    }

    #[test]
    fn a_not_recommended_tweak_is_caution_and_no_preset_may_include_a_caution_one() {
        let warned = r#"{"tweaks":[{"id":"a-b","name":"A","group":"G","risk":"safe","description":"A long enough description.","warning":"Risky.","changes":[{"hive":"current_user","key":"Software\\X","name":"V","dword":1}]}]}"#;
        let error = from_json(warned).expect_err("refused");
        assert!(error.contains("must be caution"), "{error}");
        assert!(from_json(&warned.replace(r#""safe""#, r#""caution""#)).is_ok());

        let text = r#"{"tweaks":[{"id":"a-b","name":"A","group":"G","risk":"caution","description":"A long enough description.","changes":[{"hive":"current_user","key":"Software\\X","name":"V","dword":1}]}],
            "presets":[{"id":"p","name":"P","description":"A long enough description.","tweaks":["a-b"]}]}"#;
        let error = from_json(text).expect_err("refused");
        assert!(error.contains("is caution"), "{error}");
        assert!(from_json(&text.replace(r#""caution""#, r#""moderate""#)).is_ok());

        let stop = tweak("no-automatic-updates");
        assert!(stop.warning.is_some() && stop.risk == Risk::Caution);
    }

    #[test]
    fn every_level_is_used_and_the_levels_run_from_least_to_most() {
        for level in Risk::ALL {
            assert!(all().iter().any(|t| t.risk == level), "{level:?}");
            assert!(!level.label().is_empty() && level.meaning().ends_with('.'));
        }
        assert!(Risk::Cosmetic < Risk::Safe && Risk::Safe < Risk::Moderate);
        assert!(Risk::Moderate < Risk::Caution);
        // A tweak whose note says what stops working is at least moderate; spot checks.
        assert_eq!(tweak("no-camera-for-apps").risk, Risk::Moderate);
        assert_eq!(tweak("dark-mode").risk, Risk::Cosmetic);
        // Each of these switches off something people use, so none may be Safe (the review of
        // PR #12): a Moderate one says what in its note or description.
        for id in [
            "no-app-launch-tracking",
            "no-sticky-keys-prompt",
            "no-window-snapping",
            "no-password-reveal",
            "no-widgets",
            "no-steps-recorder",
            "no-fast-startup",
            "no-recall-snapshots",
            "no-click-to-do",
            "no-windows-copilot",
            "no-ai-in-paint",
            "no-ai-in-notepad",
        ] {
            assert_eq!(tweak(id).risk, Risk::Moderate, "{id}");
        }
    }

    #[test]
    fn builds_outside_a_tweaks_range_hide_it() {
        let t = tweak("taskbar-left");
        assert!(!t.fits(Some(19_045)) && t.fits(Some(22_000)) && t.fits(None));
        let capped = Tweak {
            max_build: Some(22_000),
            ..*t
        };
        assert!(capped.fits(Some(22_000)) && !capped.fits(Some(26_100)));
    }

    #[test]
    fn a_preset_applies_what_fits_skips_the_rest_and_reverts_cleanly() {
        let reg = FakeRegistry::default();
        let dir = TempDir::new();
        let preset = find_preset("privacy-first").expect("preset");
        let plan = plan_preset(preset, Some(26_200), false);
        let skipped: Vec<&str> = plan.skip.iter().map(|(t, _)| t.id).collect();
        assert_eq!(
            skipped,
            [
                "no-web-search-in-start",
                "no-activity-history",
                "minimal-diagnostics",
                "no-steps-recorder",
                "no-update-sharing",
                "no-settings-sync"
            ]
        );
        assert!(
            plan.skip
                .iter()
                .all(|(_, why)| why.contains("administrator"))
        );
        let done = apply_preset(&reg, preset, dir.path(), Some(26_200), false);
        assert!(done.failed.is_empty(), "{:?}", done.failed);
        assert_eq!(done.done.len(), preset.tweaks.len() - skipped.len());
        for id in &done.done {
            assert_eq!(state(&reg, tweak(id)), State::On, "{id}");
        }
        let undone = revert_preset(&reg, preset, dir.path(), Some(26_200), false);
        assert_eq!(undone.done.len(), done.done.len());
        for id in &done.done {
            assert_eq!(state(&reg, tweak(id)), State::Off, "{id}");
        }
        // As administrator everything is included.
        let all_plan = plan_preset(preset, Some(26_200), true);
        assert!(all_plan.skip.is_empty());
        // A build that is too old skips the tweaks that need a newer one.
        let faster = find_preset("tidy-explorer").expect("preset");
        assert!(plan_preset(faster, Some(10_240), false).skip.is_empty());
    }

    #[test]
    fn the_checked_in_tweak_list_is_up_to_date() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/tweaks.md");
        let on_disk = fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert_eq!(
            on_disk,
            markdown(),
            "docs/tweaks.md is out of date: run `cargo xtask guide`"
        );
    }

    #[test]
    fn every_preset_member_exists_and_no_preset_is_empty() {
        for preset in presets() {
            assert!(!preset.tweaks.is_empty(), "{}", preset.id);
            for id in preset.tweaks {
                assert!(find(id).is_some(), "{} names {id}", preset.id);
            }
        }
    }

    mod hostile_undo_files {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(64))]

            /// Whatever is in the undo file, applying either works from a sound file or stops
            /// without touching the registry or overwriting the file.
            #[test]
            fn an_undo_file_with_any_content_never_panics_and_is_never_overwritten_when_unusable(
                content in ".{0,300}"
            ) {
                let reg = FakeRegistry::default();
                let dir = TempDir::new();
                fs::write(undo_path(dir.path()), &content).expect("write");
                let outcome = apply(&reg, tweak("faster-menus"), dir.path());
                if outcome.is_err() {
                    prop_assert!(reg.writes.borrow().is_empty());
                    prop_assert_eq!(
                        fs::read_to_string(undo_path(dir.path())).expect("read"),
                        content
                    );
                }
            }
        }

        #[test]
        fn nasty_but_valid_looking_json_is_handled() {
            for content in [
                "null",
                "[]",
                r#"{"tweaks":null}"#,
                r#"{"tweaks":[["x",[{"hive":"Nope","key":1}]]]}"#,
                r#"{"tweaks":[["faster-menus",[{"hive":"CurrentUser","key":"A","name":"B","previous":{"kind":4294967295,"data":[1,2,3]}}]]]}"#,
                "\u{feff}{\"tweaks\":[]}",
                "{\"tweaks\":[]}\u{0}",
            ] {
                let reg = FakeRegistry::default();
                let dir = TempDir::new();
                fs::write(undo_path(dir.path()), content).expect("write");
                // Must not panic, whatever the answer.
                let _ = apply(&reg, tweak("faster-menus"), dir.path());
                let _ = revert(&reg, tweak("faster-menus"), dir.path());
            }
        }
    }

    #[test]
    fn every_tweak_switches_on_and_back_off_leaving_nothing_behind() {
        // The blank icon is a real file under ProgramData, written on switching on; its own test
        // covers that tweak.
        let plain = all().iter().filter(|t| {
            !t.changes
                .iter()
                .any(|c| matches!(c.setting, Setting::BlankIcon))
        });
        for t in plain {
            let reg = FakeRegistry::default();
            let dir = TempDir::new();
            apply(&reg, t, dir.path()).unwrap_or_else(|e| panic!("{}: {e}", t.id));
            assert_eq!(state(&reg, t), State::On, "{}", t.id);
            revert(&reg, t, dir.path()).unwrap_or_else(|e| panic!("{}: {e}", t.id));
            assert_eq!(state(&reg, t), State::Off, "{}", t.id);
            for c in t.changes {
                // Every key the tweak made on an empty registry is gone again.
                assert!(
                    !reg.has_key(c.hive, View::Native, c.key),
                    "{}: {} left",
                    t.id,
                    c.key
                );
            }
        }
    }

    #[test]
    fn tweaks_of_one_group_are_listed_together_whatever_order_the_file_has() {
        let mut seen: Vec<&str> = Vec::new();
        for t in all() {
            if seen.last() != Some(&t.group) {
                assert!(
                    !seen.contains(&t.group),
                    "{} appears in two places",
                    t.group
                );
                seen.push(t.group);
            }
        }
    }
}
