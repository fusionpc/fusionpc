//! Property tests for the pieces every safety decision rests on: the wildcard matcher, the
//! environment expander, the path-component comparison and the protected-path check. They run
//! thousands of generated inputs, including hostile ones, and assert what must always hold.

use fusionpc_core::paths::{components_for_compare, expand_env, is_protected, wildcard_match};
use proptest::prelude::*;

/// A slow but obviously correct matcher to compare the real one against.
fn reference(pattern: &[char], text: &[char]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some(('*', rest)) => (0..=text.len()).any(|skip| reference(rest, &text[skip..])),
        Some(('?', rest)) => !text.is_empty() && reference(rest, &text[1..]),
        Some((c, rest)) => text.first() == Some(c) && reference(rest, &text[1..]),
    }
}

fn component() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9 _.-]{1,8}".prop_filter("not . or ..", |c| {
        c != "." && c != ".." && !c.trim().is_empty()
    })
}

fn path_of(components: &[String], separator: &str) -> String {
    format!("C:{separator}{}", components.join(separator))
}

/// A `*` in the *text* is an ordinary character: comparing it as a literal against the pattern's
/// `*` would skip the wildcard rule and make `*` fail to match `*A`.
#[test]
fn a_star_in_the_text_does_not_hide_the_star_in_the_pattern() {
    assert!(wildcard_match("*", "*A"));
    assert!(wildcard_match("a*", "a*b"));
    assert!(wildcard_match("*.tmp", "we*ird.tmp"));
    assert!(!wildcard_match("a*", "b*"));
}

proptest! {
    #[test]
    fn the_wildcard_matcher_agrees_with_a_reference_matcher(
        pattern in "[abAB?*]{0,8}",
        text in "[abAB]{0,10}",
    ) {
        let p: Vec<char> = pattern.to_lowercase().chars().collect();
        let t: Vec<char> = text.to_lowercase().chars().collect();
        prop_assert_eq!(wildcard_match(&pattern, &text), reference(&p, &t));
    }

    /// The text may hold any character, including the wildcard characters themselves.
    #[test]
    fn the_matcher_agrees_with_the_reference_even_when_the_text_holds_wildcards(
        pattern in "[ab?*]{0,6}",
        text in "[ab?*]{0,8}",
    ) {
        let p: Vec<char> = pattern.chars().collect();
        let t: Vec<char> = text.chars().collect();
        prop_assert_eq!(wildcard_match(&pattern, &text), reference(&p, &t));
    }

    #[test]
    fn a_name_without_wildcards_matches_itself_in_any_case(name in "[a-zA-Z0-9 _.-]{0,20}") {
        prop_assert!(wildcard_match(&name, &name));
        prop_assert!(wildcard_match(&name.to_uppercase(), &name.to_lowercase()));
    }

    #[test]
    fn a_star_matches_everything_and_never_panics_on_any_text(text in ".{0,60}") {
        prop_assert!(wildcard_match("*", &text));
        let _ = wildcard_match("a?*b*?", &text);
    }

    #[test]
    fn components_ignore_case_and_both_kinds_of_separator(
        parts in prop::collection::vec(component(), 1..6),
    ) {
        let backslash = components_for_compare(&path_of(&parts, "\\"));
        let slash = components_for_compare(&path_of(&parts, "/"));
        let shouted = components_for_compare(&path_of(&parts, "\\").to_uppercase());
        prop_assert_eq!(&backslash, &slash);
        prop_assert_eq!(&backslash, &shouted);
        prop_assert_eq!(backslash.len(), parts.len() + 1, "the drive plus each part");
        let rejoined = backslash.join("\\");
        prop_assert_eq!(components_for_compare(&rejoined), backslash);
    }

    #[test]
    fn the_verbatim_prefix_changes_nothing(parts in prop::collection::vec(component(), 1..5)) {
        let plain = path_of(&parts, "\\");
        let verbatim = format!(r"\\?\{plain}");
        prop_assert_eq!(components_for_compare(&plain), components_for_compare(&verbatim));
    }

    #[test]
    fn a_protected_path_its_children_and_its_parents_are_all_refused(
        base in prop::collection::vec(component(), 1..4),
        extra in prop::collection::vec(component(), 1..3),
    ) {
        let protected = vec![components_for_compare(&path_of(&base, "\\"))];
        let mut child = base.clone();
        child.extend(extra.clone());
        prop_assert!(is_protected(&path_of(&base, "\\"), &protected), "the path itself");
        prop_assert!(is_protected(&path_of(&child, "\\"), &protected), "something inside it");
        let parent = &base[..base.len() - 1];
        let parent_path = if parent.is_empty() { "C:\\".to_string() } else { path_of(parent, "\\") };
        prop_assert!(is_protected(&parent_path, &protected), "a folder that contains it: {parent_path}");
    }

    #[test]
    fn a_sibling_is_not_protected_just_because_its_name_starts_the_same(
        base in prop::collection::vec(component(), 1..4),
        suffix in "[a-z]{1,4}",
    ) {
        let protected = vec![components_for_compare(&path_of(&base, "\\"))];
        let mut sibling = base.clone();
        let last = sibling.pop().unwrap_or_default();
        sibling.push(format!("{last}{suffix}"));
        // Components are compared whole, never by prefix: `Foo` does not protect `Foobar`.
        prop_assert!(!is_protected(&path_of(&sibling, "\\"), &protected));
    }

    #[test]
    fn expanding_a_string_without_percent_signs_changes_nothing(text in "[^%]{0,60}") {
        prop_assert_eq!(expand_env(&text, &|_| None).ok(), Some(text));
    }

    #[test]
    fn expanding_never_leaves_a_variable_behind_or_panics(text in ".{0,60}") {
        if let Ok(out) = expand_env(&text, &|name| Some(format!("<{name}>"))) {
            prop_assert!(!out.contains("%%"));
        }
    }

    #[test]
    fn a_known_variable_is_replaced_exactly(name in "[A-Za-z]{1,8}", value in "[a-zA-Z0-9:\\\\]{0,12}") {
        let lookup = |n: &str| (n == name).then(|| value.clone());
        let input = format!("before%{name}%after");
        prop_assert_eq!(expand_env(&input, &lookup).ok(), Some(format!("before{value}after")));
    }
}

proptest! {
    /// Any day count, however large or negative, gives a real date and never panics; counts
    /// chrono can hold come back unchanged.
    #[test]
    fn any_day_count_gives_a_date_and_known_ones_come_back(days in any::<i64>()) {
        use fusionpc_core::dates::Date;
        let date = Date::from_days(days);
        prop_assert!(Date::new(date.year, date.month, date.day).is_some());
        if days.unsigned_abs() < 90_000_000 {
            prop_assert_eq!(date.days(), days);
        }
    }
}
