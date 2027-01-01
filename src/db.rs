//! Η βάση του mydata-classifier (ίδιο αρχείο, ίδιο σχήμα). Μεταφορά των κανόνων του db.py: η ανάκτηση δεν χαμηλώνει
//! κατάσταση, δεν αγγίζει τοπικούς χαρακτηρισμούς, και ό,τι φεύγει από τα βιβλία περνά στον κουβά (mydata_archive).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{Local, NaiveDate, Utc};
use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};
use serde_json::Value;

use crate::auth::{Record as AuthRecord, Vault};
use crate::codec::{self, Codec};
use crate::ledger;
use crate::mydata::{self, Doc, Fetched, Kind, Record, Span};
use crate::reports::{self, ReportDoc};
use crate::retrieve::Job;
use crate::vat::{self, Place};

pub type Result<T> = std::result::Result<T, String>;

pub fn sql(e: rusqlite::Error) -> String {
    format!("Βάση δεδομένων: {e}")
}

#[derive(Clone, Debug, Default)]
pub struct Company {
    pub id: i64,
    pub name: String,
    pub vat: String,
    /// Όπως είναι στη βάση («enc:…»): αποκρυπτογραφούνται μόνο τη στιγμή που χρειάζονται.
    pub user_id: String,
    pub key: String,
    pub prod: bool,
    /// Τριμηνιαίες δηλώσεις ΦΠΑ (αλλιώς μηνιαίες).
    pub quarterly: bool,
    /// Ειδικοί κωδικοί του Μητρώου ΑΑΔΕ (όνομα, κωδικός), όπως είναι στη βάση.
    pub registry: (String, String),
}

#[derive(Clone, Debug)]
pub struct BookRow {
    pub mark: String,
    pub date: NaiveDate,
    pub invoice_type: String,
    pub series: String,
    pub aa: String,
    pub vat_no: String,
    pub party: String,
    pub net: f64,
    pub vat: f64,
    pub gross: f64,
    pub status: String,
    /// Τρόπος πληρωμής, όπως φαίνεται· κενό όσο η στήλη του είναι κρυμμένη.
    pub payment: String,
    /// Αξία και ΦΠΑ που συμμετέχουν σε ένα κελί της Συμφωνίας Φ2.
    pub part: (f64, f64),
}

pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MYDATA_DATA_DIR") {
        return dir.into(); // ίδια μεταβλητή με το mydata-classifier
    }
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = || env("HOME").unwrap_or_default();
    let base = if cfg!(windows) {
        env("LOCALAPPDATA").unwrap_or_default()
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support")
    } else {
        env("XDG_DATA_HOME").unwrap_or_else(|| home().join(".local/share"))
    };
    base.join("myDATA Desktop")
}

/// Η κατάληξη των βάσεων της εφαρμογής: με αυτή ανοίγουν με διπλό κλικ. Και οι .db του mydata-classifier ανοίγουν κανονικά.
pub const EXTENSION: &str = "my";

/// Η βάση που φτιάχνεται μόνη της στην πρώτη εκκίνηση. Στον φάκελο του MYDATA_DATA_DIR, που είναι κοινός με το
/// mydata-classifier, μένει το δικό του όνομα· το ίδιο όσο η παλιά mydata.db δεν έχει μετονομαστεί.
pub fn default_path() -> PathBuf {
    let old = data_dir().join("mydata.db");
    let new = old.with_extension(EXTENSION);
    if std::env::var_os("MYDATA_DATA_DIR").is_some() || (old.is_file() && !new.is_file()) { old } else { new }
}

/// Η προεπιλεγμένη mydata.db των παλιών εκδόσεων γίνεται mydata.my. Αν δεν γίνεται τώρα, ανοίγει όπως είναι.
pub fn rename_default() {
    let path = default_path();
    if std::env::var_os("MYDATA_DATA_DIR").is_none() && path.extension().is_some_and(|e| e == "db") {
        rename(&path);
    }
}

fn rename(old: &Path) -> bool {
    let new = old.with_extension(EXTENSION);
    // Έξοδος από το WAL: το -wal ενσωματώνεται, και αποτυγχάνει αν έχει τη βάση ανοιχτή άλλο παράθυρο.
    let alone = Connection::open_with_flags(old, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .and_then(|c| c.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get::<_, String>(0)))
        .is_ok_and(|mode| mode == "delete");
    alone && !new.exists() && std::fs::rename(old, new).is_ok()
}

/// Στήλες που διαβάζουμε ή γράφουμε. Παλαιότερη βάση χωρίς αυτές την αναβαθμίζει μόνο το mydata-classifier.
fn check_schema(conn: &Connection) -> Result<()> {
    for q in [
        "SELECT id, company_name, aade_user_id, aade_subscription_key, aade_vat_number, mydata_env, vat_period, entity_type, birth_year, \
         gsis_username, gsis_password FROM companies",
        "SELECT id, company_id, kind, mark, issue_date, counterparty_vat, invoice_type, series, aa, total_net, total_vat, total_gross, \
         is_self_issued, status, classification_mark, lines_json, cls_json, updated_at, total_withheld, total_other_taxes, \
         total_stamp_duty, total_fees, total_deductions, taxes_json, raw_xml, cls_xml, uid, local_action, vat_cash, late_since FROM documents",
        "SELECT company_id, kind, mark, invoice_mark, endpoint, issue_date, invoice_type, issuer_vat, counterpart_vat, event_date, \
         amount, xml, uid, first_seen, last_seen FROM mydata_archive",
        "SELECT vat, name FROM suppliers",
        "SELECT key, value FROM settings",
        "SELECT user_id, subscription_key FROM accountant",
        "SELECT dict FROM zdicts",
    ] {
        conn.prepare(q).map_err(|e| {
            format!("Η βάση δεν είναι του mydata-classifier ή είναι παλιάς έκδοσης· άνοιξέ την πρώτα μία φορά με την τρέχουσα έκδοσή του ({e}).")
        })?;
    }
    Ok(())
}

/// Υπάρχον αρχείο, όπου κι αν βρίσκεται, επιτόπου. Δεν φτιάχνει αρχείο αν λείπει (π.χ. αποσυνδεδεμένος δίσκος).
pub fn open(path: &Path) -> Result<Connection> {
    if !path.is_file() {
        return Err(format!("Δεν βρέθηκε το αρχείο {}.", path.display()));
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(sql)?;
    init(&conn)?;
    Ok(conn)
}

fn blank(path: &Path) -> bool {
    std::fs::metadata(path).map_or(true, |m| m.len() == 0)
}

/// Νέα άδεια βάση. Αρχείο με περιεχόμενο δεν αντικαθίσταται ποτέ.
pub fn create(path: &Path) -> Result<Connection> {
    if !blank(path) {
        return Err("Το αρχείο υπάρχει ήδη και δεν αντικαταστάθηκε. Δώσε άλλο όνομα ή πάτησε «Άνοιγμα βάσης…».".into());
    }
    let conn = Connection::open(path).map_err(sql)?;
    fill(&conn)?;
    Ok(conn)
}

fn fill(conn: &Connection) -> Result<()> {
    conn.execute_batch(&format!("BEGIN;\n{}\nCOMMIT;", include_str!("schema.sql"))).map_err(sql)?;
    init(conn)
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b))
}

/// Το αρχείο της σύνδεσης· κενό αν δεν έχει ανοίξει βάση.
pub fn path(conn: &Connection) -> PathBuf {
    conn.path().unwrap_or_default().into()
}

/// Μόνο η προεπιλεγμένη βάση είναι σίγουρα δική μας. Κάθε άλλη μπορεί να την έχει ανοιχτή το mydata-classifier, που
/// κρατά τα λεξικά συμπίεσης στη μνήμη του: εκεί δεν σβήνουμε λεξικό.
fn own(conn: &Connection) -> bool {
    let path = path(conn);
    std::env::var_os("MYDATA_DATA_DIR").is_none() && (path.as_os_str().is_empty() || same_file(&path, &default_path()))
}

/// Νέο λεξικό μπαίνει όπου δεν μπορεί να είναι ανοιχτό το mydata-classifier: εκείνο ανοίγει μόνο αρχείο με όνομα
/// mydata.db και δεν θα διάβαζε όσα γράφονταν με λεξικό που δεν ξέρει.
fn may_train(conn: &Connection) -> bool {
    let named = |p: PathBuf| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("mydata.db"));
    let file = path(conn);
    own(conn) || !(named(file.canonicalize().unwrap_or_default()) || named(file))
}

fn init(conn: &Connection) -> Result<()> {
    conn.busy_timeout(std::time::Duration::from_secs(10)).map_err(sql)?;
    check_schema(conn)?;
    conn.execute_batch("PRAGMA foreign_keys = ON;").map_err(sql)?;
    if own(conn) {
        // Τα άλλα αρχεία μένουν όπως είναι: το WAL δεν δουλεύει σε δίσκους δικτύου.
        conn.execute_batch("PRAGMA journal_mode = WAL;").map_err(sql)?;
    }
    load_codec(conn)
}

