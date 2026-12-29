//! «myDATA λοιπά»: ό,τι έφεραν οι ανακτήσεις και δεν είναι ενεργό στα βιβλία (ο «κουβάς», mydata_archive), και η
//! ανάλυση ενός MARK. Μεταφορά των reports_history* και _mark_* του app.py: ίδιες κατηγορίες, ίδια κείμενα.

use std::collections::{BTreeSet, HashSet};

use roxmltree::Document;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::db::{self, sql};
use crate::mydata::{self, Endpoint, Record, Result, records, text};
use crate::names::{self, find};
use crate::{ArchiveCard, ArchiveRow, MarkLink, Node, Paper, document, ledger, money, type_name};

pub const CANCELLED: usize = 0;
const DUPLICATE: usize = 1;
const FOREIGN: usize = 2;
const MOVEMENT: usize = 3;
const POS: usize = 4;
const OTHER: usize = 5;
const REJECTION: usize = 6;
const EXPENSES_CLS: usize = 7;
const INCOME_CLS: usize = 8;
const ACTIVE_CLS: usize = 9;

/// Όνομα, περιγραφή, χρώμα (Tone).
pub const CATEGORIES: [(&str, &str, i32); 10] = [
    ("Ακυρωμένα παραστατικά", "Παραστατικά που ακυρώθηκαν στο myDATA, το καθένα με την πράξη ακύρωσής του", 8),
    ("Διπλές διαβιβάσεις (ίδιο UID)", "Το ίδιο παραστατικό διαβιβάστηκε ξανά με νέο MARK· στα βιβλία μετρά μόνο το νεότερο", 5),
    ("Παραστατικά άλλων ληπτών", "Με εκδότη εμάς, διαβιβασμένα από τον λήπτη για δικό του έξοδο (π.χ. 13.1)", 7),
    ("Παραστατικά διακίνησης", "Δελτία αποστολής — δεν χαρακτηρίζονται· με χρώμα όσα είναι άλλων ληπτών", 10),
    ("Αποδείξεις είσπραξης / επιστροφής POS", "Αποδεικτικά πληρωμής με κάρτα (8.4, 8.5) — δεν είναι έσοδο ή έξοδο, δεν χαρακτηρίζονται", 9),
    ("Λοιπά παραστατικά εκτός βιβλίων", "Παραστατικά του myDATA που δεν είναι στα βιβλία της εφαρμογής", 0),
    ("Απορρίψεις / αποκλίσεις", "Χαρακτηρισμοί με απόρριψη ή απόκλιση (transactionMode)", 8),
    ("Προηγούμενοι χαρακτηρισμοί εξόδων", "Χαρακτηρισμοί εξόδων που αντικαταστάθηκαν από νεότερους", 2),
    ("Προηγούμενοι χαρακτηρισμοί εσόδων", "Χαρακτηρισμοί εσόδων που αντικαταστάθηκαν από νεότερους", 1),
    (
        "Ισχύοντες χαρακτηρισμοί εκτός βιβλίων",
        "Τελευταίος χαρακτηρισμός παραστατικών που δεν είναι στα βιβλία — συνήθως προηγούμενης περιόδου που δεν έχει ανακτηθεί· με την ανάκτησή της περνούν στα βιβλία",
        6,
    ),
];

/// Χαρακτηρισμοί: μία γραμμή ανά παραστατικό, και τα ποσά διαδοχικών υποβολών δεν αθροίζονται.
pub fn grouped(category: usize) -> bool {
    category >= REJECTION
}

/// Εγγραφή του κουβά, χωρίς το XML.
#[derive(Clone, Default)]
pub struct Entry {
    pub kind: String,
    pub mark: String,
    /// Το παραστατικό που αφορά ένας χαρακτηρισμός ή μια ακύρωση.
    pub invoice: Option<String>,
    invoice_type: String,
    issuer: String,
    counterpart: String,
    pub amount: Option<f64>,
    /// Ο χαρακτηρισμός δεν έχει δική του ημερομηνία: παίρνει του παραστατικού του.
    pub date: String,
    ref_vat: String,
    ref_type: String,
    cancelled: bool,
    rejection: bool,
    in_books: bool,
    in_archive: bool,
    /// Ίδιο UID με άλλο MARK: το παραστατικό των βιβλίων ή νεότερη διαβίβαση στον κουβά.
    dup_of: Option<String>,
    /// Ο ενεργός χαρακτηρισμός είναι στα βιβλία, ή υπάρχει νεότερος στον κουβά.
    superseded: bool,
    pub category: usize,
    foreign: bool,
}

impl Entry {
    fn cls(&self) -> bool {
        self.kind.ends_with("_cls")
    }

    /// Το παραστατικό: το ίδιο, ή αυτό που αφορά.
    fn root(&self) -> &str {
        self.invoice.as_deref().unwrap_or(&self.mark)
    }
}

/// Νεότερα πρώτα· με `mark`, μόνο όσες έχουν αυτό το MARK.
fn entries(conn: &Connection, company: i64, mark: Option<&str>) -> Result<Vec<Entry>> {
    conn.prepare_cached(
        "SELECT a.kind, a.mark, a.invoice_mark, COALESCE(a.invoice_type, ''), COALESCE(a.issuer_vat, ''), COALESCE(a.counterpart_vat, ''), a.amount, \
         COALESCE(a.event_date, d.issue_date, ai.event_date, '') AS date, COALESCE(d.counterparty_vat, ai.issuer_vat, ''), COALESCE(d.invoice_type, ai.invoice_type, ''), \
         instr(unz(a.xml), 'cancelledByMark') > 0, instr(unz(a.xml), 'transactionMode>1<') + instr(unz(a.xml), 'transactionMode>2<') > 0, \
         d.id IS NOT NULL, ai.mark IS NOT NULL, \
         CAST(COALESCE((SELECT u.mark FROM documents u WHERE u.company_id = a.company_id AND u.uid = a.uid AND u.mark <> a.mark), \
          (SELECT MAX(CAST(n.mark AS INTEGER)) FROM mydata_archive n WHERE n.company_id = a.company_id AND n.kind = 'invoice' AND n.uid = a.uid \
           AND CAST(n.mark AS INTEGER) > CAST(a.mark AS INTEGER))) AS TEXT), \
         d.id IS NOT NULL OR EXISTS (SELECT 1 FROM mydata_archive n WHERE n.company_id = a.company_id AND n.kind = a.kind AND n.invoice_mark = a.invoice_mark \
          AND CAST(n.mark AS INTEGER) > CAST(a.mark AS INTEGER)) \
         FROM mydata_archive a LEFT JOIN documents d ON d.company_id = a.company_id AND d.mark = a.invoice_mark \
         LEFT JOIN mydata_archive ai ON ai.company_id = a.company_id AND ai.kind = 'invoice' AND ai.mark = a.invoice_mark \
         WHERE a.company_id = ?1 AND (?2 IS NULL OR a.mark = ?2) ORDER BY date DESC, a.mark DESC",
    )
    .and_then(|mut s| {
        s.query_map(params![company, mark], |r| {
            Ok(Entry {
                kind: r.get(0)?,
                mark: r.get(1)?,
                invoice: r.get(2)?,
                invoice_type: r.get(3)?,
                issuer: r.get(4)?,
                counterpart: r.get(5)?,
                amount: r.get(6)?,
                date: r.get(7)?,
                ref_vat: r.get(8)?,
                ref_type: r.get(9)?,
                cancelled: r.get(10)?,
                rejection: r.get(11)?,
                in_books: r.get(12)?,
                in_archive: r.get(13)?,
                dup_of: r.get(14)?,
                superseded: r.get(15)?,
                ..Default::default()
            })
        })?
        .collect()
    })
    .map_err(sql)
}

