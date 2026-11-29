//! Path helpers behind the safety rules: environment expansion, wildcard matching,
//! protected-path comparison and link detection.

use std::fmt;
use std::fs::Metadata;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub enum EnvError {
    /// `%NAME%` where NAME is not set.
    Unset(String),
    /// A `%` without a closing `%`, or an empty `%%`.
    Malformed(String),
}

impl fmt::Display for EnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnvError::Unset(name) => write!(f, "environment variable %{name}% is not set"),
            EnvError::Malformed(s) => write!(f, "malformed environment reference in {s:?}"),
        }
    }
}

impl std::error::Error for EnvError {}

/// Expands `%NAME%` references using `lookup`.
pub fn expand_env(
    input: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<String, EnvError> {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            return Err(EnvError::Malformed(input.to_string()));
        };
        let name = &after[..end];
        if name.is_empty() {
            return Err(EnvError::Malformed(input.to_string()));
        }
        match lookup(name) {
            Some(value) => out.push_str(&value),
            None => return Err(EnvError::Unset(name.to_string())),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// True if the segment contains a wildcard.
pub fn has_wildcard(segment: &str) -> bool {
    segment.contains('*') || segment.contains('?')
}

/// Case-insensitive match of `text` against `pattern` where `*` matches any run of
/// characters and `?` matches exactly one. Windows file names are case-insensitive.
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        // A `*` in the pattern is always a wildcard, even when the text happens to hold a `*`.
        if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Lowercased path components, with `/` treated as `\` and any `\\?\` prefix removed.
/// Comparing components (not strings) is what stops `C:\tmpfoo` matching `C:\tmp`.
pub fn components_for_compare(path: &str) -> Vec<String> {
    let unified = path.replace('/', "\\");
    let trimmed = unified.strip_prefix(r"\\?\").unwrap_or(&unified);
    trimmed
        .split('\\')
        .filter(|c| !c.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// A path is refused if it equals, lies under, or is an ancestor of a protected path.
/// The ancestor case matters: deleting a parent would delete the protected child.
pub fn is_protected(path: &str, protected: &[Vec<String>]) -> bool {
    let p = components_for_compare(path);
    protected
        .iter()
        .any(|q| !q.is_empty() && (p.starts_with(q) || q.starts_with(&p)))
}

/// True for symlinks and junctions. Other reparse points (cloud placeholders, compressed
/// system files) are not links and are handled separately.
pub fn is_link(meta: &Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Files that exist only in the cloud and would be downloaded if read.
#[cfg(windows)]
pub fn is_cloud_placeholder(meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x4_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    meta.file_attributes()
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
}

#[cfg(not(windows))]
pub fn is_cloud_placeholder(_meta: &Metadata) -> bool {
    false
}

/// The first existing component of `path` (drive root excluded) that is a link, if any.
/// A link anywhere in the path means the target may not be where it appears to be.
pub fn first_link_component(path: &Path) -> Option<PathBuf> {
    let mut ancestors: Vec<&Path> = path.ancestors().collect();
    ancestors.reverse();
    for ancestor in ancestors {
        if ancestor.parent().is_none() {
            continue;
        }
        if let Ok(meta) = std::fs::symlink_metadata(ancestor)
            && is_link(&meta)
        {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(name: &str) -> Option<String> {
        match name.to_lowercase().as_str() {
            "temp" => Some(r"C:\Users\u\AppData\Local\Temp".to_string()),
            "systemroot" => Some(r"C:\Windows".to_string()),
            _ => None,
        }
    }

    #[test]
    fn expands_known_variables() {
        assert_eq!(
            expand_env(r"%TEMP%\x", &env).as_deref(),
            Ok(r"C:\Users\u\AppData\Local\Temp\x")
        );
        assert_eq!(
            expand_env(r"%SystemRoot%\Temp\**", &env).as_deref(),
            Ok(r"C:\Windows\Temp\**")
        );
        assert_eq!(expand_env("plain", &env).as_deref(), Ok("plain"));
    }

    #[test]
    fn rejects_unset_and_malformed() {
        assert_eq!(
            expand_env("%NOPE%", &env),
            Err(EnvError::Unset("NOPE".to_string()))
        );
        assert!(matches!(
            expand_env("%TEMP", &env),
            Err(EnvError::Malformed(_))
        ));
        assert!(matches!(
            expand_env("a%%b", &env),
            Err(EnvError::Malformed(_))
        ));
    }

    #[test]
    fn wildcard_basics() {
        assert!(wildcard_match("thumbcache_*.db", "thumbcache_256.db"));
        assert!(wildcard_match("THUMBCACHE_*.DB", "thumbcache_idx.db"));
        assert!(!wildcard_match("thumbcache_*.db", "thumbcache_256.dat"));
        assert!(wildcard_match("*", ""));
        assert!(wildcard_match("a?c", "abc"));
        assert!(!wildcard_match("a?c", "ac"));
        assert!(wildcard_match("*.log", "CBS.log"));
        assert!(wildcard_match("a*b*c", "aXXbYYc"));
        assert!(!wildcard_match("a*b*c", "aXXbYY"));
    }

    #[test]
    fn components_ignore_case_separators_and_verbatim_prefix() {
        assert_eq!(
            components_for_compare(r"\\?\C:\Windows/System32\"),
            vec!["c:", "windows", "system32"]
        );
    }

    #[test]
    fn protected_matches_whole_components_only() {
        let protected = vec![components_for_compare(r"C:\Windows\System32")];
        assert!(is_protected(r"C:\Windows\System32", &protected));
        assert!(is_protected(r"c:\windows\system32\drivers\etc", &protected));
        // Prefix of the string but not of the components.
        assert!(!is_protected(r"C:\Windows\System32Backup\x", &protected));
        assert!(!is_protected(r"C:\Windows\Temp\x", &protected));
    }

    #[test]
    fn protected_also_refuses_ancestors() {
        let protected = vec![components_for_compare(r"C:\Windows\System32")];
        assert!(is_protected(r"C:\Windows", &protected));
        assert!(is_protected(r"C:\", &protected));
    }
}