/// Οι z()/unz() της σύνδεσης, με τα λεξικά που έχει τώρα η βάση.
fn load_codec(conn: &Connection) -> Result<()> {
    let dicts = conn.prepare("SELECT dict FROM zdicts ORDER BY rowid").and_then(|mut s| s.query_map([], |r| r.get(0))?.collect()).map_err(sql)?;
    // z()/unz() όπως στο db.py.
    let codec = Arc::new(Codec::new(dicts).map_err(|e| e.to_string())?);
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    let fail = |e: std::io::Error| rusqlite::Error::UserFunctionError(Box::new(e));
    let c = codec.clone();
    conn.create_scalar_function("z", 1, flags, move |ctx| c.pack(&ctx.get::<String>(0)?).map_err(fail)).map_err(sql)?;
    conn.create_scalar_function("unz", 1, flags, move |ctx| match ctx.get_raw(0) {
        ValueRef::Blob(b) => codec.unpack(b).map(Some).map_err(fail),
        ValueRef::Text(t) => Ok(Some(String::from_utf8_lossy(t).into_owned())),
        _ => Ok(None),
    })
    .map_err(sql)
}

const XML_COLUMNS: [(&str, &str); 3] = [("documents", "raw_xml"), ("documents", "cls_xml"), ("mydata_archive", "xml")];

/// Άνοιγμα από τον χρήστη ή στην εκκίνηση: η προεπιλεγμένη βάση φτιάχνεται αν λείπει, και συμπιέζεται όπως στο init_db του web.
/// Αν η συμπίεση δεν γίνεται τώρα (μόνο για ανάγνωση, κλειδωμένη, γεμάτος δίσκος), η βάση ανοίγει όπως είναι.
pub fn open_squeezed(path: &Path) -> Result<Connection> {
    let conn = if path == default_path() && blank(path) {
        std::fs::create_dir_all(data_dir()).map_err(|e| format!("{}: {e}", data_dir().display()))?;
        create(path)?
    } else {
        open(path)?
    };
    if may_train(&conn) && squeeze(&conn, true, false).is_ok_and(|changed| changed > 0) {
        let _ = vacuum(&conn); // αλλιώς το αρχείο δεν μικραίνει
    }
    Ok(conn)
}

/// Μεταφορά του _zstd_migrate: XML που είναι ακόμα κείμενο → BLOB· με ≥1000 XML χωρίς λεξικό, εκπαίδευση από δείγμα
/// 2000· και ό,τι είναι ακόμα zlib → zstd. Τα λεξικά μόνο προστίθενται, τα παλιά BLOB τα χρειάζονται.
/// Με `all` ξαναγράφονται και όσα είναι ήδη zstd (του web είναι σε χαμηλότερο επίπεδο). Επιστρέφει πόσα γράφτηκαν.
fn squeeze(conn: &Connection, train: bool, all: bool) -> Result<usize> {
    let done = conn.unchecked_transaction().map_err(sql).and_then(|tx| {
        let changed = squeeze_in(&tx, train, all)?;
        tx.commit().map_err(sql)?;
        Ok(changed)
    });
    if done.is_err() {
        load_codec(conn)?; // το λεξικό δεν γράφτηκε: όχι BLOB που το χρειάζονται
    }
    done
}

fn squeeze_in(tx: &Connection, train: bool, all: bool) -> Result<usize> {
    let mut changed = 0;
    for (t, c) in XML_COLUMNS {
        changed += tx.execute(&format!("UPDATE {t} SET {c} = z({c}) WHERE typeof({c}) = 'text' AND {c} <> ''"), []).map_err(sql)?;
    }
    let trained = tx.query_row("SELECT COUNT(*) FROM zdicts", [], |r| r.get::<_, i64>(0)).map_err(sql)? > 0;
    let mut ready = trained;
    if !trained && train {
        let blobs = XML_COLUMNS.map(|(t, c)| format!("SELECT {c} AS x FROM {t} WHERE typeof({c}) = 'blob'")).join(" UNION ALL ");
        let sample: Vec<String> = tx
            .prepare(&format!("SELECT unz(x) FROM ({blobs}) ORDER BY random() LIMIT 2000"))
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
            .map_err(sql)?;
        if sample.len() >= 1000 {
            let dict = codec::train(&sample).map_err(|e| format!("Το λεξικό συμπίεσης δεν φτιάχτηκε: {e}"))?;
            let id = zstd::zstd_safe::get_dict_id_from_dict(&dict).ok_or("Άκυρο λεξικό zstd.")?.get();
            tx.execute("INSERT INTO zdicts (id, dict) VALUES (?, ?)", params![id, dict]).map_err(sql)?;
            load_codec(tx)?;
            ready = true;
        }
    }
    if ready {
        let old = |c: &str| if all { String::new() } else { format!(" AND substr({c}, 1, 4) <> x'28b52ffd'") };
        for (t, c) in XML_COLUMNS {
            let q = format!("UPDATE {t} SET {c} = z(unz({c})) WHERE typeof({c}) = 'blob'{}", old(c));
            changed += tx.execute(&q, []).map_err(sql)?;
        }
    }
    Ok(changed)
}

/// «Συμπίεση βάσης»: όλα τα XML ξανά, και VACUUM όπως στο web. Μέγεθος πριν και μετά.
pub fn compress(conn: &Connection) -> Result<(u64, u64)> {
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").map_err(sql)?;
    let before = std::fs::metadata(path(conn)).map_or(0, |m| m.len());
    squeeze(conn, may_train(conn), true)?;
    Ok((before, vacuum(conn)?.1))
}

/// Η SQLite δεν μικραίνει το αρχείο μόνη της. Μέγεθος πριν και μετά.
fn vacuum(conn: &Connection) -> Result<(u64, u64)> {
    let size = || std::fs::metadata(path(conn)).map(|m| m.len()).unwrap_or(0);
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").map_err(sql)?;
    let before = size();
    conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);").map_err(sql)?;
    Ok((before, size()))
}

fn setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    conn.query_row("SELECT value FROM settings WHERE key = ?", [key], |r| r.get(0)).optional().map(Option::flatten).map_err(sql)
}

fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute("INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [key, value])
        .map(|_| ())
        .map_err(sql)
}

pub fn active_company(conn: &Connection) -> Result<i64> {
    Ok(setting(conn, "active_company_id")?.and_then(|v| v.parse().ok()).unwrap_or(0))
}

pub fn auth_record(conn: &Connection) -> Result<Option<AuthRecord>> {
    let (user, salt, dek) = (setting(conn, "auth_user")?, setting(conn, "auth_salt")?, setting(conn, "auth_dek")?);
    Ok(match (user, salt, dek) {
        (Some(user), Some(salt), Some(dek)) => Some(AuthRecord { user, salt, dek }),
        _ => None,
    })
}

fn save_auth(conn: &Connection, rec: &AuthRecord) -> Result<()> {
    [("auth_user", &rec.user), ("auth_salt", &rec.salt), ("auth_dek", &rec.dek)].iter().try_for_each(|(key, value)| set_setting(conn, key, value))
}

/// Αλλαγή ονόματος ή κωδικού, με έλεγχο του τρέχοντος. Επιστρέφει το ξεκλείδωτο κλειδί, την παλιά εγγραφή και τη νέα.
pub fn change_auth(conn: &mut Connection, old: &str, user: &str, new: &str) -> Result<(Vault, AuthRecord, AuthRecord)> {
    // Η εγγραφή διαβάζεται και γράφεται μαζί: το mydata-classifier μπορεί να έχει ανοιχτή την ίδια βάση.
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(sql)?;
    let before = auth_record(&tx)?.ok_or("Η βάση δεν έχει χρήστη.")?;
    let vault = Vault::unlock(&before, &before.user, old).map_err(|_| "Λάθος τρέχων κωδικός.")?;
    let after = vault.wrap(user, new)?;
    save_auth(&tx, &after)?;
    tx.commit().map_err(sql)?;
    Ok((vault, before, after))
}

/// Πρώτος χρήστης της βάσης: αποθήκευση και κρυπτογράφηση όσων κλειδιών είναι ακόμα σε απλό κείμενο.
pub fn create_auth(conn: &mut Connection, user: &str, password: &str) -> Result<Vault> {
    let (vault, rec) = Vault::create(user, password)?;
    let tx = conn.transaction().map_err(sql)?;
    save_auth(&tx, &rec)?;
    for (table, column) in [
        ("companies", "aade_user_id"),
        ("companies", "aade_subscription_key"),
        ("companies", "gsis_username"),
        ("companies", "gsis_password"),
        ("accountant", "user_id"),
        ("accountant", "subscription_key"),
    ] {
        let plain: Vec<(i64, String)> = tx
            .prepare(&format!("SELECT id, {column} FROM {table} WHERE {column} <> '' AND {column} NOT LIKE 'enc:%'"))
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .map_err(sql)?;
        for (id, value) in plain {
            tx.execute(&format!("UPDATE {table} SET {column} = ? WHERE id = ?"), params![vault.enc(&value), id]).map_err(sql)?;
        }
    }
    tx.commit().map_err(sql)?;
    // Οι παλιές τιμές να μη μένουν σε ελεύθερες σελίδες ή στο WAL.
    conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);").map_err(sql)?;
    Ok(vault)
}