fn category(e: &Entry, cancelled: &HashSet<String>) -> usize {
    if e.kind == "cancel" || e.cls() && e.invoice.as_ref().is_some_and(|m| cancelled.contains(m)) {
        return CANCELLED;
    }
    if e.cls() {
        // Παραστατικό που δεν ανακτήθηκε: όλες οι υποβολές του μαζί με την ισχύουσα.
        return if !e.in_books && !e.in_archive {
            ACTIVE_CLS
        } else if e.kind == "expenses_cls" && e.rejection {
            REJECTION
        } else if !e.superseded {
            ACTIVE_CLS
        } else if e.kind == "expenses_cls" {
            EXPENSES_CLS
        } else {
            INCOME_CLS
        };
    }
    if e.cancelled || cancelled.contains(&e.mark) {
        CANCELLED
    } else if e.dup_of.is_some() {
        DUPLICATE
    } else if ["8.4", "8.5"].contains(&e.invoice_type.as_str()) {
        POS
    } else if e.invoice_type == "9.3" {
        MOVEMENT
    } else if e.foreign {
        FOREIGN
    } else {
        OTHER
    }
}

/// Εκδότης εμείς, λήπτης άλλος.
fn foreign(e: &Entry, own: &str) -> bool {
    e.kind == "invoice" && !own.is_empty() && e.issuer == own && !e.counterpart.is_empty() && e.counterpart != own
}

/// Όλος ο κουβάς μιας εταιρείας, με την κατηγορία κάθε εγγραφής.
pub fn load(conn: &Connection, company: i64, own: &str) -> Result<Vec<Entry>> {
    let mut all = entries(conn, company, None)?;
    let cancelled: HashSet<String> =
        all.iter().filter_map(|e| if e.kind == "cancel" { e.invoice.clone() } else { (e.kind == "invoice" && e.cancelled).then(|| e.mark.clone()) }).collect();
    for e in &mut all {
        e.foreign = foreign(e, own);
        e.category = category(e, &cancelled);
    }
    Ok(all)
}

/// Έτη του κουβά, νεότερο πρώτα.
pub fn years(all: &[Entry]) -> Vec<i32> {
    all.iter().filter_map(|e| e.date.get(..4)?.parse().ok()).collect::<BTreeSet<i32>>().into_iter().rev().collect()
}

/// Οι χαρακτηρισμοί δεν αθροίζονται: το ποσό είναι του παραστατικού.
pub fn total(rows: &[&Entry]) -> f64 {
    rows.iter().filter(|e| !e.cls()).filter_map(|e| e.amount).sum()
}

fn dmy(iso: &str) -> String {
    iso.get(..10).unwrap_or(iso).split('-').rev().collect::<Vec<_>>().join("/")
}

pub fn card(rows: &[&Entry], category: usize) -> ArchiveCard {
    let (label, text, tone) = CATEGORIES[category];
    let invoices = rows.iter().map(|e| e.root()).collect::<HashSet<_>>().len();
    let sum = if grouped(category) { 0.0 } else { total(rows) };
    let dates = || rows.iter().map(|e| e.date.as_str()).filter(|d| !d.is_empty());
    let dates = match (dates().min(), dates().max()) {
        (Some(a), Some(b)) if dmy(a) != dmy(b) => format!("{} – {}", dmy(a), dmy(b)),
        (Some(a), _) => dmy(a),
        _ => String::new(),
    };
    ArchiveCard {
        label: label.into(),
        text: text.into(),
        count: rows.len() as i32,
        documents: if grouped(category) || category == CANCELLED { invoices as i32 } else { 0 },
        amount: if sum != 0.0 { money(sum) + " €" } else { String::new() }.into(),
        dates: dates.into(),
        tone,
    }
}

const KINDS: [(&str, &str); 4] =
    [("invoice", "Παραστατικό"), ("expenses_cls", "Χαρακτηρισμός εξόδων"), ("income_cls", "Χαρακτηρισμός εσόδων"), ("cancel", "Ακύρωση")];

fn kind_name(kind: &str) -> &'static str {
    find(&KINDS, kind).unwrap_or("Εγγραφή")
}

