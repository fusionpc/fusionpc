//! Looking at and driving another program's window from outside, through UI Automation (the
//! interface screen readers use) and a capture of what the window draws. FusionPC's own UI tests
//! (`cargo xtask ui-test`) use it on FusionPC's own window, and the app uses `scroll_into_view` on
//! its own window to land on the setting a search chose.

use std::io;

/// A rectangle on the screen, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    /// Whether `other` lies wholly inside this one.
    pub fn contains(&self, other: &Rect) -> bool {
        other.left >= self.left
            && other.top >= self.top
            && other.right <= self.right
            && other.bottom <= self.bottom
    }

    /// The width and height of the part the two share (zero when they do not meet).
    pub fn overlap(&self, other: &Rect) -> (i32, i32) {
        (
            (self.right.min(other.right) - self.left.max(other.left)).max(0),
            (self.bottom.min(other.bottom) - self.top.max(other.top)).max(0),
        )
    }
}

/// What UI Automation says about one element of a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    /// What a screen reader says for it: a button's text or its automation name.
    pub name: String,
    /// The UI Automation control type id (50000 is a button; see `control_name`).
    pub control: i32,
    pub class: String,
    pub rect: Rect,
    /// Scrolled out of view or hidden.
    pub offscreen: bool,
    /// Whether it can be used now (a greyed-out button is not).
    pub enabled: bool,
    /// The name of the pop-up (a dialog) it is part of, when it is in one.
    pub popup: Option<String>,
}

/// The plain name of a UI Automation control type id.
pub fn control_name(id: i32) -> &'static str {
    match id {
        50000 => "Button",
        50001 => "Calendar",
        50002 => "CheckBox",
        50003 => "ComboBox",
        50004 => "Edit",
        50005 => "Hyperlink",
        50006 => "Image",
        50007 => "ListItem",
        50008 => "List",
        50009 => "Menu",
        50011 => "MenuItem",
        50012 => "ProgressBar",
        50013 => "RadioButton",
        50014 => "ScrollBar",
        50015 => "Slider",
        50018 => "Tab",
        50019 => "TabItem",
        50020 => "Text",
        50023 => "Tree",
        50024 => "TreeItem",
        50025 => "Custom",
        50026 => "Group",
        50032 => "Window",
        50033 => "Pane",
        50036 => "Table",
        50037 => "TitleBar",
        _ => "Other",
    }
}

/// A window's picture as straight RGBA pixels, row by row from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Makes this process see every window in physical pixels, as UI Automation reports them, so
/// rectangles from both line up on a scaled display. Call once, first.
pub fn use_physical_pixels() {
    imp::use_physical_pixels();
}

/// The visible top-level window of process `pid` with the title `title`, as a window handle.
pub fn find_window(pid: u32, title: &str) -> Option<isize> {
    imp::find_window(pid, title)
}

/// Moves and sizes a window, in physical pixels.
pub fn place_window(window: isize, rect: Rect) -> io::Result<()> {
    imp::place_window(window, rect)
}

/// The window's own rectangle on the screen.
pub fn window_rect(window: isize) -> io::Result<Rect> {
    imp::window_rect(window)
}

/// Asks the window to close, as its close button would.
pub fn close_window(window: isize) {
    imp::close_window(window);
}

/// Everything UI Automation finds inside the window, in tree order.
pub fn elements(window: isize) -> io::Result<Vec<Element>> {
    imp::elements(window)
}

/// Presses the first enabled, visible element of the app named `name` that can be pressed (never
/// Windows' own caption buttons, so "Close" is a dialog's). Returns whether one was found.
pub fn invoke(window: isize, name: &str) -> io::Result<bool> {
    imp::invoke(window, name)
}

/// Types `text` into the first visible box of the app named `name`, replacing what it held, as a
/// person typing would (the box tells the app its text changed). Returns whether one was found.
pub fn set_text(window: isize, name: &str, text: &str) -> io::Result<bool> {
    imp::set_text(window, name, text)
}

