//! Text that Windows keeps elsewhere: a registry label such as `@shell32.dll,-8506` names a string
//! in a program's resources, in the person's language.

/// The text an indirect string (`@file,-id` or `@{package?ms-resource://...}`) names. `None` when it
/// cannot be read; plain text that does not start with `@` comes back as it is.
pub fn indirect(source: &str) -> Option<String> {
    if !source.starts_with('@') {
        return Some(source.to_string());
    }
    imp::indirect(source)
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::UI::Shell::SHLoadIndirectString;

    pub fn indirect(source: &str) -> Option<String> {
        let source_w: Vec<u16> = source.encode_utf16().chain(std::iter::once(0)).collect();
        let mut buffer = [0u16; 512];
        // SAFETY: `source_w` is zero-terminated and outlives the call; the buffer's length is passed
        // in characters; the reserved pointer must be null.
        let result = unsafe {
            SHLoadIndirectString(
                source_w.as_ptr(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                std::ptr::null(),
            )
        };
        if result < 0 {
            return None;
        }
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        let text = String::from_utf16_lossy(&buffer[..end]);
        (!text.is_empty()).then_some(text)
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn indirect(_: &str) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_comes_back_and_a_windows_string_is_read() {
        assert_eq!(
            indirect("Scan with Tool").as_deref(),
            Some("Scan with Tool")
        );
        if cfg!(windows) {
            // "Open" in the Windows language, from shell32's resources.
            assert!(indirect("@shell32.dll,-12850").is_some_and(|t| !t.is_empty()));
            assert_eq!(indirect("@nothing-here.dll,-1"), None);
        }
    }
}