/// Οι γραμμές μιας κατηγορίας, και πόσα παραστατικά ή εγγραφές είναι.
pub fn table(rows: &[&Entry], category: usize, name: impl Fn(&str) -> String) -> (Vec<ArchiveRow>, usize) {
    let party = |vat: &str| if vat.is_empty() { String::new() } else { Some(name(vat)).filter(|n| !n.is_empty()).unwrap_or("—".into()) };
    let plain = |e: &Entry| ArchiveRow {
        date: dmy(&e.date).into(),
        mark: e.mark.as_str().into(),
        r#type: type_name(&e.invoice_type).into(),
        issuer: party(&e.issuer).into(),
        issuer_vat: e.issuer.as_str().into(),
        receiver: party(&e.counterpart).into(),
        receiver_vat: e.counterpart.as_str().into(),
        amount: e.amount.map(money).unwrap_or_default().into(),
        ..Default::default()
    };
    // Ένα στοιχείο ανά παραστατικό, με τη σειρά που εμφανίζεται πρώτη φορά.
    let mut roots: Vec<(&str, Vec<&Entry>)> = vec![];
    if grouped(category) || category == CANCELLED {
        let mut place = std::collections::HashMap::new();
        for e in rows {
            let i = *place.entry(e.root()).or_insert_with(|| {
                roots.push((e.root(), vec![]));
                roots.len() - 1
            });
            roots[i].1.push(e);
        }
    }
    if grouped(category) {
        let group = |(mark, of): &(&str, Vec<&Entry>)| ArchiveRow {
            date: dmy(&of[0].date).into(),
            mark: (*mark).into(),
            tag: if of[0].in_books { "βιβλία" } else { "" }.into(),
            tone: 1,
            r#type: type_name(&of[0].ref_type).into(),
            issuer: party(&of[0].ref_vat).into(),
            issuer_vat: of[0].ref_vat.as_str().into(),
            amount: of.len().to_string().into(),
            ..Default::default()
        };
        return (roots.iter().map(group).collect(), roots.len());
    }
    if category != CANCELLED {
        let line = |e: &&Entry| {
            let (tag, tone) = match &e.dup_of {
                Some(other) if category == DUPLICATE => (format!("διπλό του {other}"), 5),
                _ if category == MOVEMENT && e.foreign => ("άλλου λήπτη".into(), 7),
                _ => Default::default(),
            };
            ArchiveRow { tag: tag.into(), tone, tinted: category == MOVEMENT && e.foreign, ..plain(e) }
        };
        return (rows.iter().map(line).collect(), rows.len());
    }
    // Δέντρο: ρίζα το παραστατικό που ακυρώνεται, παιδιά οι πράξεις ακύρωσης και οι χαρακτηρισμοί του.
    // Νεότερα παραστατικά πρώτα, όποτε κι αν ακυρώθηκαν.
    roots.sort_by_cached_key(|(_, of)| std::cmp::Reverse(of.iter().find(|e| e.kind == "invoice").unwrap_or(&of[0]).date.clone()));
    let mut out = vec![];
    for (mark, of) in &mut roots {
        let root = of.iter().position(|e| e.kind == "invoice").map(|i| of.remove(i));
        out.push(ArchiveRow {
            tag: "ακυρωμένο".into(),
            tone: 8,
            missing: root.is_none(),
            ..root.map(plain).unwrap_or(ArchiveRow { date: "—".into(), mark: (*mark).into(), ..Default::default() })
        });
        of.sort_by_key(|e| (e.kind != "cancel", &e.mark));
        out.extend(of.iter().map(|e| ArchiveRow {
            child: true,
            date: if e.date.is_empty() { "—".into() } else { dmy(&e.date).into() },
            mark: e.mark.as_str().into(),
            tag: match e.kind.as_str() {
                "cancel" => "πράξη ακύρωσης",
                "expenses_cls" => "χαρακτηρισμός εξόδων",
                _ => "χαρακτηρισμός εσόδων",
            }
            .into(),
            tone: if e.kind == "cancel" { 8 } else { 6 },
            amount: if e.cls() { e.amount.map(money).unwrap_or_default() } else { String::new() }.into(),
            ..Default::default()
        }));
    }
    (out, roots.len())
}

// ---- Ανάλυση ενός MARK ----

/// Εγγραφή από τα βιβλία ή τον κουβά, με το XML της.
struct Found {
    books: bool,
    kind: String,
    mark: String,
    invoice: Option<String>,
    date: String,
    /// Κενό: χαρακτηρισμός των βιβλίων που δεν ήρθε ως χωριστή υποβολή.
    xml: String,
}

const DOC_CLS: &str = "CASE WHEN unz(cls_xml) LIKE '%incomeInvoiceClassification%' THEN 'income_cls' ELSE 'expenses_cls' END";

/// Ό,τι έχουμε με αυτό το MARK· πρώτα το παραστατικό.
fn found(conn: &Connection, company: i64, mark: &str) -> Result<Vec<Found>> {
    let read = |query: &str| -> Result<Vec<Found>> {
        conn.prepare_cached(query)
            .and_then(|mut s| {
                s.query_map(params![company, mark], |r| {
                    Ok(Found { books: r.get(0)?, kind: r.get(1)?, mark: r.get(2)?, invoice: r.get(3)?, date: r.get(4)?, xml: r.get(5)? })
                })?
                .collect()
            })
            .map_err(sql)
    };
    let mut all = read(&format!(
        "SELECT 1, 'invoice', mark, NULL, COALESCE(issue_date, ''), unz(raw_xml) FROM documents WHERE company_id = ?1 AND mark = ?2 AND COALESCE(raw_xml, '') <> '' \
         UNION ALL SELECT 1, {DOC_CLS}, classification_mark, mark, '', unz(cls_xml) FROM documents WHERE company_id = ?1 AND classification_mark = ?2 AND COALESCE(cls_xml, '') <> '' \
         UNION ALL SELECT 0, kind, mark, invoice_mark, COALESCE(event_date, ''), unz(xml) FROM mydata_archive WHERE company_id = ?1 AND mark = ?2"
    ))?;
    if !all.iter().any(|f| f.kind.ends_with("_cls")) {
        all.extend(read("SELECT 1, CASE kind WHEN 'income' THEN 'income_cls' ELSE 'expenses_cls' END, ?2, mark, '', '' FROM documents WHERE company_id = ?1 AND classification_mark = ?2")?);
    }
    all.sort_by_key(|f| f.kind != "invoice");
    Ok(all)
}

/// Βασικά στοιχεία ενός παραστατικού.
#[derive(Default)]
struct Facts {
    uid: String,
    cancelled_by: String,
    date: String,
    kind: String,
    number: String,
    issuer: String,
    counterpart: String,
    amounts: [f64; 3],
    correlated: Vec<String>,
}

