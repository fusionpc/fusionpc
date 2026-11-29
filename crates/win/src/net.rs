//! What FusionPC's own updater needs from Windows: HTTPS downloads through WinHTTP, a file's
//! SHA-256 through CNG (`bcrypt`), and its Authenticode signature through `WinVerifyTrust`. No
//! `curl`, PowerShell or other program is started.

use std::io;
use std::path::Path;

/// Downloads `url` (HTTPS only) into memory, at most `limit` bytes.
pub fn get(url: &str, limit: usize) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    imp::fetch(url, &mut |chunk| {
        if body.len() + chunk.len() > limit {
            return Err(io::Error::other(format!(
                "the answer is larger than {limit} bytes"
            )));
        }
        body.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(body)
}

/// Downloads `url` (HTTPS only) into the new file `to`, calling `progress` with the bytes so far
/// and the total when the server gives one. A failed download leaves no file behind.
pub fn download(
    url: &str,
    to: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> io::Result<u64> {
    use std::io::Write;
    let mut file = std::fs::File::create(to)?;
    let mut got = 0_u64;
    let result = imp::fetch_sized(url, &mut |chunk, total| {
        file.write_all(chunk)?;
        got += chunk.len() as u64;
        progress(got, total);
        Ok(())
    })
    .and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = result {
        // The half-written file this function just created; nothing else is ever removed here.
        #[allow(clippy::disallowed_methods)]
        let _ = std::fs::remove_file(to);
        return Err(e);
    }
    Ok(got)
}

/// The SHA-256 of the file at `path`, as lower-case hex.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    imp::sha256_file(path)
}

/// What Windows says about a file's Authenticode signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signature {
    /// Signed, the signature is valid and chains to a trusted root; with the signer's name and
    /// its certificate's full subject as Windows writes it (`C=…, S=…, L=…, O=…, CN=…`), which
    /// is what identifies it.
    Valid { signer: String, subject: String },
    /// Not signed at all.
    Unsigned,
    /// Signed, but Windows does not trust it (tampered, expired, untrusted root, revoked...).
    Untrusted { code: i32 },
}

