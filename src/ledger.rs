//! Λογιστική καρτέλα συναλλασσομένου: παραστατικά, εισπράξεις και πληρωμές, με χρέωση, πίστωση και υπόλοιπο.
//! Οι δύο πίνακες είναι μόνο αυτής της εφαρμογής (το mydata-classifier τους αγνοεί) και φτιάχνονται στην πρώτη
//! καταχώριση: το άνοιγμα ενός αρχείου δεν το αλλάζει.

use std::collections::HashMap;

use chrono::{Datelike, NaiveDate};
use rusqlite::{Connection, params};

use crate::db::{BookRow, Result, sql};
use crate::mydata::Kind;
use crate::document;

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS payments (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    company_id  INTEGER NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    vat         TEXT NOT NULL,              -- συναλλασσόμενος
    pay_date    TEXT NOT NULL,              -- εεεε-μμ-ηη
    type        TEXT NOT NULL CHECK (type IN ('in', 'out')),  -- είσπραξη / πληρωμή
    method      TEXT NOT NULL,              -- κωδικός τρόπου πληρωμής myDATA, 0 = άλλο
    amount      REAL NOT NULL CHECK (amount > 0),
    mark        TEXT,                       -- το παραστατικό που αφορά, αν αφορά ένα
    reference   TEXT NOT NULL DEFAULT '',   -- αρ. συναλλαγής, επιταγής, απόδειξης
    notes       TEXT NOT NULL DEFAULT '',
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS ix_payments_party ON payments(company_id, vat, pay_date);
CREATE TABLE IF NOT EXISTS document_payment_method (  -- διόρθωση του τρόπου πληρωμής που γράφει το XML
    company_id  INTEGER NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    mark        TEXT NOT NULL,
    method      TEXT NOT NULL,
    updated_at  TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (company_id, mark)
);";

pub const ON_CREDIT: &str = "5";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Payment {
    /// 0 = νέα.
    pub id: i64,
    pub vat: String,
    pub date: NaiveDate,
    /// Είσπραξη, αλλιώς πληρωμή.
    pub incoming: bool,
    pub method: String,
    pub amount: f64,
    pub mark: Option<String>,
    pub reference: String,
    pub notes: String,
}

/// Έχει γίνει καταχώριση σε αυτή τη βάση;
pub fn exists(conn: &Connection) -> Result<bool> {
    conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('payments', 'document_payment_method')", [], |r| r.get::<_, i64>(0))
        .map(|n| n == 2)
        .map_err(sql)
}

/// Ενός συναλλασσομένου, ή όλων. Κενό ΑΦΜ και 000000000 είναι το ίδιο: κενό.
pub fn payments(conn: &Connection, company: i64, vat: Option<&str>) -> Result<Vec<Payment>> {
    if !exists(conn)? {
        return Ok(vec![]);
    }
    conn.prepare(
        "SELECT id, CASE WHEN trim(vat, '0') = '' THEN '' ELSE vat END AS party, pay_date, type = 'in', method, amount, mark, reference, notes \
         FROM payments WHERE company_id = ? AND party = COALESCE(?, party)",
    )
        .and_then(|mut s| {
            s.query_map(params![company, vat], |r| {
                Ok(Payment {
                    id: r.get(0)?,
                    vat: r.get(1)?,
                    date: r.get::<_, String>(2)?.parse().unwrap_or_default(),
                    incoming: r.get(3)?,
                    method: r.get(4)?,
                    amount: r.get(5)?,
                    mark: r.get(6)?,
                    reference: r.get(7)?,
                    notes: r.get(8)?,
                })
            })?
            .collect()
        })
        .map_err(sql)
}

pub fn save(conn: &Connection, company: i64, p: &Payment) -> Result<()> {
    conn.execute_batch(TABLES).map_err(sql)?;
    let kind = if p.incoming { "in" } else { "out" };
    let changed = if p.id == 0 {
        conn.execute(
            "INSERT INTO payments (company_id, vat, pay_date, type, method, amount, mark, reference, notes) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![company, p.vat, p.date.to_string(), kind, p.method, p.amount, p.mark, p.reference, p.notes],
        )
    } else {
        conn.execute(
            "UPDATE payments SET pay_date = ?, type = ?, method = ?, amount = ?, mark = ?, reference = ?, notes = ?, updated_at = datetime('now') \
             WHERE id = ? AND company_id = ?",
            params![p.date.to_string(), kind, p.method, p.amount, p.mark, p.reference, p.notes, p.id, company],
        )
    };
    found(changed.map_err(sql)?)
}

/// Όλες ή καμία.
pub fn save_all(conn: &Connection, company: i64, payments: &[Payment]) -> Result<()> {
    let tx = conn.unchecked_transaction().map_err(sql)?;
    payments.iter().try_for_each(|p| save(&tx, company, p))?;
    tx.commit().map_err(sql)
}

pub fn delete(conn: &Connection, company: i64, id: i64) -> Result<()> {
    found(conn.execute("DELETE FROM payments WHERE id = ? AND company_id = ?", [id, company]).map_err(sql)?)
}

fn found(rows: usize) -> Result<()> {
    if rows == 0 { Err("Η καταχώριση δεν υπάρχει πια στη βάση.".into()) } else { Ok(()) }
}

/// Τρόπος πληρωμής που όρισε ο χρήστης για ένα παραστατικό.
pub fn chosen(conn: &Connection, company: i64, mark: &str) -> Result<Option<String>> {
    Ok(all_chosen(conn, company)?.remove(mark))
}

fn all_chosen(conn: &Connection, company: i64) -> Result<HashMap<String, String>> {
    if !exists(conn)? {
        return Ok(HashMap::new());
    }
    conn.prepare("SELECT mark, method FROM document_payment_method WHERE company_id = ?")
        .and_then(|mut s| s.query_map([company], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(sql)
}

/// Κωδικοί τρόπων πληρωμής ενός βιβλίου ανά MARK, και αν τους όρισε ο χρήστης. Ανοίγει κάθε XML του διαστήματος.
pub fn methods(conn: &Connection, company: i64, kind: Kind, from: NaiveDate, to: NaiveDate) -> Result<HashMap<String, (Vec<String>, bool)>> {
    let mut all: HashMap<String, (Vec<String>, bool)> = conn
        .prepare("SELECT mark, COALESCE(unz(raw_xml), '') FROM documents WHERE company_id = ? AND kind = ? AND issue_date >= ? AND issue_date < ? || '~'")
        .and_then(|mut s| {
            s.query_map(params![company, kind.key(), from.to_string(), to.to_string()], |r| {
                Ok((r.get(0)?, (document::payments(&r.get::<_, String>(1)?).into_iter().map(|(m, _)| m).collect(), false)))
            })?
            .collect()
        })
        .map_err(sql)?;
    all.extend(all_chosen(conn, company)?.into_iter().map(|(mark, m)| (mark, (vec![m], true))));
    Ok(all)
}

/// None: ξανά ό,τι γράφει το παραστατικό.
pub fn choose(conn: &Connection, company: i64, mark: &str, method: Option<&str>) -> Result<()> {
    conn.execute_batch(TABLES).map_err(sql)?;
    match method {
        Some(m) => conn.execute("INSERT OR REPLACE INTO document_payment_method (company_id, mark, method) VALUES (?, ?, ?)", params![company, mark, m]),
        None => conn.execute("DELETE FROM document_payment_method WHERE company_id = ? AND mark = ?", params![company, mark]),
    }
    .map(|_| ())
    .map_err(sql)
}

/// Το παραστατικό ξαναδιαβιβάστηκε με νέο MARK.
pub fn remark(conn: &Connection, company: i64, old: &str, new: &str) -> Result<()> {
    if exists(conn)? {
        for t in ["payments", "document_payment_method"] {
            conn.execute(&format!("UPDATE OR REPLACE {t} SET mark = ? WHERE company_id = ? AND mark = ?"), params![new, company, old]).map_err(sql)?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Document { mark: String, income: bool },
    Payment(Payment),
}

/// Γραμμή της καρτέλας. Ποσά σε λεπτά, ώστε το προοδευτικό υπόλοιπο να μη μαζεύει σφάλματα.
#[derive(Clone, Debug)]
pub struct Entry {
    pub date: NaiveDate,
    pub source: Source,
    pub invoice_type: String,
    pub series: String,
    pub aa: String,
    /// Κωδικοί τρόπων πληρωμής· κενό όταν το παραστατικό δεν δηλώνει.
    pub methods: Vec<String>,
    /// Ο τρόπος πληρωμής είναι του χρήστη, όχι του XML.
    pub chosen: bool,
    pub debit: i64,
    pub credit: i64,
    pub balance: i64,
    /// Παραστατικό: το «επί πιστώσει» μέρος που δεν έχει καλυφθεί από κινήσεις συνδεδεμένες με αυτό.
    pub open: i64,
}

fn cents(v: f64) -> i64 {
    (v * 100.0).round() as i64
}

/// Πόσο εξοφλήθηκε με την έκδοση. Τα ποσά των τρόπων πληρωμής λείπουν συχνά (0), γι' αυτό μετρούν μόνο όταν
/// το παραστατικό είναι εν μέρει «επί πιστώσει».
fn settled(gross: i64, methods: &[(String, f64)]) -> i64 {
    let paid: Vec<_> = methods.iter().filter(|(m, _)| m != ON_CREDIT).collect();
    if paid.len() == methods.len() {
        return gross; // κανένα «επί πιστώσει», ή δεν δηλώθηκε τρόπος
    }
    paid.iter().map(|(_, v)| cents(*v)).sum::<i64>().clamp(0, gross)
}

/// Από την παλαιότερη εγγραφή, με προοδευτικό υπόλοιπο (χρέωση − πίστωση: θετικό = μας οφείλει).
/// `rows`: παραστατικά με το πρόσημο των βιβλίων (πιστωτικά αρνητικά), έσοδο;, τρόποι πληρωμής του XML.
fn entries(rows: Vec<(BookRow, bool, Vec<(String, f64)>)>, chosen: &mut HashMap<String, String>, payments: Vec<Payment>) -> Vec<Entry> {
    let mut linked: HashMap<String, i64> = HashMap::new();
    let mut all: Vec<Entry> = payments.into_iter().map(|p| {
        let amount = cents(p.amount);
        if let Some(mark) = &p.mark {
            *linked.entry(mark.clone()).or_default() += if p.incoming { amount } else { -amount };
        }
        let (debit, credit) = if p.incoming { (0, amount) } else { (amount, 0) };
        Entry {
            date: p.date, invoice_type: String::new(), series: String::new(), aa: String::new(), methods: vec![p.method.clone()],
            chosen: false, debit, credit, balance: 0, open: 0, source: Source::Payment(p),
        }
    }).collect();
    for (r, income, declared) in rows {
        let own = chosen.remove(&r.mark);
        let methods = own.as_ref().map_or(declared, |m| vec![(m.clone(), 0.0)]);
        let gross = cents(r.gross);
        let paid = settled(gross.abs(), &methods);
        // Έσοδο: χρέωση το σύνολο, πίστωση η εξόφληση. Έξοδο ή πιστωτικό εσόδων: ανάποδα.
        let charge = income == (gross >= 0);
        let (debit, credit) = if charge { (gross.abs(), paid) } else { (paid, gross.abs()) };
        let covered = linked.get(&r.mark).copied().unwrap_or(0) * if charge { 1 } else { -1 };
        all.push(Entry {
            date: r.date, invoice_type: r.invoice_type, series: r.series, aa: r.aa, methods: methods.into_iter().map(|(m, _)| m).collect(),
            chosen: own.is_some(), debit, credit, balance: 0, open: (gross.abs() - paid - covered).max(0), source: Source::Document { mark: r.mark, income },
        });
    }
    // Ίδια μέρα: πρώτα τα παραστατικά, με τη σειρά του MARK, μετά οι κινήσεις.
    all.sort_by_key(|e| match &e.source {
        Source::Document { mark, .. } => (e.date, 0, mark.parse().unwrap_or(u64::MAX), mark.clone()),
        Source::Payment(p) => (e.date, 1, p.id as u64, String::new()),
    });
    let mut balance = 0;
    for e in &mut all {
        balance += e.debit - e.credit;
        e.balance = balance;
    }
    all
}

/// Οι καρτέλες ανά ΑΦΜ: ενός συναλλασσομένου, ή όλων. `books`: τα έσοδα και τα έξοδα (party_rows).
fn cards(conn: &Connection, company: i64, vat: Option<&str>, books: &[Vec<BookRow>; 2]) -> Result<HashMap<String, Vec<Entry>>> {
    let mut declared: HashMap<String, Vec<(String, f64)>> = conn
        .prepare("SELECT mark, COALESCE(unz(raw_xml), '') FROM documents WHERE company_id = ?1 AND (?2 IS NULL OR trim(COALESCE(counterparty_vat, ''), '0') = trim(?2, '0'))")
        .and_then(|mut s| s.query_map(params![company, vat], |r| Ok((r.get(0)?, document::payments(&r.get::<_, String>(1)?))))?.collect())
        .map_err(sql)?;
    let mut groups: HashMap<String, (Vec<_>, Vec<_>)> = HashMap::new();
    for (rows, income) in books.iter().zip([true, false]) {
        for r in rows {
            let methods = declared.remove(&r.mark).unwrap_or_default();
            groups.entry(r.vat_no.clone()).or_default().0.push((r.clone(), income, methods));
        }
    }
    for p in payments(conn, company, vat)? {
        groups.entry(p.vat.clone()).or_default().1.push(p);
    }
    let mut chosen = all_chosen(conn, company)?;
    Ok(groups.into_iter().map(|(vat, (rows, payments))| (vat, entries(rows, &mut chosen, payments))).collect())
}

/// Η καρτέλα ενός ΑΦΜ.
pub fn load(conn: &Connection, company: i64, vat: &str, books: &[Vec<BookRow>; 2]) -> Result<Vec<Entry>> {
    Ok(cards(conn, company, Some(vat), books)?.remove(vat).unwrap_or_default())
}

/// Μία γραμμή του συγκεντρωτικού, σε λεπτά.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Balance {
    pub vat: String,
    pub documents: usize,
    /// Ημερομηνία του τελευταίου παραστατικού, ως το τέλος του έτους που φαίνεται.
    pub last: Option<NaiveDate>,
    /// Υπόλοιπο πριν από το έτος.
    pub before: i64,
    pub debit: i64,
    pub credit: i64,
    /// Είναι και πελάτης και προμηθευτής: η καρτέλα του έχει και τα δύο.
    pub both: bool,
    /// Σημερινό υπόλοιπο, όποιο έτος κι αν φαίνεται: το ποσό που εξοφλεί.
    pub due: i64,
}

impl Balance {
    pub fn balance(&self) -> i64 {
        self.before + self.debit - self.credit
    }
}

/// Πελάτες και προμηθευτές. Όποιος είναι και τα δύο μπαίνει και στους δύο με όλη την καρτέλα του, συμψηφισμένη.
/// Χωρίς ΑΦΜ δεν είναι ένας συναλλασσόμενος, οπότε εκεί έσοδα και έξοδα μένουν χωριστά.
pub fn balances(conn: &Connection, company: i64, books: &[Vec<BookRow>; 2], year: Option<i32>) -> Result<[Vec<Balance>; 2]> {
    let mut all = [vec![], vec![]];
    for (vat, card) in cards(conn, company, None, books)? {
        let sides = |year| if vat.trim_matches('0').is_empty() { split(&vat, &card, year) } else { offset(split(&vat, &card, year)) };
        for ((out, side), now) in all.iter_mut().zip(sides(year)).zip(sides(None)) {
            out.extend(side.map(|b| Balance { due: now.map_or(0, |n| n.balance()), ..b }));
        }
    }
    Ok(all)
}

/// Και οι δύο πλευρές δείχνουν το άθροισμά τους.
fn offset(sides: [Option<Balance>; 2]) -> [Option<Balance>; 2] {
    let [Some(a), Some(b)] = &sides else { return sides };
    let sum = Balance {
        documents: a.documents + b.documents, last: a.last.max(b.last), before: a.before + b.before, debit: a.debit + b.debit, credit: a.credit + b.credit, ..a.clone()
    };
    [Some(sum.clone()), Some(sum)]
}

fn split(vat: &str, card: &[Entry], year: Option<i32>) -> [Option<Balance>; 2] {
    let kinds: HashMap<&str, bool> = card.iter().filter_map(|e| match &e.source {
        Source::Document { mark, income } => Some((mark.as_str(), *income)),
        _ => None,
    }).collect();
    let has = |income: bool| kinds.values().any(|k| *k == income);
    let both = has(true) && has(false);
    let mut sides = [None, None];
    for e in card {
        let (income, document) = match &e.source {
            Source::Document { income, .. } => (*income, 1),
            // Στο βιβλίο του παραστατικού της, αλλιώς στο μόνο που έχει ο συναλλασσόμενος, αλλιώς είσπραξη = πελάτης.
            Source::Payment(p) => (p.mark.as_deref().and_then(|m| kinds.get(m).copied()).unwrap_or(if has(true) != has(false) { has(true) } else { p.incoming }), 0),
        };
        if year.is_some_and(|y| e.date.year() > y) {
            continue;
        }
        let b = sides[usize::from(!income)].get_or_insert_with(|| Balance { vat: vat.into(), both, ..Default::default() });
        if document > 0 {
            b.last = b.last.max(Some(e.date));
        }
        if year.is_some_and(|y| e.date.year() < y) {
            b.before += e.debit - e.credit;
        } else {
            b.documents += document;
            b.debit += e.debit;
            b.credit += e.credit;
        }
    }
    // Σε ένα έτος: όχι όσοι ούτε κινήθηκαν ούτε είχαν υπόλοιπο.
    sides.map(|b| b.filter(|b| (b.documents, b.before, b.debit, b.credit) != (0, 0, 0, 0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn doc(mark: &str, date: &str, gross: f64) -> BookRow {
        BookRow {
            mark: mark.into(), date: day(date), invoice_type: "1.1".into(), series: "".into(), aa: "1".into(), vat_no: "A".into(), party: "".into(),
            net: 0.0, vat: 0.0, gross, status: "".into(), payment: "".into(), part: (0.0, 0.0),
        }
    }

    fn pay(id: i64, date: &str, incoming: bool, amount: f64, mark: Option<&str>) -> Payment {
        Payment { id, vat: "A".into(), date: day(date), incoming, method: "1".into(), amount, mark: mark.map(Into::into), ..Default::default() }
    }

    #[test]
    fn retail_is_one_party() {
        let conn = db::memory();
        let company = db::save_company(&conn, &db::Company { name: "Δ".into(), ..Default::default() }).unwrap();
        for (mark, vat) in [("1", ""), ("2", "000000000")] {
            let xml = "<i><paymentMethodDetails><type>5</type><amount>10</amount></paymentMethodDetails></i>";
            conn.execute("INSERT INTO documents (company_id, mark, kind, counterparty_vat, raw_xml) VALUES (?, ?, 'income', ?, z(?))", params![company, mark, vat, xml]).unwrap();
            save(&conn, company, &Payment { vat: vat.into(), mark: None, ..pay(0, "2026-01-02", true, 4.0, None) }).unwrap();
        }
        let row = |mark: &str| BookRow { vat_no: "".into(), ..doc(mark, "2026-01-01", 10.0) };
        let books = [vec![row("1"), row("2")], vec![]];
        assert_eq!(load(&conn, company, "", &books).unwrap().last().unwrap().balance, 1200);
        let [customers, suppliers] = balances(&conn, company, &books, None).unwrap();
        assert_eq!((customers.len(), customers[0].due, suppliers.len()), (1, 1200, 0));
    }

    #[test]
    fn debit_credit_balance() {
        let m = |codes: &[(&str, f64)]| codes.iter().map(|(c, v)| (c.to_string(), *v)).collect::<Vec<_>>();
        let rows = vec![
            (doc("9", "2026-03-01", 50.0), false, m(&[("5", 50.0)])), // θα οριστεί μετρητά
            (doc("1", "2026-01-10", 124.0), false, m(&[("5", 0.0)])), // έξοδο επί πιστώσει
            (doc("2", "2026-01-10", 124.0), false, m(&[("7", 0.0)])), // έξοδο εξοφλημένο, χωρίς ποσό
            (doc("3", "2026-02-01", 0.3), true, m(&[("5", 0.2), ("3", 0.1)])), // έσοδο, μέρος μετρητά
            (doc("4", "2026-02-02", -24.0), false, m(&[("5", 24.0)])), // πιστωτικό προμηθευτή
            (doc("5", "2026-02-03", 10.0), true, vec![]), // χωρίς τρόπο πληρωμής
        ];
        let payments = vec![pay(2, "2026-01-10", false, 60.0, Some("1")), pay(1, "2025-12-31", false, 40.0, None), pay(3, "2026-02-04", true, 0.2, Some("3"))];
        let all = entries(rows, &mut HashMap::from([("9".into(), "3".into())]), payments);
        let shown: Vec<_> = all.iter().map(|e| {
            let id = match &e.source { Source::Document { mark, .. } => format!("π{mark}"), Source::Payment(p) => format!("κ{}", p.id) };
            (id, e.debit, e.credit, e.balance, e.open)
        }).collect();
        let want = [
            ("κ1", 4000, 0, 4000, 0), // προκαταβολή, πριν από το παραστατικό
            ("π1", 0, 12400, -8400, 6400),
            ("π2", 12400, 12400, -8400, 0),
            ("κ2", 6000, 0, -2400, 0),
            ("π3", 30, 10, -2380, 0),
            ("π4", 2400, 0, 20, 2400),
            ("π5", 1000, 1000, 20, 0),
            ("κ3", 0, 20, 0, 0),
            ("π9", 5000, 5000, 0, 0),
        ];
        assert_eq!(shown, want.map(|(id, d, c, b, o)| (id.to_string(), d, c, b, o)));
        assert!(all[8].chosen && !all[1].chosen);
    }

    #[test]
    fn customers_and_suppliers() {
        let on_credit = || vec![("5".to_string(), 0.0)];
        let rows = vec![
            (doc("1", "2025-03-01", 100.0), true, on_credit()),
            (doc("2", "2026-03-01", 40.0), true, on_credit()),
            (doc("3", "2026-04-01", 70.0), false, on_credit()),
        ];
        // 2: επιστροφή χρημάτων για το έσοδο 1. 3: πληρωμή χωρίς παραστατικό.
        let payments = vec![pay(1, "2026-05-01", true, 90.0, None), pay(2, "2026-05-02", false, 10.0, Some("1")), pay(3, "2026-05-03", false, 70.0, None)];
        let card = entries(rows, &mut HashMap::new(), payments);
        let of = |year| split("A", &card, year).map(|b| b.map(|b| (b.documents, b.before, b.debit, b.credit, b.balance())));
        assert_eq!(of(None), [Some((2, 0, 15000, 9000, 6000)), Some((1, 0, 7000, 7000, 0))]);
        assert_eq!(of(Some(2026)), [Some((1, 10000, 5000, 9000, 6000)), Some((1, 0, 7000, 7000, 0))]);
        assert_eq!(of(Some(2025)), [Some((1, 0, 10000, 0, 10000)), None]);
        assert_eq!(card.last().unwrap().balance, 6000); // τα δύο υπόλοιπα μαζί = η καρτέλα
        // Στις λίστες: συμψηφισμένα και στις δύο, όπως η καρτέλα.
        let merged = |year| offset(split("A", &card, year)).map(|b| b.map(|b| (b.documents, b.before, b.debit, b.credit, b.balance())));
        assert_eq!(merged(None), [Some((3, 0, 22000, 16000, 6000)); 2]);
        assert_eq!(merged(Some(2025)), of(Some(2025)));
        // Τελευταίο παραστατικό: οι κινήσεις (Μάιος) δεν μετρούν, και οι δύο πλευρές έχουν το πιο πρόσφατο.
        let last = |sides: [Option<Balance>; 2]| sides.map(|b| b.and_then(|b| b.last).map(|d| d.to_string()));
        assert_eq!(last(split("A", &card, None)), [Some("2026-03-01".into()), Some("2026-04-01".into())]);
        assert_eq!(last(offset(split("A", &card, None))), [Some("2026-04-01".into()), Some("2026-04-01".into())]);
        assert_eq!(last(split("A", &card, Some(2025))), [Some("2025-03-01".into()), None]);
        // Μόνο πελάτης: και η πληρωμή προς αυτόν μένει στους πελάτες.
        let only = entries(vec![(doc("1", "2026-03-01", 5.0), true, on_credit())], &mut HashMap::new(), vec![pay(1, "2026-05-01", false, 1.0, None)]);
        assert_eq!(split("A", &only, None).map(|b| b.map(|b| (b.balance(), b.both))), [Some((600, false)), None]);
    }

    #[test]
    fn stored_only_when_needed() {
        let conn = db::memory();
        let company = db::save_company(&conn, &db::Company { name: "Δ".into(), ..Default::default() }).unwrap();
        assert!(payments(&conn, company, Some("A")).unwrap().is_empty() && chosen(&conn, company, "7").unwrap().is_none());
        assert!(!exists(&conn).unwrap()); // η ανάγνωση δεν φτιάχνει πίνακες
        let mut p = Payment { notes: "σημείωση".into(), ..pay(0, "2026-01-02", true, 12.5, Some("7")) };
        save(&conn, company, &p).unwrap();
        choose(&conn, company, "7", Some("3")).unwrap();
        p.id = 1;
        assert_eq!(payments(&conn, company, Some("A")).unwrap(), [p.clone()]);
        p.amount = 20.0;
        save(&conn, company, &p).unwrap();
        remark(&conn, company, "7", "8").unwrap();
        assert_eq!(payments(&conn, company, Some("A")).unwrap(), [Payment { mark: Some("8".into()), ..p.clone() }]);
        assert_eq!(chosen(&conn, company, "8").unwrap().as_deref(), Some("3"));
        choose(&conn, company, "8", None).unwrap();
        assert!(chosen(&conn, company, "8").unwrap().is_none());
        assert!(save(&conn, company, &Payment { amount: 0.0, id: 0, ..p.clone() }).is_err());
        assert!(save_all(&conn, company, &[Payment { id: 0, ..p.clone() }, Payment { amount: 0.0, id: 0, ..p.clone() }]).is_err());
        assert_eq!(payments(&conn, company, None).unwrap().len(), 1); // όλες ή καμία
        assert!(delete(&conn, company + 1, 1).is_err());
        db::delete_company(&conn, company).unwrap(); // φεύγουν μαζί με την εταιρεία
        assert!(payments(&conn, company, Some("A")).unwrap().is_empty());
    }
}
