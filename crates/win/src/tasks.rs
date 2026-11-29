//! Task Scheduler through its own COM interface: list every task with what starts it, switch one
//! on or off, and register, run or delete FusionPC's own task. What `schtasks.exe` and the
//! `ScheduledTasks` PowerShell module do.

use std::io;

/// What starts a task. Only the kinds FusionPC tells apart are named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Boot,
    Logon,
    Time,
    Daily,
    Weekly,
    Monthly,
    Idle,
    Event,
    Other,
}

impl Trigger {
    /// The word PowerShell used for it (`MSFT_TaskLogonTrigger` became `Logon`).
    pub fn word(self) -> &'static str {
        match self {
            Trigger::Boot => "Boot",
            Trigger::Logon => "Logon",
            Trigger::Time => "Time",
            Trigger::Daily => "Daily",
            Trigger::Weekly => "Weekly",
            Trigger::Monthly => "Monthly",
            Trigger::Idle => "Idle",
            Trigger::Event => "Event",
            Trigger::Other => "Other",
        }
    }

    fn from_code(code: i32) -> Trigger {
        match code {
            0 => Trigger::Event,
            1 => Trigger::Time,
            2 => Trigger::Daily,
            3 => Trigger::Weekly,
            4 | 5 => Trigger::Monthly,
            6 => Trigger::Idle,
            8 => Trigger::Boot,
            9 => Trigger::Logon,
            _ => Trigger::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub name: String,
    /// The folder, like `\Vendor\` (starts and ends with a backslash).
    pub folder: String,
    pub enabled: bool,
    /// Task Scheduler's state: 1 disabled, 2 queued, 3 ready, 4 running (0 unknown).
    pub state: i32,
    pub author: String,
    pub triggers: Vec<Trigger>,
    /// The result of the last run (0 is success; 0x41303 "has not run yet").
    pub last_result: i32,
    /// When it last ran and runs next, in seconds since 1970 (UTC); `None` for never.
    pub last_run: Option<i64>,
    pub next_run: Option<i64>,
}

/// Every task in every folder, hidden ones included. Tasks the current person may not read are
/// left out, as Task Scheduler leaves them out of its own window.
pub fn list() -> io::Result<Vec<Task>> {
    imp::list()
}

/// The task `name` in `folder`; `Ok(None)` when there is no such task.
pub fn find(folder: &str, name: &str) -> io::Result<Option<Task>> {
    imp::find(folder, name)
}

/// Switches the task `name` in `folder` on or off. Needs administrator rights for most tasks.
pub fn set_enabled(folder: &str, name: &str, enabled: bool) -> io::Result<()> {
    imp::set_enabled(folder, name, enabled)
}

/// Registers (or replaces) task `name` in `folder`, creating the folder if needed, from Task
/// Scheduler's XML. The task runs as the person signed in, only while they are.
pub fn register(folder: &str, name: &str, xml: &str) -> io::Result<()> {
    imp::register(folder, name, xml)
}

/// Starts the task now.
pub fn run(folder: &str, name: &str) -> io::Result<()> {
    imp::run(folder, name)
}

/// Deletes the task; `Ok(())` when it was not there.
pub fn delete(folder: &str, name: &str) -> io::Result<()> {
    imp::delete(folder, name)
}

/// Escapes text for an XML element or attribute.
pub fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::{Task, Trigger};
    use std::io;
    use windows::Win32::{
        CoCreateInstance, CoInitializeEx, IRegisteredTask, ITaskFolder, ITaskService,
        TaskScheduler, VARIANT,
    };
    use windows::core::BSTR;

    const MULTITHREADED: u32 = 0;
    const IN_PROCESS: u32 = 1;
    const TASK_ENUM_HIDDEN: i32 = 1;
    const TASK_CREATE_OR_UPDATE: i32 = 6;
    const TASK_LOGON_INTERACTIVE_TOKEN: i32 = 3;
    const VT_I4: u16 = 3;
    /// HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND): no such task or folder.
    const NOT_FOUND: i32 = 0x8007_0002_u32 as i32;
    /// HRESULT_FROM_WIN32(ERROR_PATH_NOT_FOUND): no such folder.
    const PATH_NOT_FOUND: i32 = 0x8007_0003_u32 as i32;

    fn service() -> io::Result<ITaskService> {
        // SAFETY: see `crate::imp::scheduled_task`.
        let _ = unsafe { CoInitializeEx(None, MULTITHREADED) };
        // SAFETY: TaskScheduler is the CLSID of ITaskService's class; no outer object.
        let service: ITaskService = unsafe { CoCreateInstance(&TaskScheduler, None, IN_PROCESS) }
            .map_err(io::Error::other)?;
        let empty = VARIANT::default();
        // SAFETY: empty VARIANTs connect to this PC as the current person.
        unsafe { service.Connect(&empty, &empty, &empty, &empty) }
            .ok()
            .map_err(io::Error::other)?;
        Ok(service)
    }

    fn number(n: i32) -> VARIANT {
        let mut value = VARIANT::default();
        // SAFETY: writes the type tag and the matching member of a fresh VARIANT.
        unsafe {
            (*value.Anonymous.Anonymous).vt = VT_I4;
            (*value.Anonymous.Anonymous).Anonymous.lVal = n;
        }
        value
    }

    fn text(value: windows::core::Result<BSTR>) -> String {
        value
            .map(|b| String::from_utf16_lossy(&b))
            .unwrap_or_default()
    }

    fn error(e: windows::core::Error) -> io::Error {
        if e.code().0 == NOT_FOUND || e.code().0 == PATH_NOT_FOUND {
            io::Error::new(io::ErrorKind::NotFound, e)
        } else if e.code().0 == 0x8007_0005_u32 as i32 {
            io::Error::new(io::ErrorKind::PermissionDenied, e)
        } else {
            io::Error::other(e)
        }
    }

    fn read(task: &IRegisteredTask, folder: &str, offset: i64) -> Option<Task> {
        // SAFETY: plain property reads on a registered task and its definition.
        unsafe {
            let name = text(task.Name());
            let enabled = task.Enabled().ok()? != 0;
            let state = task.State().unwrap_or(0);
            let definition = task.Definition().ok();
            let author = definition
                .as_ref()
                .and_then(|d| d.RegistrationInfo().ok())
                .map(|r| text(r.Author()))
                .unwrap_or_default();
            let mut triggers = Vec::new();
            if let Some(list) = definition.as_ref().and_then(|d| d.Triggers().ok()) {
                for index in 1..=list.Count().unwrap_or(0) {
                    if let Ok(trigger) = list.Item(index) {
                        triggers.push(Trigger::from_code(trigger.Type().unwrap_or(-1)));
                    }
                }
            }
            Some(Task {
                name,
                folder: folder.to_string(),
                enabled,
                state,
                author,
                triggers,
                last_result: task.LastTaskResult().unwrap_or(0),
                last_run: crate::ole_date_to_unix(task.LastRunTime().unwrap_or(0.0), offset),
                next_run: crate::ole_date_to_unix(task.NextRunTime().unwrap_or(0.0), offset),
            })
        }
    }

    fn walk(folder: &ITaskFolder, offset: i64, into: &mut Vec<Task>) {
        // SAFETY: the folder came from the service; collections are read by 1-based index.
        unsafe {
            let path = text(folder.Path());
            let shown = if path.ends_with('\\') {
                path
            } else {
                format!("{path}\\")
            };
            if let Ok(tasks) = folder.GetTasks(TASK_ENUM_HIDDEN) {
                for index in 1..=tasks.Count().unwrap_or(0) {
                    if let Some(task) = tasks
                        .Item(&number(index))
                        .ok()
                        .and_then(|t| read(&t, &shown, offset))
                    {
                        into.push(task);
                    }
                }
            }
            if let Ok(children) = folder.GetFolders(0) {
                for index in 1..=children.Count().unwrap_or(0) {
                    if let Ok(child) = children.Item(&number(index)) {
                        walk(&child, offset, into);
                    }
                }
            }
        }
    }

    pub fn list() -> io::Result<Vec<Task>> {
        let service = service()?;
        // SAFETY: the service is connected; `\` is the root folder.
        let root = unsafe { service.GetFolder(&BSTR::from("\\")) }.map_err(error)?;
        let mut tasks = Vec::new();
        walk(&root, crate::utc_offset_seconds(), &mut tasks);
        Ok(tasks)
    }

    /// Task Scheduler wants `\Vendor`, not `\Vendor\` (that is a syntax error); the root stays `\`.
    fn folder_path(folder: &str) -> BSTR {
        let trimmed = folder.trim_end_matches('\\');
        BSTR::from(if trimmed.is_empty() { "\\" } else { trimmed })
    }

    fn task(folder: &str, name: &str) -> io::Result<IRegisteredTask> {
        let service = service()?;
        // SAFETY: the service is connected; both names are valid BSTRs.
        unsafe {
            let found = service.GetFolder(&folder_path(folder)).map_err(error)?;
            found.GetTask(&BSTR::from(name)).map_err(error)
        }
    }

    pub fn find(folder: &str, name: &str) -> io::Result<Option<Task>> {
        match task(folder, name) {
            Ok(found) => Ok(read(&found, folder, crate::utc_offset_seconds())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn set_enabled(folder: &str, name: &str, enabled: bool) -> io::Result<()> {
        let task = task(folder, name)?;
        // SAFETY: a registered task; VARIANT_TRUE is -1.
        unsafe { task.SetEnabled(if enabled { -1 } else { 0 }) }
            .ok()
            .map_err(error)
    }

    pub fn register(folder: &str, name: &str, xml: &str) -> io::Result<()> {
        let service = service()?;
        let empty = VARIANT::default();
        // SAFETY: the service is connected; every string is a valid BSTR and the VARIANTs are
        // empty (the current person, no password, default permissions).
        unsafe {
            let root = service.GetFolder(&BSTR::from("\\")).map_err(error)?;
            let trimmed = folder.trim_matches('\\');
            let target = if trimmed.is_empty() {
                root
            } else {
                match service.GetFolder(&folder_path(folder)) {
                    Ok(found) => found,
                    Err(_) => root
                        .CreateFolder(&BSTR::from(trimmed), &empty)
                        .map_err(error)?,
                }
            };
            target
                .RegisterTask(
                    &BSTR::from(name),
                    &BSTR::from(xml),
                    TASK_CREATE_OR_UPDATE,
                    &empty,
                    &empty,
                    TASK_LOGON_INTERACTIVE_TOKEN,
                    &empty,
                )
                .map(|_| ())
                .map_err(error)
        }
    }

    pub fn run(folder: &str, name: &str) -> io::Result<()> {
        let task = task(folder, name)?;
        // SAFETY: a registered task, started without parameters.
        unsafe { task.Run(&VARIANT::default()) }
            .map(|_| ())
            .map_err(error)
    }

    pub fn delete(folder: &str, name: &str) -> io::Result<()> {
        let service = service()?;
        // SAFETY: the service is connected; both names are valid BSTRs.
        let result = unsafe {
            service
                .GetFolder(&folder_path(folder))
                .and_then(|found| found.DeleteTask(&BSTR::from(name), 0).ok())
        };
        match result.map_err(error) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Task;
    use std::io;

    fn none<T>() -> io::Result<T> {
        Err(io::Error::other("Task Scheduler exists only on Windows"))
    }
    pub fn list() -> io::Result<Vec<Task>> {
        none()
    }
    pub fn find(_: &str, _: &str) -> io::Result<Option<Task>> {
        none()
    }
    pub fn set_enabled(_: &str, _: &str, _: bool) -> io::Result<()> {
        none()
    }
    pub fn register(_: &str, _: &str, _: &str) -> io::Result<()> {
        none()
    }
    pub fn run(_: &str, _: &str) -> io::Result<()> {
        none()
    }
    pub fn delete(_: &str, _: &str) -> io::Result<()> {
        none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_text_is_escaped() {
        assert_eq!(
            xml_escape(r#"C:\A&B\"x" <y>"#),
            r"C:\A&amp;B\&quot;x&quot; &lt;y&gt;"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_own_tasks_are_listed_with_their_folders_and_triggers() {
        let tasks = list().expect("lists");
        assert!(tasks.len() > 20, "{}", tasks.len());
        assert!(
            tasks
                .iter()
                .all(|t| t.folder.starts_with('\\') && t.folder.ends_with('\\'))
        );
        assert!(
            tasks
                .iter()
                .any(|t| t.folder.to_lowercase().starts_with(r"\microsoft\windows\"))
        );
        assert!(tasks.iter().any(|t| !t.triggers.is_empty()));
        assert!(set_enabled(r"\NoSuchFolderFusionPC\", "x", true).is_err());
        let gone = delete(r"\NoSuchFolderFusionPC\", "x");
        assert!(gone.is_ok(), "{gone:?}");
    }
}
