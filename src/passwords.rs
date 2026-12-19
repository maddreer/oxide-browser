//! Saved logins. Passwords are encrypted with Windows DPAPI (CryptProtectData), which ties them
//! to the current Windows user account: another user, or a copy of the file on another PC, can't
//! decrypt them. Only the encrypted form is ever written to disk.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::storage::now;

#[derive(Serialize, Deserialize, Clone)]
pub struct Login {
    /// "https://example.com" (scheme, host and port: passwords are only offered on the same origin).
    pub origin: String,
    pub username: String,
    /// The DPAPI-encrypted password, hex encoded.
    pub secret: String,
    pub created: u64,
    pub last_used: u64,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct VaultFile {
    logins: Vec<Login>,
    /// Origins where the user said "Never save".
    never: Vec<String>,
}

pub enum SaveResult {
    Saved,
    Updated,
    Unchanged,
}

pub struct Vault {
    path: PathBuf,
    file: VaultFile,
}

/// The origin of a URL, or None for anything that isn't an http(s) page.
pub fn origin_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return None;
    }
    Some(parsed.origin().ascii_serialization())
}

/// The host shown to the user ("example.com").
pub fn display_host(origin: &str) -> String {
    url::Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
        .unwrap_or_else(|| origin.to_string())
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

#[cfg(windows)]
mod dpapi {
    use windows::Win32::{
        Foundation::{LocalFree, HLOCAL},
        Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB},
    };

    /// Extra secret mixed into the encryption, so other programs using DPAPI for the same user
    /// can't decrypt these without knowing it.
    const ENTROPY: &[u8] = b"OxideBrowser/passwords/v1";
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        bytes
    }

    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(&input, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
            Some(take(out))
        }
    }

    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(&input, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
            Some(take(out))
        }
    }
}

// Other platforms are only used for development builds: no real protection there.
#[cfg(not(windows))]
mod dpapi {
    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        Some(data.iter().map(|b| b ^ 0x5a).collect())
    }
    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        protect(data)
    }
}

pub(crate) fn encrypt(password: &str) -> Option<String> {
    dpapi::protect(password.as_bytes()).map(|b| to_hex(&b))
}

pub(crate) fn decrypt(secret: &str) -> Option<String> {
    String::from_utf8(dpapi::unprotect(&from_hex(secret)?)?).ok()
}

