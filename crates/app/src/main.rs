//! FusionPC's desktop app on egui. Labels are drawn by DirectWrite (`text`), colours follow
//! Windows (`theme`), and the window opens where it was last (`shell`).
#![windows_subsystem = "windows"]
// A page's `Action` carries a whole question for one frame and is never stored, so its size does
// not matter.
#![allow(clippy::large_enum_variant)]

mod about;
mod activity;
mod applog;
mod apps;
mod back;
mod background;
mod catalog;
mod checkup;
mod contextmenu;
mod disk;
mod drivecard;
mod drivers;
mod duplicates;
mod exclusions;
mod extensions;
mod features;
mod files;
mod help;
mod ignitioncard;
mod junk;
mod leftovers;
mod logos;
mod menu;
mod optimizations;
mod overview;
mod power;
mod problem;
mod reactor;
mod recommended;
mod registry;
mod repair;
mod restore;
mod rules;
mod schedule;
mod search;
mod security;
mod selfupdate;
mod shell;
mod space;
mod startcard;
mod startup;
mod text;
mod theme;
mod tiles;
mod traces;
mod widgets;
mod winapps;
mod wingetfix;

/// Held for the app's lifetime: a second start finds it and brings the first window forward.
/// Its own name while the WinUI app still exists, so both can be compared side by side.
const ONE_WINDOW: &str = "FusionPC.Gui.SingleInstance";

fn main() -> eframe::Result {
    // The copy started by "Run as administrator" waits a few seconds for the old one to close.
    let patient = std::env::args().any(|a| a == fusionpc_core::elevation::AFTER_ELEVATION);
    let Some(_only_one) = claim_single_instance(patient) else {
        // The first copy may still be opening its window; one that has none at all (stuck, or
        // started where this desktop cannot see it) is said, not passed over in silence.
        if !keep_trying(FIRST_WINDOW_TRIES, || {
            fusionpc_win::focus_window(shell::TITLE)
        }) {
            fusionpc_win::show_warning(shell::TITLE, NO_FIRST_WINDOW);
        }
        return Ok(());
    };
    // The window's thread (this one) draws ahead of the readings, which keep every core busy
    // for the first seconds; without this the first frame waits half a second for them.
    let _ = fusionpc_win::put_this_thread_first();
    // After the claim, so a second start never moves away the running copy's log.
    applog::start();
    applog::install_panic_hook();
    // Every change the app makes goes to the audit log, which Activity reads.
    fusionpc_core::audit::enable(std::env::var_os("FUSIONPC_NO_EVENTS").is_none());
    if fusionpc_win::is_elevated() == Some(true) {
        let _ =
            fusionpc_core::audit::register_event_source(&fusionpc_core::registry::SystemRegistry);
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(shell::TITLE)
            .with_inner_size([1100.0, 760.0])
            .with_min_inner_size(shell::MIN_SIZE)
            .with_icon(window_icon().unwrap_or_default()),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "FusionPC",
        options,
        Box::new(|cc| Ok(Box::new(shell::Shell::new(cc)))),
    )
}

/// FusionPC's reactor icon for the title bar and taskbar (eframe would show its own otherwise).
/// `None` if the bundled picture cannot be decoded, which a test rules out.
fn window_icon() -> Option<eframe::egui::IconData> {
    const PNG: &[u8] = include_bytes!("../assets/fusionpc-256.png");
    let (width, height, rgba) = decode_png(PNG)?;
    Some(eframe::egui::IconData {
        rgba,
        width,
        height,
    })
}

/// A PNG as width, height and 8-bit RGBA with straight alpha; `None` if it does not decode.
fn decode_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut buffer).ok()?;
    if frame.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buffer.truncate(frame.buffer_size());
    let rgba = match frame.color_type {
        png::ColorType::Rgba => buffer,
        // A grey picture with alpha: each grey value is its red, green and blue.
        png::ColorType::GrayscaleAlpha => buffer
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[grey, alpha]| [grey, grey, grey, alpha])
            .collect(),
        _ => return None,
    };
    Some((frame.width, frame.height, rgba))
}

/// How often, 200 ms apart, a second start looks for the first copy's window (4 seconds).
const FIRST_WINDOW_TRIES: u32 = 20;

const NO_FIRST_WINDOW: &str = "FusionPC is already running, but its window cannot be found.\n\n\
     Open Task Manager (Ctrl+Shift+Esc), end fusionpc.exe on the Details tab, then start \
     FusionPC again. If it was started as administrator, Task Manager may need to be too.";

/// Calls `found` up to `tries` times, 200 ms apart, until it answers yes.
fn keep_trying(tries: u32, mut found: impl FnMut() -> bool) -> bool {
    for n in 0..tries {
        if found() {
            return true;
        }
        if n + 1 < tries {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    false
}

fn claim_single_instance(patient: bool) -> Option<fusionpc_win::SingleInstance> {
    let wait = std::time::Duration::from_secs(if patient { 10 } else { 0 });
    let deadline = std::time::Instant::now() + wait;
    loop {
        if let Some(claim) = fusionpc_win::single_instance(ONE_WINDOW) {
            return Some(claim);
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_second_start_stops_looking_once_the_window_is_found_and_gives_up_after_its_tries() {
        let mut asked = 0;
        assert!(super::keep_trying(5, || {
            asked += 1;
            asked == 2
        }));
        assert_eq!(asked, 2);
        let mut asked = 0;
        assert!(!super::keep_trying(3, || {
            asked += 1;
            false
        }));
        assert_eq!(asked, 3);
        assert!(!super::keep_trying(0, || true));
    }

    #[test]
    fn the_window_icon_decodes() {
        let icon = super::window_icon().expect("icon");
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