fn facts(xml: &str) -> Facts {
    let Ok(doc) = Document::parse(xml) else { return Facts::default() };
    let get = |path: &[&str]| text(doc.root_element(), path);
    let or_dash = |s: String| if s.is_empty() { "—".into() } else { s };
    Facts {
        uid: get(&["uid"]),
        cancelled_by: get(&["cancelledByMark"]),
        date: get(&["invoiceHeader", "issueDate"]),
        kind: get(&["invoiceHeader", "invoiceType"]),
        number: format!("{} / {}", or_dash(get(&["invoiceHeader", "series"])), or_dash(get(&["invoiceHeader", "aa"]))),
        issuer: get(&["issuer", "vatNumber"]),
        counterpart: get(&["counterpart", "vatNumber"]),
        amounts: ["totalNetValue", "totalVatAmount", "totalGrossValue"].map(|t| get(&["invoiceSummary", t]).parse().unwrap_or(0.0)),
        correlated: doc
            .descendants()
            .filter(|n| ["correlatedInvoices", "multipleConnectedMarks"].contains(&n.tag_name().name()))
            .filter_map(|n| n.text())
            .map(|t| t.trim().to_string())
            .collect(),
    }
}

struct Status {
    label: String,
    tone: i32,
    why: String,
}

fn state(label: impl Into<String>, tone: i32, why: impl Into<String>) -> Status {
    Status { label: label.into(), tone, why: why.into() }
}

fn marks(conn: &Connection, query: &str, company: i64, key: &str) -> Result<Vec<String>> {
    conn.prepare_cached(query).and_then(|mut s| s.query_map(params![company, key], |r| r.get(0))?.collect()).map_err(sql)
}

const CANCELS: &str = "SELECT mark FROM mydata_archive WHERE company_id = ? AND kind = 'cancel' AND invoice_mark = ?";

fn status(conn: &Connection, company: i64, f: &Found, own: &str) -> Result<Status> {
    let invoice = f.invoice.as_deref().unwrap_or(&f.mark);
    if f.kind == "cancel" {
        let on = if f.date.is_empty() { String::new() } else { format!(" από {}", dmy(&f.date)) };
        return Ok(state("Πράξη ακύρωσης", 8, format!("Ακυρώνει το παραστατικό {invoice}{on}")));
    }
    let doc: Option<(String, String, String)> = conn
        .query_row("SELECT kind, status, COALESCE(classification_mark, '') FROM documents WHERE company_id = ? AND mark = ?", params![company, invoice], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()
        .map_err(sql)?;
    match &doc {
        Some((kind, status, _)) if f.kind == "invoice" && f.books => {
            let why = match status.as_str() {
                "unclassified" => "Αχαρακτήριστο — περιμένει χαρακτηρισμό",
                "classified" if kind == "income" => "Χαρακτηρισμένο",
                "classified" => "Χαρακτηρισμένο τοπικά — δεν έχει σταλεί ακόμα στο myDATA",
                "sent" => "Ο χαρακτηρισμός στάλθηκε — αναμένεται επιβεβαίωση από την επόμενη ανάκτηση",
                "confirmed" => "Ολοκληρωμένο — χαρακτηρισμένο στο myDATA",
                _ => "",
            };
            return Ok(state(format!("Ενεργό στο βιβλίο {}", if kind == "income" { "εσόδων" } else { "εξόδων" }), 1, why));
        }
        Some((.., active)) if f.kind != "invoice" && *active == f.mark => {
            let why = if f.mark == invoice { "Ενσωματωμένος στο ίδιο το παραστατικό" } else { "Ο τρέχων χαρακτηρισμός του παραστατικού στα βιβλία" };
            return Ok(state("Ισχύει — στα βιβλία", 1, why));
        }
        _ => {}
    }
    let Some(mut e) = entries(conn, company, Some(&f.mark))?.into_iter().next() else { return Ok(state("Άγνωστο", 0, "")) };
    e.foreign = foreign(&e, own);
    let mut cancelled = !marks(conn, CANCELS, company, invoice)?.is_empty();
    if f.kind != "invoice" && !cancelled {
        cancelled = found(conn, company, invoice)?.first().is_some_and(|i| i.kind == "invoice" && !facts(&i.xml).cancelled_by.is_empty());
    }
    let cancelled = cancelled.then(|| invoice.to_string()).into_iter().collect();
    Ok(match (f.kind == "invoice", category(&e, &cancelled)) {
        (true, CANCELLED) => state("Ακυρωμένο", 8, "Ακυρώθηκε στο myDATA — δεν μετρά πουθενά"),
        (true, DUPLICATE) => state(
            "Αντικαταστάθηκε",
            5,
            format!("Ίδιο UID με το MARK {}: κατά τις προδιαγραφές του myDATA ισχύει η τελευταία διαβίβαση και η προηγούμενη ακυρώνεται", e.dup_of.unwrap_or_default()),
        ),
        (true, MOVEMENT) => state("Παραστατικό διακίνησης", 3, "Δελτίο αποστολής — δεν χαρακτηρίζεται, εκτός βιβλίων"),
        (true, FOREIGN) => state("Άλλου λήπτη", 3, "Εκδότης εμείς, διαβιβάστηκε από τον λήπτη για δικό του έξοδο"),
        (true, _) => state("Εκτός βιβλίων", 5, "Ήρθε από το myDATA αλλά δεν είναι στα βιβλία — π.χ. εκτός διαστήματος ανάκτησης"),
        (false, CANCELLED) => state("Χαρακτηρισμός ακυρωμένου", 8, "Το παραστατικό του ακυρώθηκε"),
        (false, REJECTION) => state("Απόρριψη / απόκλιση", 5, "Υποβολή με transactionMode"),
        (false, ACTIVE_CLS) => state("Ισχύει — εκτός βιβλίων", 3, "Τελευταίος χαρακτηρισμός παραστατικού που δεν είναι στα βιβλία"),
        (false, _) => state("Αντικαταστάθηκε", 0, "Υπάρχει νεότερος χαρακτηρισμός του παραστατικού"),
    })
}

/// Όλα για ένα MARK: τι είναι, πού στέκεται, με τι συνδέεται, και κάθε στοιχείο του.
#[derive(Default)]
pub struct Analysis {
    pub kind: String,
    pub state: String,
    pub tone: i32,
    pub why: String,
    /// Από πού ήρθε και πότε.
    pub seen: String,
    /// Το παραστατικό του: MARK, αν είναι στα βιβλία, αν λείπει.
    pub invoice: String,
    pub in_books: bool,
    pub missing: bool,
    /// Παραστατικό: όπως θα ήταν τυπωμένο.
    pub paper: Option<Paper>,
    pub income: bool,
    pub nodes: Vec<Node>,
    /// Διπλή διαβίβαση: η έγκυρη, δίπλα της.
    pub valid: Option<(String, Vec<Node>)>,
    pub links: Vec<MarkLink>,
    pub xml: String,
    pub uid: String,
}

fn group(label: impl Into<String>, tone: i32) -> Node {
    Node { depth: 0, label: label.into().into(), tone, ..Default::default() }
}

fn leaf(label: impl Into<String>, value: impl Into<String>) -> Node {
    Node { depth: 1, label: label.into().into(), value: value.into().into(), ..Default::default() }
}

fn entry(label: String, kind: &str, category: &str, amount: Option<f64>) -> Node {
    let coded = |names, code: &str| find(names, code).map_or(code.to_string(), |n| format!("{code} · {n}"));
    let parts = [coded(names::CLS_CATEGORIES, category), coded(names::CLS_TYPES, kind), amount.map(|a| money(a) + " €").unwrap_or_default()];
    leaf(label, parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" / "))
}

