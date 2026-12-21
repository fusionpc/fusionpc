//! Installing programs from a reviewed catalog (`config/programs.json`), through Windows Package
//! Manager (WinGet's COM interface) only. FusionPC never downloads an installer itself: WinGet
//! fetches each program from its own `winget` source, or from the Microsoft Store's (`msstore`)
//! for the few programs only published there.
//!
//! Only programs in the catalog can be installed, by their exact id, so a typo or a crafted id
//! never reaches WinGet. Sets are named lists of catalog programs ("Fresh PC", "Gaming") installed
//! one after another.

use std::io;

use serde::{Deserialize, Serialize};

use crate::updater::valid_id;

/// The shipped catalog, embedded so every front end has it without a file on disk.
pub const PROGRAMS_JSON: &str = include_str!("../../../config/programs.json");

/// Version of the programs catalog format this build understands.
pub const PROGRAMS_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    /// The winget package id, like `Mozilla.Firefox`.
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    /// The program's own website, always `https://`.
    #[serde(default)]
    pub homepage: String,
    /// For an antivirus: the vendor's own page about its removal tool, always `https://`. FusionPC
    /// only opens it; the person downloads and runs the tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removal_page: Option<String>,
    /// `msstore` for a program WinGet only has in the Microsoft Store's catalog; else the
    /// `winget` source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// The vendor's removal tool page for the antivirus a program of this display name belongs to:
/// the catalog antivirus whose first word (at least 3 letters) is the program's first word.
pub fn removal_page_for(display_name: &str) -> Option<String> {
    let first = |text: &str| {
        text.split_whitespace()
            .next()
            .map(|w| {
                w.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .filter(|w| w.chars().count() >= 3)
    };
    let wanted = first(display_name)?;
    catalog()
        .programs
        .iter()
        .filter(|p| p.category == "antivirus")
        .find(|p| first(&p.name).as_deref() == Some(wanted.as_str()))
        .and_then(|p| p.removal_page.clone())
}

/// The one other WinGet source a catalog program may name.
pub const STORE: &str = "msstore";

/// Whether `url` is fit to hand to the browser as a program's website: `https://`, a host, and
/// nothing that could break out of a command line.
pub fn valid_homepage(url: &str) -> bool {
    url.strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .is_some_and(|host| host.contains('.'))
        && url.len() <= 300
        && url
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '<' | '>' | '\\' | '^' | '`' | '|'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Set {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Catalog program ids, installed in this order.
    pub programs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Programs {
    pub version: u32,
    pub categories: Vec<Category>,
    pub programs: Vec<Program>,
    pub sets: Vec<Set>,
}

/// Reads and checks a catalog: a known version, valid and unique ids, a known category, a
/// description and an https website for every program, and sets that only name catalog programs.
pub fn parse(json: &str) -> Result<Programs, String> {
    let catalog: Programs = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if catalog.version != PROGRAMS_VERSION {
        return Err(format!(
            "catalog version {} is not {PROGRAMS_VERSION}",
            catalog.version
        ));
    }
    for (index, program) in catalog.programs.iter().enumerate() {
        if !valid_id(&program.id) {
            return Err(format!("{:?} is not a package id", program.id));
        }
        if catalog.programs[..index]
            .iter()
            .any(|p| p.id.eq_ignore_ascii_case(&program.id))
        {
            return Err(format!("{} is listed twice", program.id));
        }
        if program.name.trim().is_empty() || program.description.trim().is_empty() {
            return Err(format!("{} needs a name and a description", program.id));
        }
        if !valid_homepage(&program.homepage) {
            return Err(format!(
                "{} needs its website as an https address, not {:?}",
                program.id, program.homepage
            ));
        }
        if let Some(page) = &program.removal_page
            && !valid_homepage(page)
        {
            return Err(format!(
                "{} needs its removal page as an https address, not {page:?}",
                program.id
            ));
        }
        if program.source.as_deref().is_some_and(|s| s != STORE) {
            return Err(format!(
                "{} names the source {:?}; only {STORE:?} may be named",
                program.id, program.source
            ));
        }
        if !catalog.categories.iter().any(|c| c.id == program.category) {
            return Err(format!(
                "{} is in an unknown category {:?}",
                program.id, program.category
            ));
        }
    }
    for set in &catalog.sets {
        if set.programs.is_empty() {
            return Err(format!("the set {} is empty", set.id));
        }
        for id in &set.programs {
            if !catalog.programs.iter().any(|p| &p.id == id) {
                return Err(format!(
                    "the set {} names {id}, which is not in the catalog",
                    set.id
                ));
            }
        }
    }
    Ok(catalog)
}

/// The shipped catalog. It is checked by the tests, so this only fails on a broken build.
pub fn catalog() -> Programs {
    parse(PROGRAMS_JSON).unwrap_or(Programs {
        version: PROGRAMS_VERSION,
        categories: Vec::new(),
        programs: Vec::new(),
        sets: Vec::new(),
    })
}

impl Programs {
    /// A program by its id or its name, ignoring case.
    pub fn find(&self, id: &str) -> Option<&Program> {
        self.programs
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(id))
            .or_else(|| {
                self.programs
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(id.trim()))
            })
    }

    /// A set by its id or name, ignoring case.
    pub fn set(&self, name: &str) -> Option<&Set> {
        self.sets
            .iter()
            .find(|s| s.id.eq_ignore_ascii_case(name) || s.name.eq_ignore_ascii_case(name))
    }

    pub fn category_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.categories
            .iter()
            .find(|c| c.id == id)
            .map_or(id, |c| c.name.as_str())
    }

    /// Programs whose name, id, description or category holds every word of `query`.
    pub fn search(&self, query: &str) -> Vec<&Program> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        self.programs
            .iter()
            .filter(|p| {
                let text = format!(
                    "{} {} {} {}",
                    p.name,
                    p.id,
                    p.description,
                    self.category_name(&p.category)
                )
                .to_lowercase();
                words.iter().all(|w| text.contains(w))
            })
            .collect()
    }
}