pub fn companies(conn: &Connection) -> Result<Vec<Company>> {
    conn.prepare(
        "SELECT id, company_name, COALESCE(aade_vat_number, ''), COALESCE(aade_user_id, ''), COALESCE(aade_subscription_key, ''), \
         COALESCE(mydata_env, 'prod') = 'prod', COALESCE(vat_period, 'm') = 'q', \
         COALESCE(gsis_username, ''), COALESCE(gsis_password, '') FROM companies ORDER BY company_name, id",
    )
    .and_then(|mut s| {
        s.query_map([], |r| Ok(Company { id: r.get(0)?, name: r.get(1)?, vat: r.get(2)?, user_id: r.get(3)?, key: r.get(4)?, prod: r.get(5)?, quarterly: r.get(6)?, registry: (r.get(7)?, r.get(8)?) }))?.collect()
    })
    .map_err(sql)
}

/// Ειδικοί κωδικοί του Μητρώου ΑΑΔΕ, ήδη κρυπτογραφημένοι.
pub fn save_registry(conn: &Connection, company: i64, (user, password): &(String, String)) -> Result<()> {
    conn.execute("UPDATE companies SET gsis_username = ?, gsis_password = ? WHERE id = ?", params![user, password, company]).map(|_| ()).map_err(sql)
}

/// Νέα (id 0) ή υπάρχουσα εταιρεία· επιστρέφει το id. Άδειες, λογιστής κ.λπ. μένουν όπως τα έχει το mydata-classifier.
pub fn save_company(conn: &Connection, c: &Company) -> Result<i64> {
    let env = if c.prod { "prod" } else { "dev" };
    let period = if c.quarterly { "q" } else { "m" };
    if c.id == 0 {
        conn.execute(
            "INSERT INTO companies (company_name, aade_vat_number, aade_user_id, aade_subscription_key, mydata_env, vat_period) VALUES (?, ?, ?, ?, ?, ?)",
            params![c.name, c.vat, c.user_id, c.key, env, period],
        )
        .map_err(sql)?;
        return Ok(conn.last_insert_rowid());
    }
    conn.execute(
        "UPDATE companies SET company_name = ?, aade_vat_number = ?, aade_user_id = ?, aade_subscription_key = ?, mydata_env = ?, vat_period = ? WHERE id = ?",
        params![c.name, c.vat, c.user_id, c.key, env, period, c.id],
    )
    .map_err(sql)?;
    Ok(c.id)
}

fn archive(tx: &Transaction, company: i64, r: &Record, now: &str) -> rusqlite::Result<()> {
    tx.prepare_cached(
        "INSERT INTO mydata_archive (company_id, kind, mark, invoice_mark, endpoint, issue_date, invoice_type, issuer_vat, \
         counterpart_vat, event_date, amount, xml, uid, first_seen, last_seen) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, z(?12), ?13, ?14, ?14) \
         ON CONFLICT (company_id, kind, mark) DO UPDATE SET invoice_mark = excluded.invoice_mark, \
         endpoint = COALESCE(excluded.endpoint, endpoint), uid = COALESCE(excluded.uid, uid), issue_date = excluded.issue_date, \
         invoice_type = excluded.invoice_type, issuer_vat = excluded.issuer_vat, counterpart_vat = excluded.counterpart_vat, \
         event_date = excluded.event_date, amount = excluded.amount, xml = excluded.xml, last_seen = excluded.last_seen",
    )?
    .execute(params![
        company, r.kind, r.mark, r.invoice_mark, r.endpoint, r.issue_date, r.invoice_type, r.issuer_vat, r.counterpart_vat,
        r.event_date, r.amount, r.xml, r.uid, now
    ])
    .map(|_| ())
}

/// Διαγραφή από τα βιβλία, αφού το παραστατικό και ο ενεργός χαρακτηρισμός του περάσουν στον κουβά.
fn retire(tx: &Transaction, company: i64, id: i64, now: &str) -> Result<()> {
    let (raw, cls): (Option<String>, Option<String>) = tx
        .query_row("SELECT unz(raw_xml), unz(cls_xml) FROM documents WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(sql)?;
    for xml in [raw, cls].into_iter().flatten().filter(|x| !x.is_empty()) {
        for r in mydata::records(&xml, None)? {
            archive(tx, company, &r, now).map_err(sql)?;
        }
    }
    tx.execute("DELETE FROM documents WHERE id = ?", [id]).map(|_| ()).map_err(sql)
}

/// JSON όπως το json.dumps της Python («, » και «: »): το mydata-classifier ψάχνει μέσα του με LIKE.
fn py_json(v: &Value) -> String {
    match v {
        Value::Array(a) => format!("[{}]", a.iter().map(py_json).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!("{{{}}}", o.iter().map(|(k, v)| format!("{}: {}", Value::from(k.as_str()), py_json(v))).collect::<Vec<_>>().join(", ")),
        v => v.to_string(),
    }
}

fn json_list(items: &[Value]) -> String {
    py_json(&Value::from(items.to_vec()))
}

fn rank(status: &str) -> u8 {
    match status {
        "classified" => 1,
        "sent" => 2,
        "confirmed" => 3,
        _ => 0,
    }
}

/// Μεταφορά του db.upsert_document.
fn upsert(tx: &Transaction, company: i64, kind: Kind, d: &Doc, now: &str) -> Result<()> {
    let mut incoming = match (d.classified, kind) {
        (false, _) => "unclassified",
        (true, Kind::Income) => "classified",
        (true, Kind::Expense) => "confirmed",
    };
    let party = if kind == Kind::Income { &d.counterpart.0 } else { &d.issuer.0 };
    let mut cls = json_list(&d.cls);
    let find = |q: &str, key: &str| {
        tx.query_row(q, params![company, key, d.mark], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?))
        })
        .optional()
        .map_err(sql)
    };
    // Ίδιο UID με άλλο MARK (ξαναδιαβίβαση): μετρά μόνο το νεότερο.
    if let Some(uid) = &d.uid
        && let Some((id, mark, status, old_cls)) = find("SELECT id, mark, status, cls_json FROM documents WHERE company_id = ?1 AND uid = ?2 AND mark <> ?3", uid)?
    {
        let no = |m: &str| m.parse::<u64>().unwrap_or(0);
        if no(&mark) > no(&d.mark) {
            return Ok(());
        }
        if status == "classified" && incoming == "unclassified" {
            incoming = "classified"; // τοπικός χαρακτηρισμός δεν χάνεται
            cls = old_cls.unwrap_or_else(|| "[]".into());
        }
        retire(tx, company, id, now)?;
        ledger::remark(tx, company, &mark, &d.mark)?;
    }
    let existing = find("SELECT id, mark, status, cls_json FROM documents WHERE company_id = ?1 AND mark = ?2 AND ?3 = mark", &d.mark)?;
    let lines = json_list(&d.lines);
    let id = match existing {
        None => {
            tx.prepare_cached(
                "INSERT INTO documents (company_id, kind, mark, issue_date, counterparty_vat, invoice_type, series, aa, total_net, total_vat, \
                 total_gross, is_self_issued, status, lines_json, cls_json, classification_mark, updated_at, uid) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .and_then(|mut s| {
                s.execute(params![
                    company, kind.key(), d.mark, d.date, party, d.invoice_type, d.series, d.aa, d.net, d.vat, d.gross, d.self_issued(), incoming,
                    lines, cls, d.cls_mark, now, d.uid
                ])
            })
            .map_err(sql)?;
            tx.last_insert_rowid()
        }
        Some((id, _, status, old_cls)) => {
            let keep = rank(&status) >= rank(incoming);
            // Χαρακτηρισμός από το myDATA μόνο αν ανεβάζει την κατάσταση, αν ο τοπικός είναι κενός, ή confirmed → confirmed.
            let fill = keep && matches!(old_cls.as_deref(), None | Some("" | "[]")) && cls != "[]";
            let refresh = status == "confirmed" && incoming == "confirmed" && cls != "[]";
            let set_cls = !keep || fill || refresh;
            let set_mark = !d.cls_mark.is_empty() || refresh;
            tx.prepare_cached(
                "UPDATE documents SET kind = ?1, issue_date = ?2, counterparty_vat = ?3, invoice_type = ?4, series = ?5, aa = ?6, total_net = ?7, \
                 total_vat = ?8, total_gross = ?9, is_self_issued = ?10, status = ?11, lines_json = ?12, updated_at = ?13, uid = COALESCE(?14, uid), \
                 cls_json = CASE WHEN ?15 THEN ?16 ELSE cls_json END, classification_mark = CASE WHEN ?17 THEN ?18 ELSE classification_mark END \
                 WHERE id = ?19",
            )
            .and_then(|mut s| {
                s.execute(params![
                    kind.key(), d.date, party, d.invoice_type, d.series, d.aa, d.net, d.vat, d.gross, d.self_issued(),
                    if keep { status.as_str() } else { incoming }, lines, now, d.uid, set_cls, cls, set_mark, d.cls_mark, id
                ])
            })
            .map_err(sql)?;
            id
        }
    };
    let e = &d.extra;
    tx.prepare_cached(
        "UPDATE documents SET raw_xml = z(?), total_withheld = ?, total_other_taxes = ?, total_stamp_duty = ?, total_fees = ?, \
         total_deductions = ?, taxes_json = ? WHERE id = ?",
    )
    .and_then(|mut s| s.execute(params![d.xml, e[0], e[1], e[2], e[3], e[4], json_list(&d.taxes), id]))
    .map(|_| ())
    .map_err(sql)
}