/// Checks the Authenticode signature embedded in the file at `path`. Revocation is checked for
/// the whole chain except the root.
pub fn signature(path: &Path) -> io::Result<Signature> {
    imp::signature(path)
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::Signature;
    use std::io::{self, Read};
    use std::path::Path;
    use windows_sys::Win32::Networking::WinHttp::{
        URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
        WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest,
    };

    /// WINHTTP_QUERY_CONTENT_LENGTH.
    const CONTENT_LENGTH: u32 = 5;

    struct Handle(*mut core::ffi::c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: a WinHTTP handle opened below, closed once.
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn opened(handle: *mut core::ffi::c_void) -> io::Result<Handle> {
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Handle(handle))
        }
    }

    pub fn fetch(url: &str, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
        fetch_sized(url, &mut |chunk, _| sink(chunk))
    }

    /// Receives each piece of the answer and the total size when the server gives one.
    type Sink<'a> = dyn FnMut(&[u8], Option<u64>) -> io::Result<()> + 'a;

    pub fn fetch_sized(url: &str, sink: &mut Sink<'_>) -> io::Result<()> {
        if !url.to_ascii_lowercase().starts_with("https://") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "only https:// addresses are downloaded",
            ));
        }
        let url_w = wide(url);
        let mut host = vec![0_u16; 256];
        let mut path = vec![0_u16; 4096];
        // SAFETY: an all-zero URL_COMPONENTS is valid; the buffers outlive the call.
        let mut parts: URL_COMPONENTS = unsafe { std::mem::zeroed() };
        parts.dwStructSize = std::mem::size_of::<URL_COMPONENTS>() as u32;
        parts.lpszHostName = host.as_mut_ptr();
        parts.dwHostNameLength = host.len() as u32;
        parts.lpszUrlPath = path.as_mut_ptr();
        parts.dwUrlPathLength = path.len() as u32;
        // Extra info (the query) is appended to the path by asking for it separately.
        let mut extra = vec![0_u16; 4096];
        parts.lpszExtraInfo = extra.as_mut_ptr();
        parts.dwExtraInfoLength = extra.len() as u32;
        // SAFETY: the URL is zero-terminated (length 0 means "up to the terminator").
        if unsafe { WinHttpCrackUrl(url_w.as_ptr(), 0, 0, &raw mut parts) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let host = String::from_utf16_lossy(&host[..parts.dwHostNameLength as usize]);
        let object = format!(
            "{}{}",
            String::from_utf16_lossy(&path[..parts.dwUrlPathLength as usize]),
            String::from_utf16_lossy(&extra[..parts.dwExtraInfoLength as usize])
        );
        let agent = wide(&format!("FusionPC/{}", env!("CARGO_PKG_VERSION")));
        // SAFETY: zero-terminated agent; automatic proxy settings; no bypass list.
        let session = opened(unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        })?;
        let host_w = wide(&host);
        // SAFETY: the session is open; the host is zero-terminated.
        let connection =
            opened(unsafe { WinHttpConnect(session.0, host_w.as_ptr(), parts.nPort, 0) })?;
        let verb = wide("GET");
        let object_w = wide(&object);
        // SAFETY: the connection is open; strings are zero-terminated; null version, referrer and
        // accept types mean the defaults.
        let request = opened(unsafe {
            WinHttpOpenRequest(
                connection.0,
                verb.as_ptr(),
                object_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        })?;
        // SAFETY: the request is open; no extra headers or body.
        if unsafe { WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the request was sent.
        if unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let number = |level: u32| -> Option<u64> {
            let mut value = 0_u32;
            let mut size = 4_u32;
            // SAFETY: a number query writes four bytes into `value`.
            let ok = unsafe {
                WinHttpQueryHeaders(
                    request.0,
                    level | WINHTTP_QUERY_FLAG_NUMBER,
                    std::ptr::null(),
                    (&raw mut value).cast(),
                    &raw mut size,
                    std::ptr::null_mut(),
                )
            };
            (ok != 0).then_some(u64::from(value))
        };
        let status = number(WINHTTP_QUERY_STATUS_CODE).unwrap_or(0);
        if status != 200 {
            return Err(io::Error::other(format!("the server answered {status}")));
        }
        let total = number(CONTENT_LENGTH);
        let mut buffer = vec![0_u8; 64 * 1024];
        loop {
            let mut read = 0_u32;
            // SAFETY: the buffer holds the number of bytes passed; `read` is writable.
            let ok = unsafe {
                WinHttpReadData(
                    request.0,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    &raw mut read,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if read == 0 {
                return Ok(());
            }
            sink(&buffer[..read as usize], total)?;
        }
    }

    pub fn sha256_file(path: &Path) -> io::Result<String> {
        use windows_sys::Win32::Security::Cryptography::{
            BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash,
            BCryptFinishHash, BCryptHashData,
        };
        let mut file = std::fs::File::open(path)?;
        let mut hash: BCRYPT_HASH_HANDLE = std::ptr::null_mut();
        // SAFETY: the pseudo handle for SHA-256; CNG allocates the hash object itself.
        let status = unsafe {
            BCryptCreateHash(
                BCRYPT_SHA256_ALG_HANDLE,
                &raw mut hash,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
                0,
                0,
            )
        };
        if status != 0 {
            return Err(io::Error::other(format!("CNG refused (0x{status:08X})")));
        }
        let mut buffer = vec![0_u8; 1024 * 1024];
        let result = (|| -> io::Result<String> {
            loop {
                let n = file.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                // SAFETY: the hash is open; `n` bytes of the buffer are filled.
                let status = unsafe { BCryptHashData(hash, buffer.as_ptr(), n as u32, 0) };
                if status != 0 {
                    return Err(io::Error::other(format!("CNG refused (0x{status:08X})")));
                }
            }
            let mut digest = [0_u8; 32];
            // SAFETY: SHA-256 gives 32 bytes.
            let status = unsafe { BCryptFinishHash(hash, digest.as_mut_ptr(), 32, 0) };
            if status != 0 {
                return Err(io::Error::other(format!("CNG refused (0x{status:08X})")));
            }
            Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
        })();
        // SAFETY: the hash was created above and is destroyed once.
        unsafe { BCryptDestroyHash(hash) };
        result
    }

    pub fn signature(path: &Path) -> io::Result<Signature> {
        use windows_sys::Win32::Security::Cryptography::{
            CERT_NAME_RDN_TYPE, CERT_NAME_SIMPLE_DISPLAY_TYPE, CERT_X500_NAME_STR,
            CertGetNameStringW,
        };
        use windows_sys::Win32::Security::WinTrust::{
            WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_FILE_INFO, WTD_CHOICE_FILE,
            WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT, WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE,
            WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvSignerFromChain,
            WTHelperProvDataFromStateData, WinVerifyTrust,
        };
        /// TRUST_E_NOSIGNATURE, TRUST_E_SUBJECT_FORM_UNKNOWN, TRUST_E_PROVIDER_UNKNOWN.
        const NOT_SIGNED: [i32; 3] = [
            0x800B_0100_u32 as i32,
            0x800B_0003_u32 as i32,
            0x800B_0001_u32 as i32,
        ];
        let path_w = wide(&path.to_string_lossy());
        let mut file = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: path_w.as_ptr(),
            ..WINTRUST_FILE_INFO::default()
        };
        let mut data = WINTRUST_DATA {
            cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
            dwUnionChoice: WTD_CHOICE_FILE,
            dwStateAction: WTD_STATEACTION_VERIFY,
            dwProvFlags: WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
            ..WINTRUST_DATA::default()
        };
        data.Anonymous.pFile = &raw mut file;
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: the structures are filled as the documentation asks and outlive both calls.
        let code = unsafe {
            WinVerifyTrust(
                std::ptr::null_mut(),
                &raw mut action,
                (&raw mut data).cast(),
            )
        };
        let mut signer = String::new();
        let mut subject = String::new();
        if code == 0 {
            // SAFETY: the state data is valid until the close below; each pointer is checked.
            unsafe {
                let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
                if !provider.is_null() {
                    let sgnr = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
                    if !sgnr.is_null() && (*sgnr).csCertChain > 0 && !(*sgnr).pasCertChain.is_null()
                    {
                        let cert = (*(*sgnr).pasCertChain).pCert;
                        let mut name = [0_u16; 256];
                        let len = CertGetNameStringW(
                            cert,
                            CERT_NAME_SIMPLE_DISPLAY_TYPE,
                            0,
                            std::ptr::null(),
                            name.as_mut_ptr(),
                            name.len() as u32,
                        ) as usize;
                        if len > 1 {
                            signer = String::from_utf16_lossy(&name[..len - 1]);
                        }
                        // The whole subject, as `C=…, O=…, CN=…`.
                        let format: u32 = CERT_X500_NAME_STR;
                        let mut full = [0_u16; 1024];
                        let len = CertGetNameStringW(
                            cert,
                            CERT_NAME_RDN_TYPE,
                            0,
                            (&raw const format).cast(),
                            full.as_mut_ptr(),
                            full.len() as u32,
                        ) as usize;
                        if len > 1 {
                            subject = String::from_utf16_lossy(&full[..len - 1]);
                        }
                    }
                }
            }
        }
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        // SAFETY: closes the state the verify call opened.
        unsafe {
            WinVerifyTrust(
                std::ptr::null_mut(),
                &raw mut action,
                (&raw mut data).cast(),
            )
        };
        Ok(match code {
            0 => Signature::Valid { signer, subject },
            c if NOT_SIGNED.contains(&c) => Signature::Unsigned,
            c => Signature::Untrusted { code: c },
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Signature;
    use std::io;
    use std::path::Path;

    fn none<T>() -> io::Result<T> {
        Err(io::Error::other("only on Windows"))
    }
    pub fn fetch(_: &str, _: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
        none()
    }
    pub fn fetch_sized(
        _: &str,
        _: &mut dyn FnMut(&[u8], Option<u64>) -> io::Result<()>,
    ) -> io::Result<()> {
        none()
    }
    pub fn sha256_file(_: &Path) -> io::Result<String> {
        none()
    }
    pub fn signature(_: &Path) -> io::Result<Signature> {
        none()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn plain_http_is_refused() {
        assert!(get("http://example.com/", 10).is_err());
        assert!(get("file:///C:/Windows/win.ini", 10).is_err());
    }

    #[test]
    fn sha256_matches_a_known_value() {
        let dir = std::env::temp_dir().join(format!("fusionpc-net-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("abc.txt");
        std::fs::write(&file, b"abc").expect("write");
        assert_eq!(
            sha256_file(&file).expect("hash"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(signature(&file).expect("checks"), Signature::Unsigned);
        #[allow(clippy::disallowed_methods)]
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_signed_windows_file_gives_its_signers_name_and_full_subject() {
        let windows = crate::windows_folder().expect("windows folder");
        // The kernel carries its own signature (most of System32 is signed through catalogs).
        let kernel = windows.join(r"System32\ntoskrnl.exe");
        match signature(&kernel).expect("checks") {
            Signature::Valid { signer, subject } => {
                assert!(signer.contains("Microsoft"), "{signer}");
                assert!(subject.contains("CN="), "{subject}");
                assert!(subject.contains("O=Microsoft Corporation"), "{subject}");
            }
            other => panic!("{other:?}"),
        }
    }
}
