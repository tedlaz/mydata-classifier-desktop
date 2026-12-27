//! Κλειδιά myDATA στη βάση, όπως το auth.py του mydata-classifier: τυχαίο DEK (Fernet) κρυπτογραφεί τις τιμές
//! («enc:…») και είναι το ίδιο τυλιγμένο με κλειδί από τον κωδικό (scrypt). Ξεκλείδωτο ζει μόνο στη μνήμη.

use base64::{Engine, engine::general_purpose::URL_SAFE};
use fernet::Fernet;

const PREFIX: &str = "enc:";

/// Οι ρυθμίσεις auth_user / auth_salt / auth_dek της βάσης.
pub struct Record {
    pub user: String,
    pub salt: String,
    pub dek: String,
}

/// Το δεύτερο είναι το ίδιο το κλειδί (DEK), για το «Να με θυμάσαι».
pub struct Vault(Fernet, String);

/// Θέση στη Διαχείριση διαπιστευτηρίων (Windows), στο Keychain (macOS) ή στο Secret Service (Linux). Με το salt: άλλη βάση ή νέος κωδικός στο mydata-classifier
/// δεν βρίσκουν την παλιά εγγραφή και ξαναζητιέται ο κωδικός.
fn entry(rec: &Record) -> Result<keyring::Entry, String> {
    keyring::Entry::new("myDATA Desktop", &rec.salt).map_err(|e| format!("Αποθήκη κωδικών του συστήματος: {e}"))
}

fn kek(password: &str, salt: &[u8]) -> Result<Fernet, String> {
    let params = scrypt::Params::new(15, 8, 1, 32).map_err(|e| e.to_string())?;
    let mut key = [0u8; 32];
    scrypt::scrypt(password.as_bytes(), salt, &params, &mut key).map_err(|e| e.to_string())?;
    Fernet::new(&URL_SAFE.encode(key)).ok_or_else(|| "scrypt".to_string())
}

impl Vault {
    pub fn unlock(rec: &Record, user: &str, password: &str) -> Result<Vault, String> {
        let wrong = || "Λάθος όνομα χρήστη ή κωδικός.".to_string();
        let salt: Option<Vec<u8>> =
            (0..rec.salt.len()).step_by(2).map(|i| rec.salt.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
        let dek = kek(password, &salt.ok_or_else(wrong)?)?.decrypt(&rec.dek).map_err(|_| wrong())?;
        if user != rec.user {
            return Err(wrong());
        }
        String::from_utf8(dek).ok().and_then(Vault::from_key).ok_or_else(wrong)
    }

    fn from_key(key: String) -> Option<Vault> {
        Fernet::new(&key).map(|f| Vault(f, key))
    }

    /// Φυλάει το κλειδί για τον χρήστη του υπολογιστή. Ο κωδικός δεν αποθηκεύεται πουθενά.
    pub fn remember(&self, rec: &Record) -> Result<(), String> {
        entry(rec)?.set_password(&self.1).map_err(|e| format!("Ο κωδικός δεν αποθηκεύτηκε: {e}"))
    }

    pub fn recall(rec: &Record) -> Option<Vault> {
        entry(rec).ok()?.get_password().ok().and_then(Vault::from_key)
    }

    pub fn create(user: &str, password: &str) -> Result<(Vault, Record), String> {
        let vault = Vault::from_key(Fernet::generate_key()).ok_or("Fernet")?;
        let rec = vault.wrap(user, password)?;
        Ok((vault, rec))
    }

    /// Νέο όνομα ή κωδικός για το ίδιο κλειδί: όσα είναι κρυπτογραφημένα μένουν όπως είναι.
    pub fn wrap(&self, user: &str, password: &str) -> Result<Record, String> {
        let mut salt = [0u8; 16];
        getrandom::fill(&mut salt).map_err(|e| e.to_string())?;
        Ok(Record {
            user: user.into(),
            salt: salt.iter().map(|b| format!("{b:02x}")).collect(),
            dek: kek(password, &salt)?.encrypt(self.1.as_bytes()),
        })
    }

    pub fn enc(&self, value: &str) -> String {
        if value.is_empty() || value.starts_with(PREFIX) { value.into() } else { format!("{PREFIX}{}", self.0.encrypt(value.as_bytes())) }
    }

    pub fn dec(&self, value: &str) -> Result<String, String> {
        let Some(token) = value.strip_prefix(PREFIX) else { return Ok(value.into()) };
        let plain = self.0.decrypt(token).map_err(|_| "Το κλειδί δεν αποκρυπτογραφείται με αυτόν τον χρήστη.")?;
        String::from_utf8(plain).map_err(|e| e.to_string())
    }
}

pub fn forget(rec: &Record) -> Result<(), String> {
    match entry(rec)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("Ο κωδικός δεν διαγράφηκε: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Γράφει και σβήνει μία εγγραφή με δικό της τυχαίο salt. Μόνο Windows: αλλού η αποθήκη μπορεί να ζητήσει άδεια ή να λείπει.
    #[test]
    #[cfg_attr(not(windows), ignore)]
    fn remembers_until_forgotten() {
        let (vault, rec) = Vault::create("δοκιμή", "demo-pass-1").unwrap();
        let secret = vault.enc("κλειδί");
        assert!(Vault::recall(&rec).is_none());
        vault.remember(&rec).unwrap();
        let again = Vault::recall(&rec).map(|v| v.dec(&secret));
        let other = Vault::recall(&Record { user: rec.user.clone(), salt: "00".repeat(16), dek: rec.dek.clone() }).is_some();
        forget(&rec).unwrap();
        assert_eq!((again, other), (Some(Ok("κλειδί".into())), false));
        assert!(Vault::recall(&rec).is_none() && forget(&rec).is_ok());
    }
}