/// Εγγραφές που ζητήθηκαν μεμονωμένα (ένα MARK): μόνο στον κουβά, το βιβλίο δεν αλλάζει.
pub fn keep(conn: &mut Connection, company: i64, records: &[Record]) -> Result<()> {
    let tx = conn.transaction().map_err(sql)?;
    archive_sync(&tx, company, records, &Utc::now().format("%Y-%m-%dT%H:%M:%S+00:00").to_string())?;
    tx.commit().map_err(sql)
}

/// Μεταφορά του db.archive_sync: myDATA = documents + κουβάς, κάθε εγγραφή ακριβώς μία φορά.
fn archive_sync(tx: &Transaction, company: i64, records: &[Record], now: &str) -> Result<()> {
    for r in records {
        archive(tx, company, r, now).map_err(sql)?;
    }
    let stale: Vec<(i64, String)> = tx
        .prepare(
            "SELECT id, unz(cls_xml) FROM documents WHERE company_id = ? AND COALESCE(cls_xml, '') <> '' AND (COALESCE(classification_mark, '') = '' \
             OR instr(unz(cls_xml), 'classificationMark>' || classification_mark || '<') = 0)",
        )
        .and_then(|mut s| s.query_map([company], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(sql)?;
    for (id, xml) in stale {
        for r in mydata::records(&xml, None)? {
            archive(tx, company, &r, now).map_err(sql)?;
        }
        tx.execute("UPDATE documents SET cls_xml = NULL WHERE id = ?", [id]).map_err(sql)?;
    }
    let active = "FROM mydata_archive a WHERE a.company_id = documents.company_id AND a.kind IN ('expenses_cls', 'income_cls') \
                  AND a.invoice_mark = documents.mark AND a.mark = documents.classification_mark";
    tx.execute(&format!("UPDATE documents SET cls_xml = (SELECT a.xml {active}) WHERE company_id = ? AND EXISTS (SELECT 1 {active})"), [company])
        .map_err(sql)?;
    tx.execute(
        "DELETE FROM mydata_archive WHERE company_id = ?1 AND ((kind = 'invoice' AND mark IN (SELECT mark FROM documents WHERE company_id = ?1 \
         AND COALESCE(raw_xml, '') <> '')) OR (kind IN ('expenses_cls', 'income_cls') AND EXISTS (SELECT 1 FROM documents d \
         WHERE d.company_id = ?1 AND d.mark = mydata_archive.invoice_mark AND d.classification_mark = mydata_archive.mark \
         AND COALESCE(d.cls_xml, '') <> '')))",
        [company],
    )
    .map(|_| ())
    .map_err(sql)
}

/// «Αρχή» και τελευταίο MARK (W) ενός βιβλίου ανά endpoint· κοινά με το mydata-classifier.
#[derive(Default, Debug)]
pub struct Marks {
    pub start: Option<NaiveDate>,
    pub transmitted: u64,
    /// Μόνο έξοδα· στα έσοδα ίδιο με το `transmitted`.
    pub received: u64,
}

impl Marks {
    /// Έχει γίνει αρχική λήψη.
    pub fn ready(&self) -> bool {
        self.start.is_some() && self.transmitted > 0 && self.received > 0
    }
}

const SENT: &str = "RequestTransmittedDocs";
const RECEIVED: &str = "RequestDocs";

/// Οριστική διαγραφή εταιρείας: τα δικά της με cascade, και όσα αφήνει πίσω το web — ρυθμίσεις, επωνυμίες που δεν
/// χρησιμοποιεί άλλη εταιρεία, λεξικό συμπίεσης (έχει αποσπάσματα από τα XML της). Μετά χρειάζεται scrub().
pub fn delete_company(conn: &Connection, id: i64) -> Result<()> {
    // Σε βάση που μοιράζεται με το mydata-classifier το λεξικό μένει: εκείνο το έχει στη μνήμη του (βλ. own).
    let own_dict = own(conn);
    if own_dict {
        let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
        let fail = |e: std::io::Error| rusqlite::Error::UserFunctionError(Box::new(e));
        conn.create_scalar_function("z_plain", 1, flags, move |ctx| Codec::default().pack(&ctx.get::<String>(0)?).map_err(fail)).map_err(sql)?;
    }
    let tx = conn.unchecked_transaction().map_err(sql)?;
    let run = |q: &str| tx.execute(q, [id]).map_err(sql);
    let paid = ledger::exists(&tx)?;
    let vats = |op: &str| {
        let paid = if paid { format!(" UNION SELECT vat FROM payments WHERE company_id {op} ?1") } else { String::new() };
        format!(
            "SELECT counterparty_vat AS vat FROM documents WHERE company_id {op} ?1 UNION SELECT vat FROM supplier_rules WHERE company_id {op} ?1 \
             UNION SELECT vat FROM company_suppliers WHERE company_id {op} ?1 UNION SELECT aade_vat_number FROM companies WHERE id {op} ?1{paid}"
        )
    };
    run(&format!("DELETE FROM suppliers WHERE vat IN ({}) AND NOT EXISTS (SELECT 1 FROM ({}) o WHERE o.vat = suppliers.vat)", vats("="), vats("<>")))?;
    if run("DELETE FROM companies WHERE id = ?")? == 0 {
        return Err("Η εταιρεία δεν υπάρχει πια στη βάση.".into());
    }
    run("DELETE FROM doc_rev WHERE company_id = ?")?; // το ξαναγράφει ο trigger της διαγραφής
    // last_sync:income:5, review_vats_5 κ.λπ.
    run("DELETE FROM settings WHERE key GLOB '*[:_]' || ?1")?;
    if let Some(mut cycle) = setting(&tx, "auto_cycle_companies")?.and_then(|v| serde_json::from_str::<Value>(&v).ok()) {
        match &mut cycle {
            Value::Object(levels) => drop(levels.remove(&id.to_string())),
            Value::Array(ids) => ids.retain(|v| v.as_i64() != Some(id)),
            _ => {}
        }
        set_setting(&tx, "auto_cycle_companies", &cycle.to_string())?;
    }
    if active_company(&tx)? == id {
        match companies(&tx)?.first() {
            Some(c) => set_setting(&tx, "active_company_id", &c.id.to_string())?,
            None => drop(tx.execute("DELETE FROM settings WHERE key = 'active_company_id'", []).map_err(sql)?),
        }
    }
    if own_dict {
        for (t, c) in XML_COLUMNS {
            tx.execute(&format!("UPDATE {t} SET {c} = z_plain(unz({c})) WHERE typeof({c}) = 'blob'"), []).map_err(sql)?;
        }
        tx.execute("DELETE FROM zdicts", []).map_err(sql)?;
    }
    tx.commit().map_err(sql)?;
    load_codec(conn)
}

/// Μετά τη διαγραφή: νέο λεξικό από όσα έμειναν, και VACUUM ώστε τα διαγραμμένα να μη μένουν σε ελεύθερες σελίδες ή στο WAL.
pub fn scrub(conn: &Connection) -> Result<()> {
    if own(conn) {
        squeeze(conn, true, false)?;
    }
    vacuum(conn).map(|_| ())
}

fn mark_key(company: i64, kind: Kind, endpoint: &str) -> String {
    format!("mark_wm:{}:{endpoint}:{company}", kind.key())
}

pub fn marks(conn: &Connection, company: i64, kind: Kind) -> Result<Marks> {
    let mark = |endpoint| Ok::<_, String>(setting(conn, &mark_key(company, kind, endpoint))?.and_then(|v| v.parse().ok()).unwrap_or(0));
    let transmitted = mark(SENT)?;
    Ok(Marks {
        start: setting(conn, &format!("mark_start:{}:{company}", kind.key()))?.and_then(|v| v.parse().ok()),
        transmitted,
        received: if kind == Kind::Income { transmitted } else { mark(RECEIVED)? },
    })
}

/// Τελευταία ανάκτηση του βιβλίου (τι και πότε) και το μεγαλύτερο MARK παραστατικού του.
pub fn last_fetch(conn: &Connection, company: i64, kind: Kind) -> Result<(String, Option<u64>)> {
    let last = setting(conn, &format!("last_sync:{}:{company}", kind.key()))?;
    let last: Value = last.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    let text = [&last["kind"], &last["at"]].iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" · ");
    Ok((text, top_mark(conn, company, Some(kind))?))
}

fn top_mark(conn: &Connection, company: i64, kind: Option<Kind>) -> Result<Option<u64>> {
    conn.query_row(
        "SELECT MAX(CAST(mark AS INTEGER)) FROM documents WHERE company_id = ? AND mark <> '' AND mark NOT GLOB '*[^0-9]*' AND kind = COALESCE(?, kind)",
        params![company, kind.map(Kind::key)],
        |r| r.get::<_, Option<i64>>(0),
    )
    .map(|m| m.map(|m| m as u64))
    .map_err(sql)
}

/// Διάστημα έκδοσης των παλιών τοπικών παραστατικών που πήραν νέο χαρακτηρισμό χωρίς να έρθουν τα ίδια.
pub fn reclassified(conn: &Connection, company: i64, kind: Kind, f: &Fetched) -> Result<Option<(NaiveDate, NaiveDate)>> {
    let seen = if kind == Kind::Income { vec![&f.transmitted] } else { vec![&f.transmitted, &f.received] };
    let mut days: Vec<NaiveDate> = vec![];
    for mark in seen.iter().flat_map(|s| &s.refs) {
        if seen.iter().any(|s| s.docs.contains(mark)) || f.income.cancelled.contains(mark) || f.expense.cancelled.contains(mark) {
            continue;
        }
        let day: Option<Option<String>> = conn
            .query_row(
                "SELECT issue_date FROM documents WHERE company_id = ? AND mark = ? AND kind = ?",
                params![company, mark, kind.key()],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql)?;
        days.extend(day.flatten().and_then(|d| d.get(..10)?.parse::<NaiveDate>().ok()));
    }
    // ponytail: ένα διάστημα min–max, όπως στο web· αν απλώνεται σε πολλά έτη, ανά μήνα
    Ok(days.iter().min().copied().zip(days.iter().max().copied()))
}

/// Τι έγινε, για το μήνυμα της φόρμας.
#[derive(Default, Debug)]
pub struct Stored {
    pub income: usize,
    pub expense: usize,
    /// Νέα αχαρακτήριστα που ανέβηκαν μετά τον μήνα έκδοσής τους.
    pub late: usize,
    pub portal_failed: bool,
}

/// Όλη η ανάκτηση σε μία συναλλαγή: ή όλα ή τίποτα (και το W προχωρά μόνο τότε).
pub fn store(conn: &mut Connection, company: i64, job: Job, today: NaiveDate, fetched: &[Fetched]) -> Result<Stored> {
    let now = Utc::now().format("%Y-%m-%dT%H:%M:%S+00:00").to_string();
    let greek = |d: NaiveDate| d.format("%d/%m/%Y").to_string();
    let tx = conn.transaction().map_err(sql)?;
    let first = &fetched[0];
    let exists = |mark: &str| {
        tx.query_row("SELECT kind, status, issue_date FROM documents WHERE company_id = ? AND mark = ?", params![company, mark], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?))
        })
        .optional()
        .map_err(sql)
    };
    let mut fresh = vec![];
    if job == Job::New {
        for mark in first.transmitted.docs.union(&first.received.docs) {
            if exists(mark)?.is_none() {
                fresh.push(mark);
            }
        }
    }
    for f in fetched {
        store_books(&tx, company, f, &now)?;
        archive_sync(&tx, company, &f.records, &now)?;
    }

    let mut done = Stored { portal_failed: fetched.iter().any(|f| f.portal_failed), ..Default::default() };
    if job == Job::New {
        let month = today.format("%Y-%m").to_string();
        for mark in fresh {
            let Some((kind, status, issued)) = exists(mark)? else { continue };
            *(if kind == "income" { &mut done.income } else { &mut done.expense }) += 1;
            if issued.unwrap_or_default().chars().take(7).collect::<String>() < month {
                tx.execute("UPDATE documents SET late_since = date('now') WHERE company_id = ? AND mark = ?", params![company, mark]).map_err(sql)?;
                done.late += (status == "unclassified") as usize;
            }
        }
    } else {
        (done.income, done.expense) = (first.income.docs.len(), first.expense.docs.len());
    }

    let label = match job {
        Job::First(start) => format!("Αρχική από MARK: {} – σήμερα", greek(start)),
        Job::New => "Νέα από MARK".into(),
        Job::Period(from, to) => format!("Περίοδος {} – {}", greek(from), greek(to)),
    };
    // Η «Τελευταία ανάκτηση» που δείχνει και το mydata-classifier.
    let last = py_json(&serde_json::json!({"kind": label, "at": Local::now().format("%d/%m/%Y %H:%M").to_string()}));
    // Αρχική λήψη: ό,τι υπήρχε από την Αρχή το έχουμε, άρα κάθε MARK που έχουμε δει είναι ασφαλές W. Χωρίς κανένα
    // MARK δεν γράφεται W (με 0 η επόμενη ανάκτηση θα έφερνε όλο το ιστορικό του ΑΦΜ): μένει σε αρχική λήψη.
    let books = [(Kind::Income, marks(&tx, company, Kind::Income)?), (Kind::Expense, marks(&tx, company, Kind::Expense)?)];
    let known = books.iter().map(|(_, m)| m.transmitted.max(m.received)).max().unwrap_or(0);
    let top = known.max(top_mark(&tx, company, None)?.unwrap_or(0));
    for (kind, old) in books {
        set_setting(&tx, &format!("last_sync:{}:{company}", kind.key()), &last)?;
        let next = match (job, first.span) {
            (Job::New, Span::After { transmitted, received }) => (transmitted.max(first.transmitted.top), received.max(first.received.top)),
            (Job::First(start), _) if !old.ready() => {
                set_setting(&tx, &format!("mark_start:{}:{company}", kind.key()), &start.to_string())?;
                (top, top)
            }
            _ => continue,
        };
        if next.0 > 0 {
            set_setting(&tx, &mark_key(company, kind, SENT), &next.0.to_string())?;
            if kind == Kind::Expense {
                set_setting(&tx, &mark_key(company, kind, RECEIVED), &next.1.to_string())?;
            }
        }
    }
    tx.commit().map_err(sql)?;
    Ok(done)
}