/// What installing one catalog program does, for `--dry-run` and the review, or `None` for
/// anything outside the catalog.
pub fn describe(id: &str) -> Option<String> {
    let catalog = catalog();
    let program = catalog.find(id)?;
    let source = match program.source.as_deref() {
        Some(STORE) => "the Microsoft Store",
        _ => "the winget source",
    };
    Some(format!(
        "{} from {source}, silently, its agreements accepted",
        program.id
    ))
}

/// Installs one catalog program through WinGet's COM interface. Minutes; the program's installer
/// may ask for administrator rights.
pub fn install(id: &str) -> io::Result<()> {
    install_with(
        id,
        &|id| match catalog().find(id).and_then(|p| p.source.as_deref()) {
            Some(STORE) => crate::winget::install_from_store(id),
            _ => crate::winget::install(id),
        },
    )
}

/// Installs a catalog program that is already on this PC once more, to put back what a half
/// removal took. Only ids in the catalog reach WinGet.
pub fn reinstall(id: &str) -> io::Result<()> {
    install_with(id, &|id| {
        let store = catalog().find(id).and_then(|p| p.source.as_deref()) == Some(STORE);
        crate::winget::reinstall(id, store)
    })
}

/// The catalog programs already on this PC and their newer versions, as WinGet sees them
/// ([`crate::updater::on_pc`]). An antivirus whose package is only its setup helper is left out
/// until Security Center lists the product (a cancelled setup leaves the helper behind). The
/// answer is saved, so the next start can show it at once. Seconds; read-only.
pub fn on_this_pc() -> io::Result<crate::updater::OnPc> {
    let mut answer = crate::updater::on_pc()?;
    if let Ok(products) = crate::antivirus::list() {
        answer
            .0
            .retain(|id, _| !crate::antivirus::is_helper_only(id, &products));
    }
    if let Some(path) = crate::updater::last_answer_path() {
        // Only a head start for next time; the answer stands without it.
        let _ = crate::updater::save_last_answer(&path, &answer);
    }
    Ok(answer)
}

/// Installs one catalog program on this PC and records what it added
/// ([`crate::installed::install_recorded`]). An installer that stops with a code of its own says
/// nothing to a person; when Windows is waiting for a restart, that is the likeliest reason, so
/// the error says it first. The second value says when the record could not be saved. Minutes.
pub fn install_on_this_pc(id: &str) -> (Result<(), String>, Option<String>) {
    let (result, problem) = crate::installed::install_recorded(
        &install,
        &crate::registry::SystemRegistry,
        &crate::scan::system_env,
        id,
        std::time::SystemTime::now(),
    );
    let result = result.map_err(|e| {
        let error = e.to_string();
        match crate::restart::pending(&crate::registry::SystemRegistry) {
            Some(_) => format!(
                "Windows is waiting for a restart, which installers often refuse to run before. Restart, then install again. ({error})"
            ),
            None => error,
        }
    });
    (result, problem)
}