fn scope(line: Option<&str>) -> String {
    line.filter(|l| !l.is_empty()).map_or("Ανά παραστατικό".into(), |l| format!("Γραμμή {l}"))
}

fn mode_name(mode: &str) -> &'static str {
    match mode {
        "1" => "Απόρριψη — ο λήπτης απέρριψε το παραστατικό",
        "cancel" => "Ακύρωση",
        _ => "Απόκλιση — ο λήπτης δήλωσε απόκλιση στα ποσά",
    }
}

/// Χαρακτηρισμοί όπως τους κρατά η βάση (cls_json).
fn stored(cls: &str) -> Vec<Node> {
    let all: Vec<Value> = serde_json::from_str(cls).unwrap_or_default();
    let get = |e: &Value, k: &str| e[k].as_str().unwrap_or_default().to_string();
    all.iter()
        .map(|e| {
            let line = scope(e["line"].as_i64().map(|l| l.to_string()).as_deref());
            match get(e, "transaction_mode") {
                m if m.is_empty() => entry(line, &get(e, "type"), &get(e, "category"), e["amount"].as_f64()),
                m => leaf(line, mode_name(&m)),
            }
        })
        .collect()
}

/// Χαρακτηρισμοί μιας υποβολής (cls_xml).
fn submitted(xml: &str) -> Vec<Node> {
    let Ok(doc) = Document::parse(xml) else { return vec![] };
    let mode = text(doc.root_element(), &["transactionMode"]);
    let mode = ["1", "2"].contains(&mode.as_str()).then(|| leaf("Είδος συναλλαγής", mode_name(&mode)));
    let data = doc.descendants().filter(|n| n.tag_name().name().ends_with("ClassificationDetailData"));
    let lines = data.map(|n| {
        let line = n.parent().map(|p| text(p, &["lineNumber"]));
        entry(scope(line.as_deref()), &text(n, &["classificationType"]), &text(n, &["classificationCategory"]), text(n, &["amount"]).parse().ok())
    });
    mode.into_iter().chain(lines).collect()
}

/// Σημειώνει κάθε τιμή που δεν υπάρχει, στην ίδια θέση, στο άλλο δέντρο.
fn differ(nodes: &mut [Node], other: &[Node]) {
    fn paths(nodes: &[Node]) -> Vec<String> {
        let mut at: Vec<&str> = vec![];
        nodes
            .iter()
            .map(|n| {
                at.truncate(n.depth as usize);
                at.push(&n.label);
                format!("{}={}", at.join("/"), n.value)
            })
            .collect()
    }
    let have: HashSet<String> = paths(other).into_iter().collect();
    let own = paths(nodes);
    for (i, path) in own.iter().enumerate() {
        let group = nodes.get(i + 1).is_some_and(|n| n.depth > nodes[i].depth);
        nodes[i].diff = !group && !have.contains(path);
    }
}

fn number(mark: &str) -> u64 {
    mark.parse().unwrap_or(0)
}