fn store_books(tx: &Transaction, company: i64, f: &Fetched, now: &str) -> Result<()> {
    for (kind, book) in [(Kind::Income, &f.income), (Kind::Expense, &f.expense)] {
        for (vat, name) in book.docs.iter().map(|d| if kind == Kind::Income { &d.counterpart } else { &d.issuer }) {
            if let (Some(vat), Some(name)) = (vat, name) {
                save_name(tx, vat, name)?;
            }
        }
        for mark in &book.cancelled {
            // Ακύρωση που ήρθε με τα έξοδα αφορά μόνο έξοδα (όπως στο _fetch_expense_range).
            let id: Option<i64> = tx
                .query_row(
                    "SELECT id FROM documents WHERE company_id = ? AND mark = ? AND (kind = 'expense' OR ?)",
                    params![company, mark, kind == Kind::Income],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql)?;
            if let Some(id) = id {
                retire(tx, company, id, now)?;
            }
        }
        for doc in &book.docs {
            upsert(tx, company, kind, doc, now)?;
        }
        if let Span::Period(from, to, only) = f.span
            && only.is_none_or(|o| o == kind)
        {
            let range = format!("{} – {}", from.format("%d/%m/%Y"), to.format("%d/%m/%Y"));
            set_setting(tx, &format!("last_{}range:{company}", if kind == Kind::Income { "income_" } else { "" }), &range)?;
        }
    }
    Ok(())
}

/// Επωνυμία από παραστατικό ή το VIES: μόνο όπου δεν υπάρχει, για να μη χαθεί όποια άλλαξε ο χρήστης.
fn save_name(conn: &Connection, vat: &str, name: &str) -> Result<()> {
    if vat.is_empty() || name.is_empty() {
        return Ok(());
    }
    conn.prepare_cached("INSERT INTO suppliers (vat, name) VALUES (?, ?) ON CONFLICT(vat) DO UPDATE SET name = excluded.name WHERE COALESCE(suppliers.name, '') = ''")
        .and_then(|mut s| s.execute([vat, name]))
        .map(|_| ())
        .map_err(sql)
}

/// Η επωνυμία που έγραψε ο χρήστης, για όλες τις εταιρείες της βάσης (όπως το /suppliers/rename του mydata-classifier).
pub fn rename_party(conn: &Connection, vat: &str, name: &str) -> Result<()> {
    let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect();
    if name.is_empty() {
        return Err("Γράψε την επωνυμία.".into());
    }
    conn.execute("INSERT INTO suppliers (vat, name) VALUES (?, ?) ON CONFLICT(vat) DO UPDATE SET name = excluded.name", [vat, &name])
        .map(|_| ())
        .map_err(sql)
}

