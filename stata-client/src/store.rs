use std::path::Path;

pub const TOKEN_FILE: &str = "stata-token.bin";

const VERSION_LINE: &str = "stata-token/2";

const MAX_SEALED_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stored {
    Bound { site: String, token: String },
    Legacy(String),
}

pub(crate) fn normalize_site(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

pub fn save(site: &str, token: &str) -> Result<(), String> {
    save_to(Path::new(TOKEN_FILE), site, token)
}

pub fn delete() {
    delete_at(Path::new(TOKEN_FILE))
}

pub(crate) fn load_stored() -> Option<Stored> {
    load_stored_from(Path::new(TOKEN_FILE))
}

pub(crate) fn load_stored_from(path: &Path) -> Option<Stored> {
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() > MAX_SEALED_BYTES) {
        println!("[Stata] {} is over {MAX_SEALED_BYTES} bytes, pairing again", path.display());
        return None;
    }
    let sealed = match std::fs::read(path) {
        Ok(sealed) => sealed,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            println!("[Stata] {} unreadable ({e}), pairing again", path.display());
            return None;
        }
    };
    let plain = match dpapi::unseal(&sealed) {
        Ok(plain) => plain,
        Err(e) => {
            println!("[Stata] {} can't be decrypted ({e}), pairing again", path.display());
            return None;
        }
    };
    match parse_stored(&plain) {
        Ok(stored) => Some(stored),
        Err("empty") => {
            println!("[Stata] {} is empty, pairing again", path.display());
            None
        }
        Err(e) => {
            println!("[Stata] {} isn't a saved sign-in ({e}), pairing again", path.display());
            None
        }
    }
}

fn parse_stored(plain: &[u8]) -> Result<Stored, &'static str> {
    let text = std::str::from_utf8(plain).map_err(|_| "not text")?;
    if text.trim().is_empty() {
        return Err("empty");
    }
    let Some(rest) = text.strip_prefix(VERSION_LINE) else {
        return Ok(Stored::Legacy(text.trim().to_string()));
    };
    let Some(rest) = rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix("\n")) else {
        return Err("not a saved sign-in");
    };
    let Some((site, token)) = split_line(rest) else {
        return Err("not a saved sign-in");
    };
    let site = normalize_site(site);
    let token = token.trim();
    if site.is_empty() || token.is_empty() {
        return Err("not a saved sign-in");
    }
    Ok(Stored::Bound { site, token: token.to_string() })
}

fn split_line(text: &str) -> Option<(&str, &str)> {
    let (line, rest) = text.split_once('\n')?;
    let line = line.strip_suffix('\r').unwrap_or(line);
    Some((line, rest))
}

pub(crate) fn save_to(path: &Path, site: &str, token: &str) -> Result<(), String> {
    let site = normalize_site(site);
    let token = token.trim();
    if site.is_empty() || token.is_empty() {
        return Err("no site or token to save".into());
    }
    let plain = format!("{VERSION_LINE}\n{site}\n{token}");
    let sealed = dpapi::seal(plain.as_bytes())?;
    let partial = path.with_extension("partial");
    std::fs::write(&partial, sealed).map_err(|e| format!("{}: {e}", partial.display()))?;
    std::fs::rename(&partial, path).map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn delete_at(path: &Path) {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            println!("[Stata] {} not deleted: {e}", path.display())
        }
        _ => {}
    }
}

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    pub fn seal(plain: &[u8]) -> Result<Vec<u8>, String> {
        let input = blob(plain);
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        take(ok != 0, output, "CryptProtectData")
    }

    pub fn unseal(sealed: &[u8]) -> Result<Vec<u8>, String> {
        let input = blob(sealed);
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        take(ok != 0, output, "CryptUnprotectData")
    }

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr().cast_mut(),
        }
    }

    fn take(ok: bool, output: CRYPT_INTEGER_BLOB, what: &str) -> Result<Vec<u8>, String> {
        if !ok {
            return Err(format!("{what} failed: {}", std::io::Error::last_os_error()));
        }
        let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
        unsafe { LocalFree(output.pbData.cast()) };
        Ok(bytes)
    }
}

#[cfg(not(windows))]
mod dpapi {
    pub fn seal(_plain: &[u8]) -> Result<Vec<u8>, String> {
        Err("no token store off Windows".into())
    }

    pub fn unseal(_sealed: &[u8]) -> Result<Vec<u8>, String> {
        Err("no token store off Windows".into())
    }
}