pub fn analysis(conn: &Connection, company: i64, own: &str, mark: &str) -> Result<Analysis> {
    let recs = found(conn, company, mark)?;
    let rec = recs.first();
    let kind = rec.map_or("invoice", |r| r.kind.as_str());
    let invoice = rec.and_then(|r| r.invoice.as_deref()).unwrap_or(mark).to_string();
    let other = if kind == "invoice" { vec![] } else { found(conn, company, &invoice)? };
    let source = if kind == "invoice" { rec } else { other.first().filter(|r| r.kind == "invoice") };
    let f = source.map(|r| facts(&r.xml)).unwrap_or_default();
    let name = |vat: &str| Some(db::party_name(conn, vat)).filter(|n| !n.is_empty());
    let named = |vat: &str| if vat.is_empty() { "—".into() } else { name(vat).map_or(vat.to_string(), |n| format!("{n} · ΑΦΜ {vat}")) };
    let doc: Option<(String, String)> = conn
        .query_row("SELECT COALESCE(cls_json, ''), COALESCE(classification_mark, '') FROM documents WHERE company_id = ? AND mark = ?", params![company, invoice], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()
        .map_err(sql)?;
    // Δέντρο του XML· στα ΑΦΜ χωρίς επωνυμία (τα ελληνικά) μπαίνει από τους συναλλασσομένους.
    let tree = |xml: &str| -> Vec<Node> { document::tree(xml) };
    let naming = |mut nodes: Vec<Node>| {
        for n in nodes.iter_mut().filter(|n| n.label == "ΑΦΜ") {
            if let Some(name) = name(&n.value) {
                n.value = format!("{} · {name}", n.value).into();
            }
        }
        nodes
    };
    let about = || {
        let mut all = vec![
            leaf("Έκδοση", dmy(&f.date)),
            leaf("Τύπος", type_name(&f.kind)),
            leaf("Σειρά / Α/Α", f.number.as_str()),
            leaf("Εκδότης", named(&f.issuer)),
            leaf("Λήπτης", named(&f.counterpart)),
        ];
        all.extend(["Καθαρή αξία", "ΦΠΑ", "Σύνολο"].iter().zip(f.amounts).map(|(l, v)| leaf(*l, money(v) + " €")));
        all.push(leaf("UID", if f.uid.is_empty() { "—" } else { &f.uid }));
        all
    };

    let mut a = Analysis { kind: kind_name(kind).into(), in_books: doc.is_some(), invoice: invoice.clone(), missing: source.is_none(), ..Default::default() };
    let Some(rec) = rec else {
        a.state = "Δεν έχει ανακτηθεί".into();
        a.why = "Εκδόθηκε εκτός διαστήματος ανάκτησης, ή δεν αφορά την εταιρεία.".into();
        a.nodes.push(leaf("Παραστατικό", "Πάτησε «Λήψη παραστατικού από το myDATA» για να δεις τα στοιχεία του."));
        return Ok(a);
    };
    let now = status(conn, company, rec, own)?;
    (a.state, a.tone, a.why) = (now.label, now.tone, now.why);
    a.seen = conn
        .query_row("SELECT COALESCE(endpoint, ''), COALESCE(first_seen, ''), COALESCE(last_seen, '') FROM mydata_archive WHERE company_id = ? AND kind = ? AND mark = ?", params![company, rec.kind, mark], |r| {
            let (endpoint, first, last): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            let (first, last) = (dmy(&first), dmy(&last));
            let mut parts = vec![];
            if !endpoint.is_empty() {
                parts.push(format!("Από {endpoint}"));
            }
            parts.push(format!("πρώτη λήψη {first}"));
            if last != first {
                parts.push(format!("τελευταία {last}"));
            }
            Ok(parts.join(" · "))
        })
        .optional()
        .map_err(sql)?
        .unwrap_or_default();

    match kind {
        "invoice" => {
            // Εκτός βιβλίων: όσοι είναι μέσα στο παραστατικό, αλλιώς η νεότερη υποβολή του.
            let (cls, cls_mark) = match &doc {
                Some(doc) => doc.clone(),
                None => {
                    let newest = "SELECT mark, unz(xml) FROM mydata_archive WHERE company_id = ? AND kind IN ('expenses_cls', 'income_cls') AND invoice_mark = ? \
                                  ORDER BY CAST(mark AS INTEGER) DESC LIMIT 1";
                    let (cls, by) = match mydata::classifications(&rec.xml) {
                        own if !own.is_empty() => (own, mark.to_string()),
                        _ => conn
                            .query_row(newest, params![company, mark], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                            .optional()
                            .map_err(sql)?
                            .map(|(by, xml)| (mydata::classifications(&xml), by))
                            .unwrap_or_default(),
                    };
                    (Value::from(cls).to_string(), by)
                }
            };
            if let Ok(mut p) = document::paper_split(&rec.xml, &cls, own, |vat| db::party_name(conn, vat), " · ") {
                if let Some(code) = ledger::chosen(conn, company, mark)? {
                    document::choose_method(&mut p, &code);
                }
                p.cls_origin = if cls_mark == mark { "ενσωματωμένος στο παραστατικό" } else { "" }.into();
                p.cls_mark = cls_mark.into();
                a.income = !own.is_empty() && f.issuer == own;
                a.paper = Some(p);
            }
        }
        "cancel" => {
            a.nodes.push(group("Ακύρωση", 8));
            a.nodes.push(leaf(dmy(&rec.date), format!("Ακυρώθηκε το παραστατικό {invoice}. Δεν μετρά σε κανένα βιβλίο ή δήλωση.")));
        }
        _ => {
            let of = if rec.xml.is_empty() { stored(doc.as_ref().map_or("", |d| &d.0)) } else { submitted(&rec.xml) };
            a.nodes.push(group(if rec.xml.is_empty() { "Όπως είναι στα βιβλία (χωρίς XML από το myDATA)" } else { kind_name(kind) }, 6));
            a.nodes.extend(if of.is_empty() { vec![leaf("Χωρίς εγγραφές χαρακτηρισμού", "—")] } else { of });
        }
    }
    if kind != "invoice" {
        a.nodes.push(group(format!("Αφορά το παραστατικό {invoice}"), 4));
        a.nodes.extend(if source.is_some() { about() } else { vec![leaf("Δεν έχει ανακτηθεί", "Εκδόθηκε εκτός διαστήματος ανάκτησης")] });
    }
    a.xml = if rec.xml.is_empty() { source.map(|s| s.xml.clone()).unwrap_or_default() } else { rec.xml.clone() };
    let mut whole = tree(&a.xml);

    // Διπλή διαβίβαση: η έγκυρη είναι των βιβλίων, αλλιώς η νεότερη του κουβά.
    if kind == "invoice" && !rec.books && !f.uid.is_empty() {
        let valid: Option<(String, String, bool)> = conn
            .query_row(
                "SELECT mark, unz(xml), books FROM (SELECT mark, raw_xml AS xml, 1 AS books FROM documents WHERE company_id = ?1 AND uid = ?2 AND mark <> ?3 UNION ALL \
                 SELECT mark, xml, 0 FROM mydata_archive WHERE company_id = ?1 AND kind = 'invoice' AND uid = ?2 AND CAST(mark AS INTEGER) > CAST(?3 AS INTEGER)) \
                 ORDER BY books DESC, CAST(mark AS INTEGER) DESC LIMIT 1",
                params![company, f.uid, mark],
                |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get(2)?)),
            )
            .optional()
            .map_err(sql)?;
        if let Some((other, xml, books)) = valid {
            let mut theirs = tree(&xml);
            differ(&mut theirs, &whole);
            differ(&mut whole, &theirs);
            a.uid = f.uid.clone();
            a.valid = Some((format!("Έγκυρο · {other}{}", if books { " (στα βιβλία)" } else { "" }), naming(theirs)));
        }
    }
    if kind == "invoice" {
        a.nodes = naming(whole);
    } else if !whole.is_empty() {
        let of = if rec.xml.is_empty() { format!(" — του παραστατικού {invoice}") } else { String::new() };
        a.nodes.push(Node { depth: -1, ..group(format!("Όλα τα στοιχεία XML{of}"), 0) });
        a.nodes.extend(naming(whole));
    }

    // Τα δικά μας στοιχεία παίρνουν το χρώμα της ομάδας τους· του XML το έχουν ήδη.
    let mut tone = 0;
    for n in a.nodes.iter_mut().take_while(|n| n.depth >= 0) {
        if n.depth == 0 {
            tone = n.tone;
        } else if n.tone == 0 {
            n.tone = tone;
        }
    }

    // Διασυνδέσεις: παραστατικό, χαρακτηρισμοί, ακυρώσεις, ίδιο UID, συσχετιζόμενα και προς τις δύο κατευθύνσεις.
    let mut links: Vec<(String, &str)> = vec![];
    let mut add = |marks: Vec<String>, how: &'static str| {
        for m in marks {
            if !m.is_empty() && !links.iter().any(|(x, _)| *x == m) {
                links.push((m, how));
            }
        }
    };
    add(vec![invoice.clone()], "Παραστατικό");
    let cls = "SELECT mark FROM mydata_archive WHERE company_id = ?1 AND kind IN ('expenses_cls', 'income_cls') AND invoice_mark = ?2 \
               UNION SELECT classification_mark FROM documents WHERE company_id = ?1 AND mark = ?2 AND COALESCE(classification_mark, '') <> ''";
    add(marks(conn, cls, company, &invoice)?, "Χαρακτηρισμός");
    add(marks(conn, CANCELS, company, &invoice)?, "Ακύρωση");
    add(vec![f.cancelled_by.clone()], "Ακύρωση");
    if !f.uid.is_empty() {
        let same = "SELECT mark FROM documents WHERE company_id = ?1 AND uid = ?2 UNION SELECT mark FROM mydata_archive WHERE company_id = ?1 AND kind = 'invoice' AND uid = ?2";
        add(marks(conn, same, company, &f.uid)?, "Ίδιο UID");
    }
    add(f.correlated.clone(), "Συσχετιζόμενο");
    let tagged = |col: &str| format!("mark <> ?2 AND (instr(unz({col}), 'correlatedInvoices>' || ?2 || '<') OR instr(unz({col}), 'multipleConnectedMarks>' || ?2 || '<'))");
    let refs = format!(
        "SELECT mark FROM documents WHERE company_id = ?1 AND COALESCE(raw_xml, '') <> '' AND {} UNION SELECT mark FROM mydata_archive WHERE company_id = ?1 AND kind = 'invoice' AND {}",
        tagged("raw_xml"),
        tagged("xml")
    );
    add(marks(conn, &refs, company, &invoice)?, "Το αναφέρει");
    add(vec![mark.to_string()], kind_name(kind));
    links.sort_by_key(|(m, _)| std::cmp::Reverse(number(m)));
    for (m, how) in links {
        let of = found(conn, company, &m)?;
        let state = match of.first() {
            Some(r) => status(conn, company, r, own)?,
            None => state("Δεν έχει ανακτηθεί", 0, ""),
        };
        let kind = of.first().map_or("Παραστατικό", |r| kind_name(&r.kind));
        let detail = of.first().filter(|r| r.kind == "invoice").map(|r| facts(&r.xml)).map(|f| format!("{} · {}", type_name(&f.kind), f.number)).unwrap_or_default();
        a.links.push(MarkLink {
            here: m == mark,
            how: if kind.starts_with(how) { kind.into() } else { format!("{how} · {kind}") }.into(),
            mark: m.into(),
            detail: detail.into(),
            state: state.label.into(),
            tone: state.tone,
        });
    }
    Ok(a)
}