pub fn save_names(conn: &mut Connection, names: &[(String, String)]) -> Result<()> {
    let tx = conn.transaction().map_err(sql)?;
    for (vat, name) in names {
        save_name(&tx, vat, name)?;
    }
    tx.commit().map_err(sql)
}

/// Συναλλασσόμενοι εσωτερικού και ενδοκοινοτικοί χωρίς επωνυμία: όσους μπορεί να ξέρει το VIES ή η ΑΑΔΕ.
pub fn nameless(conn: &Connection, company: &Company) -> Result<Vec<(String, Place)>> {
    let named: HashSet<String> = conn
        .prepare("SELECT vat FROM suppliers WHERE COALESCE(name, '') <> ''")
        .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
        .map_err(sql)?;
    let mut all = vat::places(conn, company.id)?;
    all.retain(|vat, place| place.searchable() && *vat != company.vat && !named.contains(vat));
    Ok(all.into_iter().collect())
}

pub fn book(conn: &Connection, company: &Company, kind: Kind, from: NaiveDate, to: NaiveDate) -> Result<Vec<BookRow>> {
    conn.prepare(
        "SELECT d.mark, substr(d.issue_date, 1, 10), COALESCE(d.invoice_type, ''), COALESCE(d.series, ''), COALESCE(d.aa, ''), \
         COALESCE(d.counterparty_vat, ''), COALESCE(NULLIF(replace(s.name, '&amp;', '&'), ''), CASE WHEN d.counterparty_vat = ?5 THEN ?6 ELSE '' END), \
         COALESCE(d.total_net, 0.0), COALESCE(d.total_vat, 0.0), COALESCE(d.total_gross, 0.0), d.status \
         FROM documents d LEFT JOIN suppliers s ON s.vat = d.counterparty_vat \
         WHERE d.company_id = ?1 AND d.kind = ?2 AND d.issue_date >= ?3 AND d.issue_date < ?4 || '~'",
    )
    .and_then(|mut s| {
        s.query_map(params![company.id, kind.key(), from.to_string(), to.to_string(), company.vat, company.name], |r| {
            Ok(BookRow {
                mark: r.get(0)?,
                date: r.get::<_, String>(1)?.parse().unwrap_or_default(),
                invoice_type: r.get(2)?,
                series: r.get(3)?,
                aa: r.get(4)?,
                vat_no: r.get(5)?,
                party: r.get(6)?,
                net: r.get(7)?,
                vat: r.get(8)?,
                gross: r.get(9)?,
                status: r.get(10)?,
                payment: String::new(),
                part: (0.0, 0.0),
            })
        })?
        .collect()
    })
    .map_err(sql)
}

/// Ό,τι κρατά η βάση για ένα παραστατικό. Κενό XML όταν δεν υπάρχει (π.χ. εγγραφή που φτιάχτηκε στο mydata-classifier).
#[derive(Default)]
pub struct Document {
    pub xml: String,
    pub cls_xml: String,
    pub cls_json: String,
    pub status: String,
    pub kind: String,
    /// MARK του ενεργού χαρακτηρισμού· ίδιο με του παραστατικού όταν ήρθε μαζί του.
    pub cls_mark: String,
}

pub fn document(conn: &Connection, company: i64, mark: &str) -> Result<Document> {
    conn.query_row(
        "SELECT COALESCE(unz(raw_xml), ''), COALESCE(unz(cls_xml), ''), COALESCE(cls_json, ''), status, kind, COALESCE(classification_mark, '') FROM documents WHERE company_id = ? AND mark = ?",
        params![company, mark],
        |r| Ok(Document { xml: r.get(0)?, cls_xml: r.get(1)?, cls_json: r.get(2)?, status: r.get(3)?, kind: r.get(4)?, cls_mark: r.get(5)? }),
    )
    .optional()
    .map_err(sql)?
    .ok_or_else(|| "Το παραστατικό δεν υπάρχει πια στη βάση.".to_string())
}

/// Η επωνυμία ενός ΑΦΜ από τους συναλλασσόμενους ή τις εταιρείες (τα ελληνικά ΑΦΜ έρχονται χωρίς επωνυμία στο XML).
pub fn party_name(conn: &Connection, vat: &str) -> String {
    conn.query_row(
        "SELECT replace(name, '&amp;', '&') FROM suppliers WHERE vat = ?1 AND COALESCE(name, '') <> '' UNION ALL SELECT company_name FROM companies WHERE aade_vat_number = ?1",
        [vat],
        |r| r.get(0),
    )
    .unwrap_or_default()
}

/// Έτη με παραστατικά, το νεότερο πρώτο.
pub fn years(conn: &Connection, company: i64) -> Result<Vec<i32>> {
    let years: Vec<String> = conn
        .prepare("SELECT DISTINCT substr(issue_date, 1, 4) FROM documents WHERE company_id = ? AND issue_date IS NOT NULL ORDER BY 1 DESC")
        .and_then(|mut s| s.query_map([company], |r| r.get(0))?.collect())
        .map_err(sql)?;
    Ok(years.iter().filter_map(|y| y.parse().ok()).collect())
}

/// Ρύθμιση του mydata-classifier: μετρούν τα αποθέματα 2.13/2.14 στο Συνοπτικό βιβλίο;
pub fn stock_in_yearly(conn: &Connection) -> Result<bool> {
    Ok(setting(conn, "stock_in_yearly")?.is_none_or(|v| v == "1"))
}

