//! Whether Windows is waiting for a restart, read from the places it records that. Only reads.
//!
//! A program that was removed while some of its files were in use, an update, or an installer that
//! needs the removal finished all leave one of these marks. One answer here lets every page say
//! the same thing, instead of each action guessing.

use crate::registry::{Hive, Registry, View};

const SERVICING: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing";
const UPDATE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update";
const SESSION: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager";

/// Why Windows is waiting for a restart, in a sentence that fits after "FusionPC sees that".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// A Windows update or component change is half done.
    Update,
    /// Files in use are to be replaced or removed when Windows starts (a removed program's).
    Files,
}

impl Reason {
    /// What to tell the person.
    pub fn explain(self) -> &'static str {
        match self {
            Reason::Update => {
                "Windows has an update or a change to its features that finishes only after a restart."
            }
            Reason::Files => {
                "A program that was removed or changed left files in use. Windows clears them away when it starts, and an installer may refuse to run until then."
            }
        }
    }
}

/// The reason Windows is waiting for a restart, if it is. An update takes precedence over files.
pub fn pending(reg: &dyn Registry) -> Option<Reason> {
    let has_key = |path: &str, sub: &str| {
        reg.subkeys(Hive::LocalMachine, View::Native, path)
            .is_ok_and(|keys| keys.iter().any(|k| k.eq_ignore_ascii_case(sub)))
    };
    if has_key(SERVICING, "RebootPending") || has_key(UPDATE, "RebootRequired") {
        return Some(Reason::Update);
    }
    // A multi-string of from/to pairs; empty entries are padding, and the value can exist empty.
    let renames = reg
        .get(
            Hive::LocalMachine,
            View::Native,
            SESSION,
            "PendingFileRenameOperations",
        )
        .ok()
        .flatten()?;
    // REG_MULTI_SZ is UTF-16: any byte but the terminating zeros is a pending operation.
    renames
        .data
        .iter()
        .any(|byte| *byte != 0)
        .then_some(Reason::Files)
}

/// Restarts Windows as Start > Restart does: programs are asked to close first, and one that holds
/// back (an unsaved document) can refuse. The request goes to the audit log, whether or not
/// Windows takes it. Returns once the restart is under way, or why it was refused.
pub fn restart_now() -> Result<(), String> {
    let result = fusionpc_win::system::restart_windows().map_err(|e| e.to_string());
    crate::audit::record(
        crate::audit::Kind::Program,
        "restart",
        "Windows",
        None,
        None,
        result.clone(),
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Value;
    use crate::registry::fake::FakeRegistry;

    fn multi(text: &str) -> Value {
        let mut data: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        data.extend([0, 0, 0, 0]);
        Value { kind: 7, data }
    }

    #[test]
    fn a_pc_with_no_marks_is_not_waiting() {
        assert_eq!(pending(&FakeRegistry::default()), None);
    }

    #[test]
    fn an_update_mark_is_found_whatever_its_case() {
        let reg = FakeRegistry::default();
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{SERVICING}\rebootpending"),
            "",
            "",
        );
        assert_eq!(pending(&reg), Some(Reason::Update));
    }

    #[test]
    fn windows_update_asking_for_a_restart_is_found() {
        let reg = FakeRegistry::default();
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{UPDATE}\RebootRequired"),
            "",
            "",
        );
        assert_eq!(pending(&reg), Some(Reason::Update));
    }

    #[test]
    fn files_waiting_to_be_replaced_are_found() {
        let reg = FakeRegistry::default();
        reg.put(
            Hive::LocalMachine,
            View::Native,
            SESSION,
            "PendingFileRenameOperations",
            multi("\\??\\C:\\Program Files\\Old\\a.dll\0"),
        );
        assert_eq!(pending(&reg), Some(Reason::Files));
    }

    #[test]
    fn an_empty_list_of_files_is_not_waiting() {
        let reg = FakeRegistry::default();
        reg.put(
            Hive::LocalMachine,
            View::Native,
            SESSION,
            "PendingFileRenameOperations",
            Value {
                kind: 7,
                data: vec![0, 0, 0, 0],
            },
        );
        assert_eq!(pending(&reg), None);
    }

    #[test]
    fn an_update_is_named_before_files() {
        let reg = FakeRegistry::default();
        reg.put(
            Hive::LocalMachine,
            View::Native,
            SESSION,
            "PendingFileRenameOperations",
            multi("\\??\\C:\\x\0"),
        );
        reg.put_string(
            Hive::LocalMachine,
            View::Native,
            &format!(r"{SERVICING}\RebootPending"),
            "",
            "",
        );
        assert_eq!(pending(&reg), Some(Reason::Update));
    }
}