impl Vault {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("passwords.json");
        let file = fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Self { path, file }
    }

    fn save(&self) {
        if let Ok(text) = serde_json::to_string_pretty(&self.file) {
            let tmp = self.path.with_extension("tmp");
            if fs::write(&tmp, text).is_ok() {
                let _ = fs::rename(&tmp, &self.path);
            }
        }
    }

    pub fn logins(&self) -> &[Login] {
        &self.file.logins
    }

    pub fn never_list(&self) -> &[String] {
        &self.file.never
    }

    pub fn is_never(&self, origin: &str) -> bool {
        self.file.never.iter().any(|o| o == origin)
    }

    pub fn set_never(&mut self, origin: &str, never: bool) {
        self.file.never.retain(|o| o != origin);
        if never {
            self.file.never.push(origin.to_string());
        }
        self.save();
    }

    /// Usernames saved for this origin, most recently used first.
    pub fn accounts_for(&self, origin: &str) -> Vec<String> {
        let mut list: Vec<&Login> = self.file.logins.iter().filter(|l| l.origin == origin).collect();
        list.sort_by(|a, b| b.last_used.cmp(&a.last_used));
        list.into_iter().map(|l| l.username.clone()).collect()
    }

    pub fn password(&mut self, origin: &str, username: &str) -> Option<String> {
        let login = self.file.logins.iter_mut().find(|l| l.origin == origin && l.username == username)?;
        login.last_used = now();
        let password = decrypt(&login.secret);
        self.save();
        password
    }

    /// What saving would do, without saving.
    pub fn check(&self, origin: &str, username: &str, password: &str) -> SaveResult {
        match self.file.logins.iter().find(|l| l.origin == origin && l.username == username) {
            None => SaveResult::Saved,
            Some(l) if decrypt(&l.secret).as_deref() == Some(password) => SaveResult::Unchanged,
            Some(_) => SaveResult::Updated,
        }
    }

    pub fn store(&mut self, origin: &str, username: &str, password: &str) -> SaveResult {
        let Some(secret) = encrypt(password) else { return SaveResult::Unchanged };
        let result = self.check(origin, username, password);
        match result {
            SaveResult::Unchanged => {}
            SaveResult::Updated => {
                if let Some(l) = self.file.logins.iter_mut().find(|l| l.origin == origin && l.username == username) {
                    l.secret = secret;
                    l.last_used = now();
                }
            }
            SaveResult::Saved => self.file.logins.push(Login {
                origin: origin.to_string(),
                username: username.to_string(),
                secret,
                created: now(),
                last_used: now(),
            }),
        }
        self.save();
        result
    }

    pub fn remove(&mut self, origin: &str, username: &str) {
        self.file.logins.retain(|l| !(l.origin == origin && l.username == username));
        self.save();
    }

    /// Imports a CSV exported from Chrome, Edge, Brave or Firefox. Returns (added, skipped).
    pub fn import_csv(&mut self, text: &str) -> (usize, usize) {
        let rows = parse_csv(text);
        let Some(header) = rows.first() else { return (0, 0) };
        let col = |names: &[&str]| header.iter().position(|h| names.contains(&h.trim().to_lowercase().as_str()));
        let (Some(url_col), Some(user_col), Some(pass_col)) =
            (col(&["url", "origin", "login_uri"]), col(&["username", "login_username"]), col(&["password", "login_password"]))
        else {
            return (0, rows.len().saturating_sub(1));
        };
        let (mut added, mut skipped) = (0, 0);
        for row in rows.iter().skip(1) {
            let get = |i: usize| row.get(i).map(|s| s.as_str()).unwrap_or("");
            match origin_of(get(url_col)) {
                Some(origin) if !get(pass_col).is_empty() => match self.store(&origin, get(user_col), get(pass_col)) {
                    SaveResult::Unchanged => skipped += 1,
                    _ => added += 1,
                },
                _ => skipped += 1,
            }
        }
        (added, skipped)
    }
}

/// Minimal CSV reader: commas, quoted fields with "" escapes, and newlines inside quotes.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => in_quotes = false,
                _ => field.push(c),
            }
        } else {
            match c {
                '"' => in_quotes = true,
                ',' => row.push(std::mem::take(&mut field)),
                '\r' => {}
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    if row.iter().any(|f| !f.is_empty()) {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                _ => field.push(c),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_roundtrip_and_csv() {
        let dir = std::env::temp_dir().join("oxide-vault-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut v = Vault::load(&dir);
        let o = origin_of("https://www.example.com/login?x=1").unwrap();
        assert_eq!(o, "https://www.example.com");
        assert!(matches!(v.store(&o, "mike", "hunter2"), SaveResult::Saved));
        assert!(matches!(v.store(&o, "mike", "hunter2"), SaveResult::Unchanged));
        assert!(matches!(v.store(&o, "mike", "new-pass"), SaveResult::Updated));
        // Only the encrypted form is on disk.
        let on_disk = fs::read_to_string(dir.join("passwords.json")).unwrap();
        assert!(!on_disk.contains("new-pass"));
        let mut v = Vault::load(&dir);
        assert_eq!(v.accounts_for(&o), vec!["mike".to_string()]);
        assert_eq!(v.password(&o, "mike").as_deref(), Some("new-pass"));
        assert!(v.accounts_for("https://evil.example").is_empty());

        let csv = "name,url,username,password,note\n\
                   github.com,https://github.com/session,mike,\"p,a\"\"ss\",\n\
                   bad,chrome://settings,x,y,\n";
        assert_eq!(v.import_csv(csv), (1, 1));
        assert_eq!(v.password("https://github.com", "mike").as_deref(), Some("p,a\"ss"));
        assert_eq!(origin_of("chrome://settings"), None);
        assert_eq!(display_host("https://www.github.com"), "github.com");
    }
}