/// Scrolls the window's largest scrollable area to `percent` (0 to 100) of the way down. Returns
/// `false` when nothing in the window scrolls.
pub fn scroll_to(window: isize, percent: f64) -> io::Result<bool> {
    imp::scroll_to(window, percent)
}

/// Scrolls the window's largest scrollable area so the first element named `name` is in view, a
/// little below the top. Returns `false` when there is no such element or nothing scrolls, and
/// does nothing when the element is already fully in view. Call it from a thread other than the
/// window's own: the window answers on its own thread.
pub fn scroll_into_view(window: isize, name: &str) -> io::Result<bool> {
    imp::scroll_into_view(window, name)
}

/// What the window draws now, even when other windows cover it.
pub fn capture(window: isize) -> io::Result<Picture> {
    imp::capture(window)
}

#[cfg(windows)]
mod imp {
    use std::io;

    use windows::Win32::{
        CUIAutomation, CoCreateInstance, CoInitializeEx, IUIAutomation, IUIAutomationElement,
        IUIAutomationInvokePattern, IUIAutomationScrollPattern, IUIAutomationValuePattern,
        TreeScope_Subtree, UIA_ScrollPatternNoScroll,
    };
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, GetWindowDC, ReleaseDC, SelectObject,
    };
    use windows_sys::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
        PostMessageW, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, WM_CLOSE,
    };

    use super::{Element, Picture, Rect};

    // COINIT_MULTITHREADED and CLSCTX_INPROC_SERVER (their headers are not among the features this
    // crate takes).
    const MULTITHREADED: u32 = 0;
    const IN_PROCESS: u32 = 1;
    const INVOKE_PATTERN: i32 = 10000;
    const SCROLL_PATTERN: i32 = 10004;
    const VALUE_PATTERN: i32 = 10002;
    /// PW_RENDERFULLCONTENT: draws what DirectComposition shows (a WinUI window), not a blank.
    const RENDER_FULL_CONTENT: PRINT_WINDOW_FLAGS = 2;

    fn automation() -> io::Result<IUIAutomation> {
        // SAFETY: initializes COM for this thread; a second call only returns a status.
        let _ = unsafe { CoInitializeEx(None, MULTITHREADED) };
        // SAFETY: CUIAutomation is the CLSID of IUIAutomation's class; no outer object.
        unsafe { CoCreateInstance(&CUIAutomation, None, IN_PROCESS) }.map_err(io::Error::other)
    }

    fn all(window: isize) -> io::Result<Vec<IUIAutomationElement>> {
        let uia = automation()?;
        // SAFETY: `window` is a window handle; UI Automation checks it and fails on a stale one.
        let root = unsafe { uia.ElementFromHandle(window as _) }.map_err(io::Error::other)?;
        // SAFETY: a plain condition object from the same automation instance.
        let every = unsafe { uia.CreateTrueCondition() }.map_err(io::Error::other)?;
        // SAFETY: searches below the root element with a valid condition.
        let found = unsafe { root.FindAll(TreeScope_Subtree, &every) }.map_err(io::Error::other)?;
        // SAFETY: reads the length of the array just returned.
        let count = unsafe { found.Length() }.map_err(io::Error::other)?;
        let mut out = Vec::new();
        for index in 0..count {
            // SAFETY: the index is inside the array's length.
            if let Ok(element) = unsafe { found.GetElement(index) } {
                out.push(element);
            }
        }
        Ok(out)
    }

    fn describe(element: &IUIAutomationElement) -> Element {
        // SAFETY: reads a property of a live element; a failure gives a default.
        let name = unsafe { element.CurrentName() }
            .map(|b| b.display().to_string())
            .unwrap_or_default();
        // SAFETY: as above.
        let control = unsafe { element.CurrentControlType() }.unwrap_or_default();
        // SAFETY: as above.
        let class = unsafe { element.CurrentClassName() }
            .map(|b| b.display().to_string())
            .unwrap_or_default();
        // SAFETY: as above.
        let r = unsafe { element.CurrentBoundingRectangle() }.unwrap_or_default();
        // SAFETY: as above.
        let offscreen = unsafe { element.CurrentIsOffscreen() }.is_ok_and(|b| b.as_bool());
        // SAFETY: as above.
        let enabled = unsafe { element.CurrentIsEnabled() }.is_ok_and(|b| b.as_bool());
        Element {
            name,
            control,
            class,
            rect: Rect {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            },
            offscreen,
            enabled,
            popup: None,
        }
    }

    pub fn elements(window: isize) -> io::Result<Vec<Element>> {
        let found = all(window)?;
        let mut out: Vec<Element> = found.iter().map(describe).collect();
        // What is inside each named pop-up (a dialog), matched back by what it reports.
        let uia = automation()?;
        // SAFETY: a plain condition object from the automation instance.
        let every = unsafe { uia.CreateTrueCondition() }.map_err(io::Error::other)?;
        for (popup, seen) in found.iter().zip(out.clone()) {
            if seen.class != "Popup" || seen.name.is_empty() || seen.name == "Pop-up" {
                continue;
            }
            // SAFETY: searches below a live element with a valid condition.
            let Ok(inside) = (unsafe { popup.FindAll(TreeScope_Subtree, &every) }) else {
                continue;
            };
            // SAFETY: reads the length of the array just returned.
            let count = unsafe { inside.Length() }.unwrap_or(0);
            for index in 0..count {
                // SAFETY: the index is inside the array's length.
                let Ok(element) = (unsafe { inside.GetElement(index) }) else {
                    continue;
                };
                let member = describe(&element);
                for e in out.iter_mut().filter(|e| e.popup.is_none()) {
                    if e.name == member.name
                        && e.class == member.class
                        && e.rect == member.rect
                        && e.control == member.control
                    {
                        e.popup = Some(seen.name.clone());
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn invoke(window: isize, name: &str) -> io::Result<bool> {
        for element in all(window)? {
            let seen = describe(&element);
            if seen.name != name || seen.offscreen || !seen.enabled || seen.class.is_empty() {
                continue;
            }
            // SAFETY: asks a live element for its Invoke pattern, typed as that interface.
            let pattern = unsafe {
                element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(INVOKE_PATTERN)
            };
            if let Ok(pattern) = pattern {
                // SAFETY: presses the element through its own pattern.
                unsafe { pattern.Invoke() }.ok().map_err(io::Error::other)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn set_text(window: isize, name: &str, text: &str) -> io::Result<bool> {
        for element in all(window)? {
            let seen = describe(&element);
            if seen.name != name || seen.offscreen || !seen.enabled || seen.class.is_empty() {
                continue;
            }
            // SAFETY: asks a live element for its Value pattern, typed as that interface.
            let pattern =
                unsafe { element.GetCurrentPatternAs::<IUIAutomationValuePattern>(VALUE_PATTERN) };
            if let Ok(pattern) = pattern {
                // SAFETY: sets the box's text through its own pattern; the BSTR lives for the call.
                unsafe { pattern.SetValue(&windows::core::BSTR::from(text)) }
                    .ok()
                    .map_err(io::Error::other)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn scroll_to(window: isize, percent: f64) -> io::Result<bool> {
        let mut best: Option<(i64, IUIAutomationScrollPattern)> = None;
        for element in all(window)? {
            // SAFETY: asks a live element for its Scroll pattern, typed as that interface.
            let Ok(pattern) = (unsafe {
                element.GetCurrentPatternAs::<IUIAutomationScrollPattern>(SCROLL_PATTERN)
            }) else {
                continue;
            };
            // SAFETY: reads a property of the pattern just returned.
            if !unsafe { pattern.CurrentVerticallyScrollable() }.is_ok_and(|b| b.as_bool()) {
                continue;
            }
            let r = describe(&element).rect;
            let area = i64::from(r.width()) * i64::from(r.height());
            if best.as_ref().is_none_or(|(a, _)| area > *a) {
                best = Some((area, pattern));
            }
        }
        let Some((_, pattern)) = best else {
            return Ok(false);
        };
        // SAFETY: scrolls only vertically, to a percentage UI Automation checks.
        unsafe { pattern.SetScrollPercent(UIA_ScrollPatternNoScroll, percent.clamp(0.0, 100.0)) }
            .ok()
            .map_err(io::Error::other)?;
        Ok(true)
    }

    pub fn scroll_into_view(window: isize, name: &str) -> io::Result<bool> {
        let elements = all(window)?;
        // The largest area that scrolls up and down is the page's list.
        let mut best: Option<(i64, IUIAutomationScrollPattern, Rect, &IUIAutomationElement)> = None;
        for element in &elements {
            // Only a ScrollViewer is asked, which keeps this to a few calls and not hundreds.
            // SAFETY: reads a property of a live element; a failure gives an empty name.
            let class = unsafe { element.CurrentClassName() }
                .map(|b| b.display().to_string())
                .unwrap_or_default();
            if class != "ScrollViewer" {
                continue;
            }
            // SAFETY: asks a live element for its Scroll pattern, typed as that interface.
            let Ok(pattern) = (unsafe {
                element.GetCurrentPatternAs::<IUIAutomationScrollPattern>(SCROLL_PATTERN)
            }) else {
                continue;
            };
            // SAFETY: reads a property of the pattern just returned.
            if !unsafe { pattern.CurrentVerticallyScrollable() }.is_ok_and(|b| b.as_bool()) {
                continue;
            }
            let r = describe(element).rect;
            let area = i64::from(r.width()) * i64::from(r.height());
            if best.as_ref().is_none_or(|(a, ..)| area > *a) {
                best = Some((area, pattern, r, element));
            }
        }
        let Some((_, pattern, view, viewer)) = best else {
            return Ok(false);
        };
        // What the list holds, in order, and where the setting is among it.
        let uia = automation()?;
        // SAFETY: a plain condition object from the automation instance.
        let every = unsafe { uia.CreateTrueCondition() }.map_err(io::Error::other)?;
        // SAFETY: searches below a live element with a valid condition.
        let found =
            unsafe { viewer.FindAll(TreeScope_Subtree, &every) }.map_err(io::Error::other)?;
        // SAFETY: reads the length of the array just returned.
        let count = unsafe { found.Length() }.unwrap_or(0);
        let inside: Vec<IUIAutomationElement> = (0..count)
            // SAFETY: the index is inside the array's length.
            .filter_map(|index| unsafe { found.GetElement(index) }.ok())
            .collect();
        let Some(target) = inside.iter().position(|e| {
            // SAFETY: reads a property of a live element; a failure gives an empty name.
            unsafe { e.CurrentName() }.is_ok_and(|n| n.display().to_string() == name)
        }) else {
            return Ok(false);
        };
        // Whether an element shows, with the two calls that say so.
        let visible = |e: &IUIAutomationElement| {
            // SAFETY: reads properties of a live element; a failure counts as not showing.
            unsafe { e.CurrentIsOffscreen() }.is_ok_and(|b| !b.as_bool())
                && unsafe { e.CurrentBoundingRectangle() }
                    .is_ok_and(|r| r.right > r.left && r.bottom > r.top)
        };
        // An element scrolled out of view reports no place at all (32000,32000, size 0), so where
        // it is can only be read once it shows.
        let shows = |index: usize| {
            let seen = describe(&inside[index]);
            (!seen.offscreen && !seen.rect.is_empty()).then_some(seen)
        };
        if let Some(seen) = shows(target)
            && seen.rect.top >= view.top
            && seen.rect.bottom <= view.bottom
        {
            return Ok(true);
        }
        // SAFETY: reads a property of the pattern: how much of the content shows.
        let size = unsafe { pattern.CurrentVerticalViewSize() }.unwrap_or(100.0);
        if size <= 0.0 || size >= 100.0 {
            return Ok(false);
        }
        let set = |percent: f64| -> io::Result<()> {
            // SAFETY: scrolls only vertically, to a percentage UI Automation checks.
            unsafe {
                pattern.SetScrollPercent(UIA_ScrollPatternNoScroll, percent.clamp(0.0, 100.0))
            }
            .ok()
            .map_err(io::Error::other)
        };
        // Jump to where the setting should be if the list were even, then narrow in from the side
        // it turns out to be on: a few instant jumps, not a slow slide down the page.
        let (mut low, mut high) = (0.0, 100.0);
        let mut percent = target as f64 / inside.len() as f64 * 100.0;
        let mut landed = None;
        for _ in 0..12 {
            set(percent)?;
            // Windows lays the list out again a moment after it moves; look until it has, or give
            // up on this place.
            let mut shown: Vec<usize> = Vec::new();
            for _ in 0..4 {
                std::thread::sleep(std::time::Duration::from_millis(60));
                if let Some(seen) = shows(target) {
                    landed = Some(seen);
                    break;
                }
                // Which part of the list shows, from every second element: enough to tell which way.
                // The list's own scroll bar is in the tree after everything else and always shows,
                // so it says nothing about where the rows are.
                shown = (0..inside.len())
                    .step_by(2)
                    .filter(|i| visible(&inside[*i]))
                    .filter(|i| {
                        // SAFETY: reads a property of a live element; a failure gives an empty name.
                        let class = unsafe { inside[*i].CurrentClassName() }
                            .map(|b| b.display().to_string())
                            .unwrap_or_default();
                        !class.contains("Scroll")
                            && !class.contains("Thumb")
                            && !class.contains("RepeatButton")
                    })
                    .collect();
                if !shown.is_empty() {
                    break;
                }
            }
            if landed.is_some() {
                break;
            }
            match (shown.first(), shown.last()) {
                (Some(first), _) if target < *first => high = percent,
                (_, Some(last)) if target > *last => low = percent,
                _ => {}
            }
            // Between the side it was found to be on and the end it must be before.
            percent = if shown.is_empty() {
                percent
            } else {
                (low + high) / 2.0
            };
        }
        let Some(seen) = landed else {
            return Ok(false);
        };
        // It shows now, so its place is known: put it in the middle of the view.
        // SAFETY: reads how far down the pattern has scrolled.
        let now = unsafe { pattern.CurrentVerticalScrollPercent() }.unwrap_or(percent);
        let viewport = f64::from(view.height());
        let travel = viewport * 100.0 / size - viewport;
        if travel <= 0.0 {
            return Ok(true);
        }
        let at = f64::from(seen.rect.top - view.top) + now / 100.0 * travel;
        let height = f64::from(seen.rect.height());
        let top = (at - (viewport - height) / 2.0).clamp(0.0, travel);
        set(top / travel * 100.0)?;
        Ok(true)
    }

    struct Search {
        pid: u32,
        title: Vec<u16>,
        found: HWND,
    }

    unsafe extern "system" fn each_window(window: HWND, data: LPARAM) -> i32 {
        // SAFETY: `data` is the `Search` that `find_window` passed, alive for the whole call.
        let search = unsafe { &mut *(data as *mut Search) };
        let mut pid = 0;
        // SAFETY: `window` comes from EnumWindows; `pid` is a valid out pointer.
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        // SAFETY: as above.
        if pid != search.pid || unsafe { IsWindowVisible(window) } == 0 {
            return 1;
        }
        let mut text = [0u16; 256];
        // SAFETY: the buffer and its length match.
        let length = unsafe { GetWindowTextW(window, text.as_mut_ptr(), 256) };
        let length = usize::try_from(length).unwrap_or(0);
        if text.get(..length) == Some(search.title.as_slice()) {
            search.found = window;
            return 0;
        }
        1
    }

    pub fn use_physical_pixels() {
        use windows_sys::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
        };
        // SAFETY: sets this process's own DPI awareness; it only fails when already set.
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    }

    pub fn find_window(pid: u32, title: &str) -> Option<isize> {
        let mut search = Search {
            pid,
            title: title.encode_utf16().collect(),
            found: std::ptr::null_mut(),
        };
        // SAFETY: the callback only reads `search` through the pointer, during this call.
        unsafe { EnumWindows(Some(each_window), &mut search as *mut Search as LPARAM) };
        (!search.found.is_null()).then_some(search.found as isize)
    }

    pub fn place_window(window: isize, r: Rect) -> io::Result<()> {
        // SAFETY: moves a window by handle; a stale handle only fails.
        let done = unsafe {
            SetWindowPos(
                window as HWND,
                std::ptr::null_mut(),
                r.left,
                r.top,
                r.width(),
                r.height(),
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if done == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn window_rect(window: isize) -> io::Result<Rect> {
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: `r` is a valid out pointer.
        if unsafe { GetWindowRect(window as HWND, &mut r) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Rect {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        })
    }

    pub fn close_window(window: isize) {
        // SAFETY: posts a close request; a stale handle only fails.
        unsafe { PostMessageW(window as HWND, WM_CLOSE, 0, 0) };
    }

    pub fn capture(window: isize) -> io::Result<Picture> {
        let r = window_rect(window)?;
        let (width, height) = (r.width(), r.height());
        if width <= 0 || height <= 0 {
            return Err(io::Error::other("the window has no size"));
        }
        let hwnd = window as HWND;
        // SAFETY: device contexts and a bitmap are created, used and released in this function.
        unsafe {
            let screen = GetWindowDC(hwnd);
            let memory = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let old = SelectObject(memory, bitmap);
            let printed = PrintWindow(hwnd, memory, RENDER_FULL_CONTENT);
            SelectObject(memory, old);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut bgra = vec![0u8; (width * height * 4) as usize];
            let rows = GetDIBits(
                memory,
                bitmap,
                0,
                height as u32,
                bgra.as_mut_ptr().cast(),
                &mut info,
                DIB_RGB_COLORS,
            );
            DeleteObject(bitmap);
            DeleteDC(memory);
            ReleaseDC(hwnd, screen);
            if printed == 0 || rows == 0 {
                return Err(io::Error::other("the window could not be captured"));
            }
            for pixel in bgra.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
                pixel[3] = 255;
            }
            Ok(Picture {
                width: width as u32,
                height: height as u32,
                rgba: bgra,
            })
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    use super::{Element, Picture, Rect};

    fn unsupported() -> io::Error {
        io::Error::new(io::ErrorKind::Unsupported, "UI Automation is Windows only")
    }
    pub fn use_physical_pixels() {}
    pub fn find_window(_pid: u32, _title: &str) -> Option<isize> {
        None
    }
    pub fn place_window(_window: isize, _rect: Rect) -> io::Result<()> {
        Err(unsupported())
    }
    pub fn window_rect(_window: isize) -> io::Result<Rect> {
        Err(unsupported())
    }
    pub fn close_window(_window: isize) {}
    pub fn elements(_window: isize) -> io::Result<Vec<Element>> {
        Err(unsupported())
    }
    pub fn invoke(_window: isize, _name: &str) -> io::Result<bool> {
        Err(unsupported())
    }
    pub fn scroll_to(_window: isize, _percent: f64) -> io::Result<bool> {
        Err(unsupported())
    }
    pub fn scroll_into_view(_window: isize, _name: &str) -> io::Result<bool> {
        Err(unsupported())
    }
    pub fn set_text(_window: isize, _name: &str, _text: &str) -> io::Result<bool> {
        Err(unsupported())
    }
    pub fn capture(_window: isize) -> io::Result<Picture> {
        Err(unsupported())
    }
}