/// `install`, with the call that does the installing passed in (so tests install nothing). Only
/// ids in the catalog reach it.
fn install_with(id: &str, installer: &dyn Fn(&str) -> Result<(), String>) -> io::Result<()> {
    let program = catalog().find(id).map(|p| p.id.clone()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{id:?} is not in FusionPC's program list"),
        )
    })?;
    installer(&program).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_antivirus_names_its_removal_page_except_the_portable_scanner() {
        for p in catalog()
            .programs
            .iter()
            .filter(|p| p.category == "antivirus")
        {
            if p.id == "Malwarebytes.AdwCleaner" {
                assert!(p.removal_page.is_none(), "a portable program needs no tool");
            } else {
                let page = p.removal_page.as_deref().unwrap_or_default();
                assert!(valid_homepage(page), "{} has no removal page", p.id);
            }
        }
        assert!(removal_page_for("ESET Security").is_some_and(|p| p.contains("support.eset.com")));
        assert!(removal_page_for("Norton 360 Deluxe").is_some());
        assert!(removal_page_for("Malwarebytes version 5").is_some());
        assert_eq!(removal_page_for("AdwCleaner"), None);
        assert_eq!(removal_page_for("7-Zip"), None);
        assert!(removal_page_for("AVG AntiVirus Free").is_some());
        assert_eq!(
            removal_page_for("AV"),
            None,
            "too short to be a vendor name"
        );
    }

    #[test]
    fn a_website_is_a_plain_https_address() {
        assert!(valid_homepage("https://www.mozilla.org/firefox/"));
        assert!(valid_homepage("https://7-zip.org/"));
        assert!(!valid_homepage("http://7-zip.org/"), "not encrypted");
        assert!(!valid_homepage("https://localhost/"), "no real host");
        assert!(!valid_homepage("https://a.org/\" & calc"));
        assert!(!valid_homepage("https://a.org/x y"));
        assert!(!valid_homepage(""));
    }
    use crate::commands::arguments_allowed as program_allows;
    use std::cell::RefCell;

    #[test]
    fn store_programs_say_where_they_come_from() {
        let catalog = catalog();
        let avast = catalog.find("XPDNZJFNCR1B07").expect("Avast One");
        assert_eq!(avast.source.as_deref(), Some(STORE));
        assert!(describe("XPDNZJFNCR1B07").is_some_and(|d| d.contains("from the Microsoft Store")));
        let text = PROGRAMS_JSON.replacen(r#""source": "msstore""#, r#""source": "somewhere""#, 1);
        assert!(parse(&text).is_err(), "only msstore may be named");
    }

    #[test]
    fn every_artcraft_app_in_winget_is_in_the_catalog_and_its_set() {
        // Every ArtCraft package WinGet has (`winget search ArtCraft`, 2026-12-21): all in the
        // catalog, and all but the two that need an AI account in the set.
        let apps = [
            "ArtCraft.CraftLauncher",
            "ArtCraft.PhotoCraft",
            "ArtCraft.VectorCraft",
            "ArtCraft.LightCraft",
            "ArtCraft.FilmCraft",
            "ArtCraft.EffectCraft",
            "ArtCraft.TextureCraft",
            "ArtCraft.MaterialCraft",
            "ArtCraft.DesignCraft",
            "ArtCraft.PdfCraft",
            "ArtCraft.SoundCraft",
            "ArtCraft.WordCraft",
            "ArtCraft.GridCraft",
            "ArtCraft.DeckCraft",
            "ArtCraft.CadCraft",
            "ArtCraft.FigCraft",
        ];
        let account = ["ArtCraft.ArtCraft", "ArtCraft.CraftAnything"];
        let catalog = parse(PROGRAMS_JSON).expect("valid catalog");
        let set = catalog
            .sets
            .iter()
            .find(|s| s.id == "artcraft")
            .expect("an ArtCraft set");
        for id in apps {
            assert!(
                catalog.programs.iter().any(|p| p.id == id),
                "{id} is missing"
            );
            assert!(
                set.programs.iter().any(|p| p == id),
                "{id} is not in the set"
            );
        }
        for id in account {
            assert!(
                catalog.programs.iter().any(|p| p.id == id),
                "{id} is missing"
            );
            assert!(
                !set.programs.iter().any(|p| p == id),
                "{id} needs an account, which the set says it does not"
            );
        }
    }

    #[test]
    fn the_shipped_catalog_is_valid() {
        let catalog = parse(PROGRAMS_JSON).expect("valid catalog");
        assert!(catalog.programs.len() >= 30);
        assert!(catalog.sets.iter().any(|s| s.id == "fresh-pc"));
        for category in &catalog.categories {
            assert!(
                catalog.programs.iter().any(|p| p.category == category.id),
                "{} is empty",
                category.id
            );
        }
    }

    #[test]
    fn a_broken_catalog_is_refused() {
        let base = |programs: &str, sets: &str| {
            format!(
                r#"{{"version":1,"categories":[{{"id":"a","name":"A"}}],"programs":[{programs}],"sets":[{sets}]}}"#
            )
        };
        let ok = r#"{"id":"Maker.App","name":"App","category":"a","description":"Does things.","homepage":"https://maker.example/app"}"#;
        assert!(parse(&base(ok, "")).is_ok());
        let no_site = ok.replace(r#","homepage":"https://maker.example/app""#, "");
        assert!(
            parse(&base(&no_site, "")).is_err(),
            "every program needs its website"
        );
        let plain_http = ok.replace("https://", "http://");
        assert!(parse(&base(&plain_http, "")).is_err());
        let bad_id = r#"{"id":"rm -rf","name":"x","category":"a","description":"d"}"#;
        assert!(parse(&base(bad_id, "")).is_err());
        let twice = format!("{ok},{}", ok.replace("Maker.App", "maker.app"));
        assert!(parse(&base(&twice, "")).is_err());
        let no_text = r#"{"id":"Maker.App","name":"App","category":"a","description":" "}"#;
        assert!(parse(&base(no_text, "")).is_err());
        let lost = r#"{"id":"Maker.App","name":"App","category":"zz","description":"d"}"#;
        assert!(parse(&base(lost, "")).is_err());
        let set = r#"{"id":"s","name":"S","description":"d","programs":["Other.App"]}"#;
        assert!(parse(&base(ok, set)).is_err());
    }

    #[test]
    fn only_catalog_programs_are_described_and_winget_is_never_started_for_them() {
        assert_eq!(
            describe("mozilla.firefox").as_deref(),
            Some("Mozilla.Firefox from the winget source, silently, its agreements accepted"),
            "the catalog's own spelling is used"
        );
        assert_eq!(describe("Not.InTheList"), None);
        // Installs go through WinGet's COM interface; `winget install` is not an allowed command.
        let args: Vec<String> = ["install", "--id", "Mozilla.Firefox"]
            .map(String::from)
            .to_vec();
        assert!(!program_allows("winget.exe", &args));
    }

    #[test]
    fn search_matches_every_word_in_any_field() {
        let catalog = catalog();
        let names =
            |q: &str| -> Vec<String> { catalog.search(q).iter().map(|p| p.id.clone()).collect() };
        assert!(names("firefox").contains(&"Mozilla.Firefox".to_string()));
        assert!(names("password").contains(&"Bitwarden.Bitwarden".to_string()));
        assert!(names("games launcher").contains(&"Valve.Steam".to_string()));
        assert!(names("no such thing at all").is_empty());
        assert_eq!(
            catalog.set("Fresh PC").map(|s| s.id.as_str()),
            Some("fresh-pc")
        );
    }

    #[test]
    fn install_asks_winget_once_for_a_catalog_program_and_refuses_others() {
        let asked = RefCell::new(Vec::new());
        let installer = |id: &str| {
            asked.borrow_mut().push(id.to_string());
            Ok(())
        };
        install_with("MOZILLA.firefox", &installer).expect("installed");
        assert_eq!(
            *asked.borrow(),
            ["Mozilla.Firefox"],
            "the catalog's own spelling"
        );
        assert!(install_with("Evil.Package", &installer).is_err());
        assert_eq!(
            asked.borrow().len(),
            1,
            "nothing reached WinGet for a program outside the list"
        );
        let failed = install_with("7zip.7zip", &|_| {
            Err("Installer failed with exit code 1603.".into())
        })
        .expect_err("WinGet said no");
        assert_eq!(failed.to_string(), "Installer failed with exit code 1603.");
    }
}
