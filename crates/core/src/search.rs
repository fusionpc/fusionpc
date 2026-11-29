//! The search box: finds a page or a single setting by what its name or description says, and
//! says which page to open. Each app builds the index from what it has read; this ranks it.

/// One thing the search can find.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// What the suggestion list shows, and how the choice is found again, so it is unique.
    pub label: String,
    /// The navigation tag of the page to open.
    pub page: &'static str,
    /// Lower case text searched besides the label: the description and the group.
    pub extra: String,
    /// The optimization to show first on the Optimizations page, when this hit is one.
    pub setting: Option<String>,
    /// A page itself, which ranks above a setting that happens to match.
    pub is_page: bool,
}

/// How many suggestions the list shows.
pub const SHOWN: usize = 8;

/// How well `hit` matches every word of the query: lower is better, `None` is no match.
pub fn rank(hit: &Hit, words: &[String]) -> Option<u8> {
    let label = hit.label.to_lowercase();
    let all_in = |text: &str| words.iter().all(|word| text.contains(word.as_str()));
    let anywhere = format!("{label} {}", hit.extra);
    if !all_in(&anywhere) {
        return None;
    }
    let first = words.first()?;
    Some(
        match (
            label.starts_with(first.as_str()),
            all_in(&label),
            hit.is_page,
        ) {
            (true, _, true) => 0,
            (true, _, false) => 1,
            (false, true, true) => 2,
            (false, true, false) => 3,
            _ => 4,
        },
    )
}

/// The best matches for `query`, best first. Every word of the query has to appear in the name
/// or the description, in any order, whatever the case. An empty query finds nothing.
pub fn find<'a>(index: &'a [Hit], query: &str) -> Vec<&'a Hit> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(u8, &Hit)> = index
        .iter()
        .filter_map(|hit| rank(hit, &words).map(|rank| (rank, hit)))
        .collect();
    // Stable, so hits of the same rank keep the order of the index.
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().take(SHOWN).map(|(_, hit)| hit).collect()
}

impl Hit {
    /// A page itself, found by its name.
    pub fn page(tag: &'static str, name: &str) -> Hit {
        Hit {
            label: name.to_string(),
            page: tag,
            extra: String::new(),
            setting: None,
            is_page: true,
        }
    }

    /// Something on a page: its name with the page's, the words it is also found by, and the
    /// setting to show first, if any.
    pub fn item(
        page: &'static str,
        page_name: &str,
        name: &str,
        extra: &str,
        setting: Option<String>,
    ) -> Hit {
        Hit {
            label: format!("{name} \u{b7} {page_name}"),
            page,
            extra: extra.to_lowercase(),
            setting,
            is_page: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_rank_first_every_word_counts_and_nothing_typed_finds_nothing() {
        let index = vec![
            Hit::item(
                "optimizations",
                "Optimizations",
                "Game Mode",
                "games priority",
                None,
            ),
            Hit::page("startup", "Startup"),
            Hit::item(
                "startup",
                "Startup",
                "Spotify",
                r"c:\spotify.exe",
                Some("Spotify".into()),
            ),
        ];
        let labels =
            |q: &str| -> Vec<String> { find(&index, q).iter().map(|h| h.label.clone()).collect() };
        assert_eq!(labels("start")[0], "Startup");
        assert_eq!(labels("spotify.exe"), ["Spotify \u{b7} Startup"]);
        assert_eq!(labels("games priority"), ["Game Mode \u{b7} Optimizations"]);
        assert!(labels("games zebra").is_empty());
        assert!(labels("   ").is_empty());
    }
}