/// Ό,τι έχει το myDATA με αυτό το MARK, ακόμα κι εκτός διαστήματος ανάκτησης: mark = MARK−1 και maxMark = MARK φέρνουν
/// μόνο αυτό (myDATA API v1.0.9, σελ. 16).
pub fn lookup(mut get: impl FnMut(Endpoint, &[(&str, String)]) -> Result<String>, mark: &str) -> Result<Vec<Record>> {
    let before = mark.parse::<u64>().ok().and_then(|m| m.checked_sub(1)).ok_or("Το MARK είναι αριθμός.")?;
    for endpoint in [Endpoint::RequestTransmittedDocs, Endpoint::RequestDocs] {
        let page = get(endpoint, &[("mark", before.to_string()), ("maxMark", mark.to_string())])?;
        let all: Vec<_> = records(&page, Some(endpoint))?.into_iter().filter(|r| r.mark == mark).collect();
        if !all.is_empty() {
            return Ok(all);
        }
    }
    Ok(vec![])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Company;

    fn invoice(mark: u32, uid: &str, kind: &str, issuer: &str, to: &str, extra: &str) -> String {
        format!(
            "<invoice><uid>{uid}</uid><mark>{mark}</mark>{extra}<issuer><vatNumber>{issuer}</vatNumber></issuer><counterpart><vatNumber>{to}</vatNumber></counterpart><invoiceHeader>\
             <issueDate>2026-01-1{}</issueDate><invoiceType>{kind}</invoiceType></invoiceHeader><invoiceSummary><totalGrossValue>{mark}</totalGrossValue></invoiceSummary></invoice>",
            mark % 10
        )
    }

    fn cls(mark: u32, of: u32, mode: &str) -> String {
        format!("<expensesInvoiceClassification><invoiceMark>{of}</invoiceMark><classificationMark>{mark}</classificationMark>{mode}</expensesInvoiceClassification>")
    }

    #[test]
    fn sorts_the_leftovers() {
        let own = "123456789";
        let mut conn = db::memory();
        let id = db::save_company(&conn, &Company { name: "Δ".into(), vat: own.into(), ..Default::default() }).unwrap();
        let page = [
            invoice(1, "A", "1.1", "A", own, ""),
            "<cancelledInvoice><invoiceMark>1</invoiceMark><cancellationMark>2</cancellationMark><cancellationDate>2025-12-30</cancellationDate></cancelledInvoice>".into(),
            cls(3, 1, ""),
            invoice(11, "B", "1.1", "A", own, ""),
            invoice(12, "B", "1.1", "A", own, ""),
            invoice(20, "C", "13.1", own, "B", ""),
            invoice(30, "D", "9.3", own, "B", ""),
            invoice(40, "E", "8.4", own, "", ""),
            cls(50, 12, "<transactionMode>1</transactionMode>"),
            cls(51, 12, ""),
            cls(52, 12, ""),
            cls(60, 99, ""),
        ]
        .concat();
        db::keep(&mut conn, id, &records(&format!("<r>{page}</r>"), None).unwrap()).unwrap();

        let all = load(&conn, id, own).unwrap();
        let of = |c: usize| all.iter().filter(|e| e.category == c).collect::<Vec<_>>();
        assert_eq!((0..10).map(|c| of(c).len()).collect::<Vec<_>>(), [3, 1, 1, 1, 1, 1, 1, 1, 0, 2]);
        assert_eq!(years(&all), [2026, 2025]);
        let c = card(&of(CANCELLED), CANCELLED);
        assert_eq!((c.count, c.documents, c.amount.as_str(), c.dates.as_str()), (3, 1, "1,00 €", "30/12/2025 – 11/01/2026"));
        let (rows, n) = table(&of(CANCELLED), CANCELLED, |_| String::new());
        assert_eq!((n, rows.iter().map(|r| (r.mark.to_string(), r.child)).collect::<Vec<_>>()), (1, vec![("1".into(), false), ("2".into(), true), ("3".into(), true)]));

        // Νεότερο παραστατικό πρώτο, κι ας ακυρώθηκε νωρίτερα.
        let e = |kind: &str, mark: &str, of: Option<&str>, date: &str| Entry { kind: kind.into(), mark: mark.into(), invoice: of.map(Into::into), date: date.into(), ..Default::default() };
        let mixed = [e("cancel", "9", Some("5"), "2026-06-01"), e("cancel", "8", Some("7"), "2026-03-02"), e("invoice", "7", None, "2026-03-01"), e("invoice", "5", None, "2026-01-01")];
        let (rows, _) = table(&mixed.iter().collect::<Vec<_>>(), CANCELLED, |_| String::new());
        assert_eq!(rows.iter().map(|r| r.mark.to_string()).collect::<Vec<_>>(), ["7", "8", "5", "9"]);

        // Παραστατικό εκτός βιβλίων: ο χαρακτηρισμός του από τη χωριστή, νεότερη υποβολή.
        let p = analysis(&conn, id, own, "12").unwrap().paper.unwrap();
        assert_eq!((p.cls_mark.as_str(), p.date.as_str(), p.receiver.own), ("52", "12/01/2026", true));
        assert_eq!(mydata::classifications("<i><d><lineNumber>2</lineNumber><incomeClassification><amount>5</amount></incomeClassification></d></i>")[0]["line"], 2);
        // Διπλή διαβίβαση: δίπλα στην έγκυρη, με σημειωμένα όσα διαφέρουν.
        let a = analysis(&conn, id, own, "11").unwrap();
        let (valid, nodes) = a.valid.unwrap();
        assert_eq!((a.state.as_str(), valid.as_str()), ("Αντικαταστάθηκε", "Έγκυρο · 12"));
        assert_eq!(nodes.iter().filter(|n| n.diff).map(|n| n.value.as_str()).collect::<Vec<_>>(), ["12", "2026-01-12", "12"]);
        // Παραστατικό που δεν έχει έρθει, και η αναζήτησή του με το μοναδικό MARK στο διάστημα.
        assert!(analysis(&conn, id, own, "99").unwrap().missing && analysis(&conn, id, own, "60").unwrap().missing);
        let found = lookup(
            |ep, params| {
                assert_eq!(params, [("mark", "98".to_string()), ("maxMark", "99".to_string())]);
                Ok(format!("<r>{}</r>", if ep == Endpoint::RequestDocs { invoice(99, "F", "1.1", "A", own, "") + &cls(100, 99, "") } else { String::new() }))
            },
            "99",
        );
        db::keep(&mut conn, id, &found.unwrap()).unwrap();
        let a = analysis(&conn, id, own, "60").unwrap();
        assert!(!a.missing && a.links.iter().map(|l| l.mark.as_str()).eq(["99", "60"]) && a.state == "Ισχύει — εκτός βιβλίων", "{}", a.state);
    }

    /// Τροφοδοτείται από το tests/archive.py: κάρτες, πίνακες και ανάλυση κάθε MARK του κουβά σε JSON.
    #[test]
    #[ignore]
    fn compat_archive() {
        use serde_json::json;
        use slint::SharedString;
        let out = std::env::var("COMPAT_OUT").expect("τρέξε το μέσω tests/archive.py");
        let conn = db::open(&db::default_path()).unwrap();
        let s = SharedString::as_str;
        let mut dump = serde_json::Map::new();
        for company in db::companies(&conn).unwrap() {
            let (id, own) = (company.id, company.vat.as_str());
            let all = load(&conn, id, own).unwrap();
            for year in std::iter::once(0).chain(years(&all)) {
                let shown: Vec<_> = all.iter().filter(|e| year == 0 || e.date.starts_with(&year.to_string())).collect();
                let of = |c| shown.iter().filter(|e| e.category == c).copied().collect::<Vec<_>>();
                let cards: Vec<_> = (0..CATEGORIES.len()).map(|c| card(&of(c), c)).map(|c| json!([s(&c.label), s(&c.text), c.count, c.documents, s(&c.amount), s(&c.dates)])).collect();
                dump.insert(format!("cards {id} {year}"), json!([shown.len(), cards]));
                for c in 0..CATEGORIES.len() {
                    let (rows, n) = table(&of(c), c, |vat| db::party_name(&conn, vat));
                    let rows: Vec<_> = rows.iter().map(|r| [&r.date, &r.mark, &r.r#type, &r.issuer, &r.issuer_vat, &r.receiver, &r.receiver_vat, &r.amount].map(s)).map(|r| json!(r)).collect();
                    dump.insert(format!("table {id} {year} {c}"), json!([rows, n, money(if grouped(c) { 0.0 } else { total(&of(c)) })]));
                }
            }
            for mark in all.iter().flat_map(|e| [Some(&e.mark), e.invoice.as_ref()]).flatten().collect::<BTreeSet<_>>() {
                let a = analysis(&conn, id, own, mark).unwrap();
                let recs = found(&conn, id, mark).unwrap();
                let value = if recs.is_empty() {
                    json!("missing")
                } else {
                    // Η web τα έχει από το παλαιότερο.
                    let links: Vec<_> = a.links.iter().rev().map(|l| json!([s(&l.mark), s(&l.how), s(&l.detail), s(&l.state), l.here])).collect();
                    let differ = |nodes: &[Node]| nodes.iter().filter(|n| n.diff).map(|n| n.label.to_string()).collect::<Vec<_>>();
                    let valid = a.valid.as_ref().map(|v| v.0.split(' ').nth(2).unwrap());
                    let count = (recs[0].kind.ends_with("_cls") && !recs[0].xml.is_empty()).then(|| submitted(&recs[0].xml).iter().filter(|n| n.label != "Είδος συναλλαγής").count());
                    json!([a.kind, a.state, a.why, a.invoice, a.in_books, a.missing, links, valid, a.valid.as_ref().map(|v| [differ(&v.1), differ(&a.nodes)]), count])
                };
                dump.insert(format!("mark {id} {mark}"), value);
            }
        }
        std::fs::write(out, serde_json::Value::Object(dump).to_string()).unwrap();
    }
}
