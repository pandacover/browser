//! Keys and sign-in tokens live in the system's credential store (Windows Credential Manager,
//! the macOS Keychain), never in the session file, and never reach a webview: the panel only
//! sees "key ending 4f2a".

/// The names secrets are kept under.
pub const ANTHROPIC_KEY: &str = "anthropic-key";
pub const OPENAI_KEY: &str = "openai-key";
/// Sign in with ChatGPT's tokens, as JSON (`oauth::Tokens`).
pub const CHATGPT: &str = "chatgpt";
/// The Google connector's OAuth client and tokens, as JSON (`google::Account`).
pub const GOOGLE: &str = "google";

const SERVICE: &str = "browser-agent";

/// "…4f2a", for showing which key is in use.
pub fn hint(secret: &str) -> String {
    let tail: String = secret.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    format!("…{tail}")
}

#[cfg(windows)]
mod imp {
    use windows::{
        Win32::Security::Credentials::{
            CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
        },
        core::{HSTRING, PWSTR},
    };

    /// Windows refuses an entry bigger than this (`CRED_MAX_CREDENTIAL_BLOB_SIZE`) with "The stub
    /// received bad data". Sign-in tokens are bigger, so a secret is kept in pieces: `name`,
    /// `name#1`, `name#2`, ... in order.
    const PIECE: usize = 2560;

    fn target(name: &str, piece: usize) -> HSTRING {
        match piece {
            0 => HSTRING::from(format!("{}:{name}", super::SERVICE)),
            n => HSTRING::from(format!("{}:{name}#{n}", super::SERVICE)),
        }
    }

    fn write(target: &HSTRING, bytes: &[u8]) -> Result<(), String> {
        let mut user: Vec<u16> = "browser".encode_utf16().chain([0]).collect();
        let mut blob = bytes.to_vec();
        let cred = CREDENTIALW {
            Flags: CRED_FLAGS(0),
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_ptr() as *mut u16),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: PWSTR(user.as_mut_ptr()),
            ..Default::default()
        };
        unsafe { CredWriteW(&cred, 0) }.map_err(|e| e.to_string())
    }

    fn read(target: &HSTRING) -> Option<Vec<u8>> {
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        unsafe {
            CredReadW(target, CRED_TYPE_GENERIC, None, &mut cred).ok()?;
            let c = &*cred;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec();
            CredFree(cred as *const _);
            Some(bytes)
        }
    }

    /// Removes pieces from `from` on, up to the first one that isn't there.
    fn delete_from(name: &str, from: usize) {
        for n in from.. {
            if unsafe { CredDeleteW(&target(name, n), CRED_TYPE_GENERIC, None) }.is_err() {
                break;
            }
        }
    }

    pub fn save(name: &str, secret: &str) -> Result<(), String> {
        let pieces: Vec<&[u8]> = secret.as_bytes().chunks(PIECE).collect();
        let pieces = if pieces.is_empty() { vec![&b""[..]] } else { pieces };
        for (n, piece) in pieces.iter().enumerate() {
            if let Err(e) = write(&target(name, n), piece) {
                // Half a secret is no secret: leave nothing rather than a broken one.
                delete_from(name, 0);
                return Err(e);
            }
        }
        // A longer secret saved before may have left pieces past the end.
        delete_from(name, pieces.len());
        Ok(())
    }

    pub fn load(name: &str) -> Option<String> {
        let mut bytes = read(&target(name, 0))?;
        for n in 1.. {
            match read(&target(name, n)) {
                Some(piece) => bytes.extend(piece),
                None => break,
            }
        }
        String::from_utf8(bytes).ok()
    }

    pub fn delete(name: &str) {
        delete_from(name, 0);
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    pub fn save(name: &str, secret: &str) -> Result<(), String> {
        set_generic_password(super::SERVICE, name, secret.as_bytes()).map_err(|e| e.to_string())
    }

    pub fn load(name: &str) -> Option<String> {
        get_generic_password(super::SERVICE, name).ok().and_then(|b| String::from_utf8(b).ok())
    }

    pub fn delete(name: &str) {
        let _ = delete_generic_password(super::SERVICE, name);
    }
}

pub use imp::{delete, load, save};

#[cfg(test)]
mod tests {
    #[test]
    fn hints_show_only_the_end() {
        assert_eq!(super::hint("sk-ant-abcdef4f2a"), "…4f2a");
        assert_eq!(super::hint("ab"), "…ab");
    }

    /// Writes to the real credential store under a throwaway name and removes it after, so it
    /// only runs when asked: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn long_secrets_round_trip() {
        const NAME: &str = "test-long-secret";
        // Bigger than one Windows entry, with a character split across pieces.
        let long: String = "é".repeat(1300) + &"x".repeat(4400);
        super::save(NAME, &long).unwrap();
        assert_eq!(super::load(NAME).as_deref(), Some(long.as_str()));
        // A shorter one after it leaves no stale pieces behind.
        super::save(NAME, "short").unwrap();
        assert_eq!(super::load(NAME).as_deref(), Some("short"));
        super::delete(NAME);
        assert_eq!(super::load(NAME), None);
    }
}