/// Για την εκτίμηση φόρου εισοδήματος.
pub fn tax_payer(conn: &Connection, company: i64) -> Result<reports::TaxPayer> {
    let (sole, born) = conn
        .query_row("SELECT COALESCE(entity_type, '') = 'sole', birth_year FROM companies WHERE id = ?", [company], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(sql)?;
    Ok(reports::TaxPayer::new(sole, born, &setting(conn, "tax_scales")?.unwrap_or_default()))
}

/// Παραστατικά κάθε κατάστασης για τις αναφορές. `xml`: διαβάζει και τις εξαιρέσεις ΦΠΑ (πιο αργό).
pub fn report_docs(conn: &Connection, company: i64, kind: Kind, from: NaiveDate, to: NaiveDate, xml: bool) -> Result<Vec<ReportDoc>> {
    let raw = if xml { "COALESCE(unz(raw_xml), '')" } else { "''" };
    conn.prepare(&format!(
        "SELECT mark, issue_date, COALESCE(invoice_type, ''), COALESCE(total_net, 0.0), COALESCE(total_vat, 0.0), COALESCE(total_withheld, 0.0), \
         COALESCE(total_other_taxes, 0.0), COALESCE(total_stamp_duty, 0.0), COALESCE(total_fees, 0.0), COALESCE(total_deductions, 0.0), status, \
         COALESCE(local_action, '') IN ('reject', 'cancel'), COALESCE(vat_cash, 0) <> 0, COALESCE(lines_json, ''), COALESCE(cls_json, ''), {raw} \
         FROM documents WHERE company_id = ? AND kind = ? AND issue_date BETWEEN ? AND ? ORDER BY issue_date, series, aa"
    ))
    .and_then(|mut s| {
        s.query_map(params![company, kind.key(), from.to_string(), to.to_string()], |r| {
            let (exempt, country) = reports::parse_exempt(&r.get::<_, String>(15)?);
            Ok(ReportDoc {
                mark: r.get(0)?,
                date: r.get(1)?,
                invoice_type: r.get(2)?,
                net: r.get(3)?,
                vat: r.get(4)?,
                extra: [r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?],
                status: r.get(10)?,
                dropped: r.get(11)?,
                vat_cash: r.get(12)?,
                lines: reports::parse_lines(&r.get::<_, String>(13)?),
                cls: reports::parse_cls(&r.get::<_, String>(14)?),
                exempt,
                country,
            })
        })?
        .collect()
    })
    .map_err(sql)
}

#[cfg(test)]
pub fn memory() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    fill(&conn).unwrap();
    conn
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn renamed_party_survives_downloads() {
        let conn = memory();
        save_name(&conn, "501", "ACME LTD").unwrap();
        assert_eq!(party_name(&conn, "501"), "ACME LTD");
        rename_party(&conn, "501", "  Acme   (Κύπρος) ").unwrap();
        save_name(&conn, "501", "ACME LTD").unwrap();
        assert_eq!(party_name(&conn, "501"), "Acme (Κύπρος)");
        assert!(rename_party(&conn, "501", "  ").is_err());
        rename_party(&conn, "502", "Νέος").unwrap(); // δεν είχε καθόλου επωνυμία
        assert_eq!(party_name(&conn, "502"), "Νέος");
    }

    fn fetched(body: &str) -> Fetched {
        let page = |b: &str| format!("<RequestedDoc xmlns=\"http://www.aade.gr/myDATA/invoice/v1.0\" xmlns:e=\"urn:e\">{b}</RequestedDoc>");
        let get = |ep, _: &[(&str, String)]| Ok(page(if ep == mydata::Endpoint::RequestDocs { body } else { "" }));
        mydata::fetch(get, "123456789", Span::Period(day("2026-01-01"), day("2026-01-31"), None), day("2026-01-31")).unwrap()
    }

    fn inv(mark: &str, uid: &str) -> String {
        format!(
            "<invoice><uid>{uid}</uid><mark>{mark}</mark><issuer><vatNumber>800000000</vatNumber></issuer><invoiceHeader><issueDate>2026-01-10\
             </issueDate><invoiceType>1.1</invoiceType></invoiceHeader><invoiceSummary><totalNetValue>10</totalNetValue></invoiceSummary></invoice>"
        )
    }

    #[test]
    fn refetch_never_loses_local_work() {
        let mut conn = memory();
        let id = save_company(&conn, &Company { name: "Δ".into(), vat: "123456789".into(), prod: true, ..Default::default() }).unwrap();
        let z = day("2026-01-31");
        let job = Job::Period(day("2026-01-01"), z);
        store(&mut conn, id, job, z, &[fetched(&(inv("10", "U1") + &inv("11", "U2")))]).unwrap();
        // Το mydata-classifier χαρακτήρισε τοπικά και τα δύο.
        conn.execute("UPDATE documents SET status = 'classified', cls_json = '[{\"type\": \"E3_1\"}]'", []).unwrap();
        // Ξανά το 10· το 11 ξαναδιαβιβάστηκε ως 12 (ίδιο UID)· το 13 είναι νέο.
        store(&mut conn, id, job, z, &[fetched(&(inv("10", "U1") + &inv("12", "U2") + &inv("13", "U3")))]).unwrap();
        let state = |conn: &Connection| -> Vec<(String, String, bool)> {
            conn.prepare("SELECT mark, status, cls_json LIKE '%E3_1%' FROM documents ORDER BY mark").unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        let row = |m: &str, s: &str, c| (m.to_string(), s.to_string(), c);
        assert_eq!(state(&conn), [row("10", "classified", true), row("12", "classified", true), row("13", "unclassified", false)]);
        // Ακύρωση: φεύγει από τα βιβλία, μένει στον κουβά (μαζί με το παλιό MARK 11).
        let cancel = "<cancelledInvoicesDoc><cancelledInvoice><invoiceMark>13</invoiceMark><cancellationMark>99</cancellationMark></cancelledInvoice></cancelledInvoicesDoc>";
        store(&mut conn, id, job, z, &[fetched(cancel)]).unwrap();
        assert_eq!(state(&conn).len(), 2);
        let archived: String = conn.query_row("SELECT group_concat(kind || mark) FROM (SELECT * FROM mydata_archive ORDER BY mark)", [], |r| r.get(0)).unwrap();
        assert_eq!(archived, "invoice11,invoice13,cancel99");
        assert!(document(&conn, id, "10").unwrap().xml.contains("<mark>10</mark>"));
    }

    #[test]
    fn first_then_only_new_marks() {
        let mut conn = memory();
        let own = "123456789";
        save_company(&conn, &Company { name: "Δ".into(), vat: own.into(), prod: true, ..Default::default() }).unwrap();
        let company = companies(&conn).unwrap().remove(0);
        let (start, today) = (day("2026-01-01"), day("2026-02-20"));
        let mut go = |job, body: String| {
            let mut calls = vec![];
            let done = crate::retrieve::run(&mut conn, &company, job, today, |ep, params| {
                calls.push(format!("{params:?}"));
                let b = if ep == mydata::Endpoint::RequestDocs { body.as_str() } else { "" };
                Ok(format!("<RequestedDoc xmlns=\"http://www.aade.gr/myDATA/invoice/v1.0\">{b}</RequestedDoc>"))
            });
            let marks = marks(&conn, company.id, Kind::Expense).unwrap();
            (done, marks, calls)
        };
        assert!(go(Job::New, String::new()).0.is_err()); // χωρίς αρχική λήψη θα ερχόταν όλο το ιστορικό
        // Άδεια αρχική λήψη: κρατά την Αρχή, όχι W.
        let (_, m, _) = go(Job::First(start), String::new());
        assert!(m.start == Some(start) && !m.ready());
        let (_, m, _) = go(Job::First(start), inv("10", "U1"));
        assert!(m.ready() && m.received == 10);
        let (done, m, calls) = go(Job::New, inv("12", "U2"));
        let done = done.unwrap();
        assert_eq!((done.expense, done.late, m.received, m.transmitted), (1, 1, 12, 10));
        assert!(calls[..2].iter().all(|p| p == r#"[("mark", "10")]"#));
        // Παλαιότερη περίοδος: το W μένει.
        let (_, m, _) = go(Job::Period(start, today), inv("15", "U3"));
        assert_eq!((m.start, m.received), (Some(start), 12));
    }

    #[test]
    fn deleted_company_leaves_nothing() {
        let conn = memory();
        let add = |name: &str, vat: &str| save_company(&conn, &Company { name: name.into(), vat: vat.into(), ..Default::default() }).unwrap();
        let (gone, kept) = (add("Α", "111"), add("Β", "222"));
        let dict = codec::train(&(0..2000).map(|i| format!("<invoice><mark>{}</mark>ΦΕΥΓΕΙ {}</invoice>", i * 7919, i % 13)).collect::<Vec<_>>()).unwrap();
        conn.execute("INSERT INTO zdicts (id, dict) VALUES (1, ?)", [dict]).unwrap();
        load_codec(&conn).unwrap();
        for (company, vat) in [(gone, "501"), (gone, "502"), (kept, "502")] {
            conn.execute("INSERT INTO documents (company_id, mark, counterparty_vat, raw_xml) VALUES (?1, ?2, ?2, z('<x>' || ?2 || '</x>'))", params![company, vat]).unwrap();
            conn.execute("INSERT INTO mydata_archive (company_id, kind, mark, xml) VALUES (?1, 'invoice', ?2, z('<a/>'))", params![company, vat]).unwrap();
        }
        conn.execute("INSERT INTO classifications (document_id) SELECT id FROM documents", []).unwrap();
        conn.execute("INSERT INTO suppliers (vat, name) VALUES ('111', 'α'), ('501', 'β'), ('502', 'γ'), ('503', 'δ')", []).unwrap();
        for key in [format!("last_sync:income:{gone}"), format!("review_vats_{gone}"), format!("last_sync:income:{kept}"), format!("last_sync:income:7{gone}")] {
            set_setting(&conn, &key, "x").unwrap();
        }
        set_setting(&conn, "auto_cycle_companies", &format!(r#"{{"{gone}":"fetch","{kept}":"fetch"}}"#)).unwrap();
        set_setting(&conn, "active_company_id", &gone.to_string()).unwrap();

        delete_company(&conn, gone).unwrap();
        let list = |q: &str| -> Vec<String> { conn.prepare(q).unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect() };
        for t in ["documents", "mydata_archive", "doc_rev"] {
            assert_eq!(list(&format!("SELECT CAST(company_id AS TEXT) FROM {t}")), [kept.to_string()], "{t}");
        }
        assert_eq!(list("SELECT CAST(COUNT(*) AS TEXT) FROM classifications"), ["1"]);
        assert_eq!(list("SELECT vat FROM suppliers ORDER BY vat"), ["502", "503"]);
        assert_eq!(list("SELECT key FROM settings WHERE value = 'x' ORDER BY key"), [format!("last_sync:income:{kept}"), format!("last_sync:income:7{gone}")]);
        assert_eq!(setting(&conn, "auto_cycle_companies").unwrap().unwrap(), format!(r#"{{"{kept}":"fetch"}}"#));
        assert_eq!(active_company(&conn).unwrap(), kept);
        // Τα XML των άλλων διαβάζονται χωρίς το παλιό λεξικό.
        assert!(list("SELECT CAST(id AS TEXT) FROM zdicts").is_empty());
        assert_eq!(list("SELECT unz(raw_xml) FROM documents"), ["<x>502</x>"]);
        assert!(delete_company(&conn, gone).is_err());
        delete_company(&conn, kept).unwrap();
        assert_eq!(active_company(&conn).unwrap(), 0);
    }

    #[test]
    fn opens_any_file_in_place() {
        let dir = std::env::temp_dir().join(format!("mydata δοκιμή {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("πελάτες.db");
        assert!(open(&file).is_err() && !file.exists());
        let conn = create(&file).unwrap();
        assert!(same_file(&path(&conn), &file) && !own(&conn));
        save_company(&conn, &Company { name: "Α".into(), ..Default::default() }).unwrap();
        drop(conn);
        assert!(create(&file).is_err()); // δεν πατά υπάρχουσα
        let conn = open_squeezed(&file).unwrap();
        assert_eq!(companies(&conn).unwrap()[0].name, "Α");
        // Συμπίεση σε όποιο φάκελο κι αν είναι, με λεξικό στα 1000 XML· όχι όμως στο mydata.db ενός άλλου φακέλου.
        let xml = |i: i64| format!("<invoice><mark>{}</mark><issuer>ΕΤΑΙΡΕΙΑ {}</issuer></invoice>", i * 7919, i % 13);
        let company = companies(&conn).unwrap()[0].id;
        for i in 0..1200 {
            conn.execute("INSERT INTO documents (company_id, mark, raw_xml) VALUES (?, ?, ?)", params![company, i, xml(i)]).unwrap();
        }
        drop(conn);
        let web = dir.join("mydata.db");
        std::fs::copy(&file, &web).unwrap();
        let state = |c: &Connection| -> (i64, i64) {
            let q = "SELECT (SELECT COUNT(*) FROM zdicts), (SELECT COUNT(*) FROM documents WHERE substr(raw_xml, 1, 4) = x'28b52ffd')";
            c.query_row(q, [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        };
        let conn = open_squeezed(&web).unwrap();
        compress(&conn).unwrap();
        assert_eq!(state(&conn), (0, 0));
        drop(conn);
        std::fs::remove_file(&web).unwrap();
        let conn = open_squeezed(&file).unwrap();
        assert_eq!(state(&conn), (1, 1200));
        let (before, after) = compress(&conn).unwrap();
        assert!(after > 0 && after <= before);
        assert_eq!(state(&conn), (1, 1200));
        let read: Vec<String> = conn.prepare("SELECT unz(raw_xml) FROM documents ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(read, (0..1200).map(xml).collect::<Vec<_>>());
        drop(conn);
        // Ξένο αρχείο: ούτε ανοίγει ούτε αλλάζει.
        let other = dir.join("other.db");
        std::fs::write(&other, "δεν είναι βάση").unwrap();
        assert!(open(&other).is_err());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "δεν είναι βάση");
        let files = std::fs::read_dir(&dir).unwrap().count();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(files, 2); // ούτε αντίγραφα ούτε -wal
    }

    #[test]
    fn renames_only_when_alone() {
        let dir = std::env::temp_dir().join(format!("mydata μετονομασία {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (old, new) = (dir.join("mydata.db"), dir.join("mydata.my"));
        let conn = create(&old).unwrap();
        conn.execute_batch("PRAGMA journal_mode = WAL;").unwrap();
        save_company(&conn, &Company { name: "Α".into(), ..Default::default() }).unwrap();
        assert!(!rename(&old) && old.is_file() && !new.exists());
        drop(conn);
        assert!(rename(&old) && !old.exists());
        assert_eq!(companies(&open(&new).unwrap()).unwrap()[0].name, "Α");
        // Δεν πατά υπάρχουσα.
        drop(create(&old).unwrap());
        assert!(!rename(&old) && old.is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn credentials_round_trip() {
        let mut conn = memory();
        let id = save_company(&conn, &Company { name: "Δ".into(), key: "μυστικό".into(), ..Default::default() }).unwrap();
        create_auth(&mut conn, "me", "pw").unwrap();
        let stored = companies(&conn).unwrap().into_iter().find(|c| c.id == id).unwrap().key;
        assert!(stored.starts_with("enc:"));
        let rec = auth_record(&conn).unwrap().unwrap();
        assert!(Vault::unlock(&rec, "me", "λάθος").is_err() && Vault::unlock(&rec, "άλλος", "pw").is_err());
        assert_eq!(Vault::unlock(&rec, "me", "pw").unwrap().dec(&stored).unwrap(), "μυστικό");
        // Αλλαγή κωδικού: με λάθος τρέχοντα δεν αλλάζει τίποτα· μετά ανοίγει μόνο ο νέος, και τα κλειδιά διαβάζονται.
        assert!(change_auth(&mut conn, "λάθος", "εγώ", "νέος").is_err());
        assert_eq!(auth_record(&conn).unwrap().unwrap().salt, rec.salt);
        change_auth(&mut conn, "pw", "εγώ", "νέος").unwrap();
        let new = auth_record(&conn).unwrap().unwrap();
        assert!(new.salt != rec.salt && Vault::unlock(&new, "εγώ", "pw").is_err() && Vault::unlock(&new, "me", "νέος").is_err());
        assert_eq!(Vault::unlock(&new, "εγώ", "νέος").unwrap().dec(&stored).unwrap(), "μυστικό");
    }

    /// Τροφοδοτείται από το tests/codec.py: τα bytes του web για κάθε XML, και βάση χωρίς λεξικό στο MYDATA_DATA_DIR.
    #[test]
    #[ignore]
    fn compat_codec() {
        let cases = Connection::open(std::env::var("CODEC_CASES").expect("τρέξε το μέσω tests/codec.py")).unwrap();
        let (dict, trained): (Vec<u8>, Vec<u8>) = cases.query_row("SELECT active, trained FROM dicts", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        let rows: Vec<(String, Vec<u8>, Vec<u8>)> = cases.prepare("SELECT * FROM cases ORDER BY rowid").unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect();
        let codec = Codec::new(vec![dict]).unwrap();
        let plain = Codec::default();
        let (mut zstd_ours, mut zstd_theirs, mut zlib_same, mut ours, mut theirs) = (0, 0, 0, 0, 0);
        for (xml, zstd, zlib) in &rows {
            assert!(codec.unpack(zstd).unwrap() == *xml && plain.unpack(zlib).unwrap() == *xml);
            let better = codec.pack(xml).unwrap();
            assert!(codec.unpack(&better).unwrap() == *xml);
            (zstd_ours, zstd_theirs) = (zstd_ours + better.len(), zstd_theirs + zstd.len());
            let packed = plain.pack(xml).unwrap();
            zlib_same += (packed == *zlib) as usize;
            (ours, theirs) = (ours + packed.len(), theirs + zlib.len());
        }
        let sample: Vec<String> = rows[..2000].iter().map(|r| r.0.clone()).collect();
        let same_dict = codec::train(&sample).unwrap() == trained;
        println!("zstd: Rust {zstd_ours} bytes, web {zstd_theirs}· zlib ίδια {zlib_same}/{n} (Rust {ours} bytes, web {theirs}), ίδιο λεξικό {same_dict}", n = rows.len());
        let conn = open(&default_path()).unwrap();
        squeeze(&conn, true, false).unwrap();
        let start = std::time::Instant::now();
        let (before, after) = compress(&conn).unwrap(); // και όσα είναι ήδη zstd
        println!("«Συμπίεση βάσης»: {before} → {after} bytes σε {:.1?}", start.elapsed());
        drop(conn);
        // Ποτέ μεγαλύτερα από του web, ούτε πριν υπάρξει λεξικό (zlib).
        assert!(zstd_ours < zstd_theirs && same_dict && ours <= theirs);
    }

    /// Τροφοδοτείται από το tests/compat.py: σελίδες XML σε φάκελο → η βάση του MYDATA_DATA_DIR.
    #[test]
    #[ignore]
    fn compat_store() {
        let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("τρέξε το μέσω tests/compat.py ({k})"));
        let pages = PathBuf::from(env("COMPAT_PAGES"));
        let (from, to) = (day(&env("COMPAT_FROM")), day(&env("COMPAT_TO")));
        let job = match env("COMPAT_JOB").as_str() {
            "first" => Job::First(from),
            "new" => Job::New,
            _ => Job::Period(from, to),
        };
        let mut calls = vec![];
        let get = |ep: mydata::Endpoint, params: &[(&str, String)]| {
            calls.push(format!("{ep:?} {}", params.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")));
            let new = params.iter().any(|(k, v)| *k == "mark" && v != "0"); // μόνο όσα έχουν MARK μετά το W
            std::fs::read_to_string(pages.join(format!("{ep:?}{}.xml", if new { ".new" } else { "" }))).map_err(|e| e.to_string())
        };
        let mut conn = open(&default_path()).unwrap();
        let company = companies(&conn).unwrap().into_iter().find(|c| c.id.to_string() == env("COMPAT_ID")).unwrap();
        assert_eq!(company.vat, env("COMPAT_VAT"));
        let done = crate::retrieve::run(&mut conn, &company, job, Local::now().date_naive(), get).unwrap();
        assert!(!done.portal_failed);
        std::fs::write(pages.join("calls.txt"), calls.join("\n")).unwrap();
        println!("{done:?}");
        let vault = Vault::unlock(&auth_record(&conn).unwrap().unwrap(), "tester", "κωδικός").unwrap();
        assert_eq!(vault.dec(&companies(&conn).unwrap().into_iter().find(|c| c.id == company.id).unwrap().key).unwrap(), "secret-key");
        save_company(&conn, &Company { name: "ΑΠΟ RUST".into(), key: vault.enc("rust-key"), ..Default::default() }).unwrap();
    }
}
