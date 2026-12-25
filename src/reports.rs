//! Συνοπτικό βιβλίο, Δήλωση ΦΠΑ (Φ2) και Συμφωνία Φ2: μεταφορά των vat_return.compute, vat_return.reconcile και _yearly_totals του mydata-classifier.
//! Ίδια ποσά με εκείνο· το ελέγχει το tests/reports.py.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{Datelike, NaiveDate};
use serde_json::Value;

use crate::{CREDIT, names};

pub struct DocLine {
    pub number: Option<i64>,
    pub net: f64,
    pub vat: f64,
    pub category: String,
}

pub struct Cls {
    pub kind: String,
    pub category: String,
    pub amount: f64,
    pub line: Option<i64>,
}

pub struct ReportDoc {
    pub mark: String,
    pub date: String,
    pub invoice_type: String,
    pub net: f64,
    pub vat: f64,
    /// Παρακρατήσεις, λοιποί φόροι, ψηφιακό τέλος, τέλη, κρατήσεις.
    pub extra: [f64; 5],
    pub status: String,
    /// Απορρίφθηκε ή ακυρώθηκε τοπικά στο mydata-classifier.
    pub dropped: bool,
    /// Τιμολόγιο προμηθευτή άρθρου 46 (39β): ο ΦΠΑ μετρά με την πληρωμή.
    pub vat_cash: bool,
    pub lines: Vec<DocLine>,
    pub cls: Vec<Cls>,
    pub exempt: HashMap<i64, String>,
    pub country: String,
}

/// Όπως το round(x, 2) της Python (ακριβής δεκαδική τιμή, όχι x*100).
pub fn round2(v: f64) -> f64 {
    let r: f64 = format!("{v:.2}").parse().unwrap_or(0.0);
    r + 0.0 // -0.0 → 0.0
}

fn string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub fn parse_lines(json: &str) -> Vec<DocLine> {
    let items: Vec<Value> = serde_json::from_str(json).unwrap_or_default();
    let line = |l: &Value| DocLine {
        number: l["line_number"].as_i64(),
        net: l["net_value"].as_f64().unwrap_or(0.0),
        vat: l["vat_amount"].as_f64().unwrap_or(0.0),
        category: string(&l["vat_category"]),
    };
    items.iter().map(line).collect()
}

pub fn parse_cls(json: &str) -> Vec<Cls> {
    let items: Vec<Value> = serde_json::from_str(json).unwrap_or_default();
    let entry = |e: &Value| Cls {
        kind: string(&e["type"]),
        category: string(&e["category"]),
        amount: e["amount"].as_f64().unwrap_or(0.0),
        line: e["line"].as_i64(),
    };
    items.iter().map(entry).collect()
}

/// Κατηγορίες εξαίρεσης ΦΠΑ ανά γραμμή και χώρα λήπτη, από το XML.
pub fn parse_exempt(xml: &str) -> (HashMap<i64, String>, String) {
    use crate::mydata::text;
    let (mut found, mut country) = (HashMap::new(), String::new());
    if let Ok(doc) = roxmltree::Document::parse(xml) {
        for n in doc.descendants() {
            match n.tag_name().name() {
                "counterpart" => country = text(n, &["country"]),
                "invoiceDetails" => {
                    let category = text(n, &["vatExemptionCategory"]);
                    if let (false, Ok(line)) = (category.is_empty(), text(n, &["lineNumber"]).parse()) {
                        found.insert(line, category);
                    }
                }
                _ => {}
            }
        }
    }
    (found, country)
}

impl ReportDoc {
    pub fn sign(&self) -> f64 {
        if CREDIT.contains(&self.invoice_type.as_str()) { -1.0 } else { 1.0 }
    }

    fn e3(&self) -> impl Iterator<Item = &Cls> {
        self.cls.iter().filter(|e| !e.kind.starts_with("VAT_"))
    }

    /// Ποσό του λογαριασμού Ε3, με πρόσημο· None αν δεν τον έχει.
    pub fn account(&self, kind: &str, category: &str) -> Option<f64> {
        let mut hits = self.e3().filter(|e| e.kind == kind && e.category == category).peekable();
        hits.peek()?;
        Some(self.sign() * hits.map(|e| e.amount).sum::<f64>())
    }

    /// Μόνο χαρακτηρισμοί x_95: μετρά στο Φ2, όχι στα έσοδα/έξοδα.
    pub fn informational(&self) -> bool {
        self.e3().next().is_some() && self.e3().all(|e| e.category.ends_with("_95"))
    }

    /// Διαβιβασμένο στο myDATA (όχι τοπικό πρόχειρο).
    fn sent(&self) -> bool {
        !self.mark.is_empty() && self.mark.bytes().all(|b| b.is_ascii_digit())
    }

    /// Καθαρή αξία στο Συνοπτικό βιβλίο, με πρόσημο. `stock`: μαζί με τα αποθέματα 2.13/2.14.
    pub fn book_net(&self, stock: bool) -> f64 {
        let stocks: f64 = self.e3().filter(|e| matches!(e.category.as_str(), "category2_13" | "category2_14")).map(|e| e.amount).sum();
        self.sign() * (self.net - if stock { 0.0 } else { stocks })
    }
}

// ---------------------------------------------------------------- Συνοπτικό βιβλίο

/// Καθαρή αξία, ΦΠΑ, παρακρατήσεις, λοιποί φόροι, ψηφιακό τέλος, τέλη, κρατήσεις, τρίτων.
pub type Amounts = [f64; 8];

pub fn counts(kind: crate::mydata::Kind, status: &str, unclassified: bool) -> bool {
    match status {
        "classified" => true,
        "sent" | "confirmed" => kind == crate::mydata::Kind::Expense,
        "unclassified" => unclassified,
        _ => false,
    }
}

/// Ποσά ανά μήνα (0 = Ιανουάριος) των παραστατικών ενός έτους.
pub fn monthly<'a>(docs: impl Iterator<Item = &'a ReportDoc>, stock: bool) -> [Amounts; 12] {
    let mut months = [[0.0; 8]; 12];
    for d in docs {
        let Some(month) = d.date.get(5..7).and_then(|m| m.parse::<usize>().ok()).filter(|m| (1..=12).contains(m)) else { continue };
        let third: f64 = d.e3().filter(|e| e.category.ends_with("_9")).map(|e| e.amount).sum();
        let row = &mut months[month - 1];
        row[0] += d.book_net(stock);
        row[1] += d.sign() * d.vat;
        for (cell, v) in row[2..7].iter_mut().zip(d.extra) {
            *cell += d.sign() * v;
        }
        row[7] += d.sign() * third;
    }
    months.map(|r| r.map(round2))
}

pub fn total(rows: &[Amounts]) -> Amounts {
    std::array::from_fn(|i| round2(rows.iter().map(|r| r[i]).sum()))
}

/// Λογαριασμός Ε3 μιας χρήσης (τύπος, κατηγορία)· τα πιστωτικά αφαιρούνται.
pub struct Account {
    pub income: bool,
    pub kind: String,
    pub category: String,
    pub amount: f64,
    pub count: usize,
}

impl Account {
    pub fn is_opening(&self) -> bool {
        self.category == "category2_13"
    }

    pub fn is_purchase(&self) -> bool {
        matches!(self.category.as_str(), "category2_1" | "category2_2")
    }

    pub fn is_closing(&self) -> bool {
        self.category == "category2_14"
    }

    pub fn is_asset(&self) -> bool {
        self.category == "category2_7"
    }

    pub fn is_depreciation(&self) -> bool {
        self.kind.starts_with("E3_587")
    }

    /// Έξοδο χρήσης, μαζί με τις αποσβέσεις.
    pub fn is_running(&self) -> bool {
        !self.income && !self.is_opening() && !self.is_purchase() && !self.is_closing() && !self.is_asset()
    }
}

/// Αποτέλεσμα χρήσης από τα ποσά Ε3, όπως το _pl του mydata-classifier. Οι αγορές παγίων (2.7) μένουν εκτός·
/// στο κέρδος μπαίνουν μόνο οι αποσβέσεις τους (E3_587), μέσα στα έξοδα χρήσης.
#[derive(Default)]
pub struct Profit {
    pub accounts: Vec<Account>,
    pub income: f64,
    pub opening: f64,
    pub purchases: f64,
    pub closing: f64,
    pub cogs: f64,
    pub gross: f64,
    /// Μαζί με τις αποσβέσεις.
    pub expense: f64,
    pub depreciation: f64,
    pub assets: f64,
    pub profit: f64,
    /// ΦΠΑ εξόδων που δεν εκπίπτει: σύνολο, μέσα στα ποσά Ε3, εκτός. Πληροφοριακά.
    pub nondeductible: [f64; 3],
}

/// Μόνο χαρακτηρισμένα παραστατικά ενός έτους.
pub fn profit<'a>(income: impl Iterator<Item = &'a ReportDoc>, expense: impl Iterator<Item = &'a ReportDoc>) -> Profit {
    fn accounts(income: bool, docs: &[&ReportDoc]) -> Vec<Account> {
        let mut sums: BTreeMap<(&str, &str), (f64, usize)> = BTreeMap::new();
        for d in docs {
            let keys: BTreeSet<_> = d.e3().map(|e| (e.kind.as_str(), e.category.as_str())).filter(|k| *k != ("", "")).collect();
            for k in keys {
                let sum = sums.entry(k).or_default();
                sum.0 += d.account(k.0, k.1).unwrap_or(0.0);
                sum.1 += 1;
            }
        }
        sums.into_iter().map(|((kind, category), (v, count))| Account { income, kind: kind.into(), category: category.into(), amount: round2(v), count }).collect()
    }
    let (income, expense): (Vec<_>, Vec<_>) = (income.collect(), expense.collect());
    let mut all = accounts(true, &income);
    all.extend(accounts(false, &expense));
    let sum = |of: &dyn Fn(&Account) -> bool| round2(all.iter().filter(|a| of(a)).map(|a| a.amount).sum());
    let mut p = Profit {
        income: sum(&|a| a.income),
        opening: sum(&|a| !a.income && a.is_opening()),
        purchases: sum(&|a| !a.income && a.is_purchase()),
        closing: sum(&|a| !a.income && a.is_closing()),
        expense: sum(&|a| a.is_running()),
        depreciation: sum(&|a| a.is_running() && a.is_depreciation()),
        assets: sum(&|a| !a.income && a.is_asset()),
        nondeductible: nondeductible(&expense),
        ..Default::default()
    };
    p.cogs = round2(p.opening + p.purchases - p.closing);
    p.gross = round2(p.income - p.cogs);
    p.profit = round2(p.gross - p.expense);
    p.accounts = all;
    p
}

fn nondeductible(expense: &[&ReportDoc]) -> [f64; 3] {
    let (mut total, mut inside) = (0.0, 0.0);
    for d in expense {
        let deducted: f64 = input_vat(d).iter().filter(|i| !reverse_charge(i.kind)).map(|i| i.tax).sum();
        let nd = (d.sign() * d.vat - deducted).abs();
        if nd < 0.005 {
            continue;
        }
        let stock: f64 = d.e3().filter(|e| matches!(e.category.as_str(), "category2_13" | "category2_14")).map(|e| e.amount).sum();
        let e3 = d.e3().map(|e| e.amount).sum::<f64>() - stock;
        total += d.sign() * nd;
        inside += d.sign() * nd.min((e3 - (d.net - stock)).max(0.0));
    }
    [round2(total), round2(inside), round2(total - inside)]
}

/// Εκκαθάριση φόρου εισοδήματος μιας χρήσης (_tax_due). Εκτίμηση, όχι εκκαθαριστικό.
pub struct Tax {
    pub profit: f64,
    pub tax: f64,
    pub withheld: f64,
    pub prev_prepay: f64,
    pub prepay: f64,
    pub prepay_rate: f64,
    /// Αρνητικό = επιστροφή / συμψηφισμός.
    pub due: f64,
    pub sole: bool,
    pub regime_year: i64,
}

/// Από τη βάση: ατομική επιχείρηση, έτος γέννησης, κλίμακες των Παραμέτρων του mydata-classifier.
pub struct TaxPayer {
    pub sole: bool,
    pub born: Option<i64>,
    pub scales: Vec<Value>,
}

const TAX_SCALES: &str = r#"[
    {"from_year": 2020, "legal_rate": 22, "prepay_sole": 55, "prepay_legal": 80,
     "limits": [10000, 20000, 30000, 40000], "rates": [9, 22, 28, 36, 44], "young": []},
    {"from_year": 2026, "legal_rate": 22, "prepay_sole": 55, "prepay_legal": 80,
     "limits": [10000, 20000, 30000, 40000, 60000], "rates": [9, 20, 26, 34, 39, 44],
     "young": [{"max_age": 25, "rates": [0, 0, 26, 34, 39, 44]}, {"max_age": 30, "rates": [9, 9, 26, 34, 39, 44]}]}]"#;

impl TaxPayer {
    /// `scales`: η ρύθμιση tax_scales· κενή ή άκυρη = οι προεπιλογές.
    pub fn new(sole: bool, born: Option<i64>, scales: &str) -> Self {
        let parse = |s| serde_json::from_str::<Vec<Value>>(s).unwrap_or_default();
        let mut scales = Some(parse(scales)).filter(|s| !s.is_empty()).unwrap_or_else(|| parse(TAX_SCALES));
        scales.sort_by_key(|s| s["from_year"].as_i64());
        TaxPayer { sole, born, scales }
    }

    pub fn tax(&self, profit: f64, year: i32, withheld: f64, prev_prepay: f64) -> Tax {
        let year = year as i64;
        let regime = self.scales.iter().rev().find(|s| s["from_year"].as_i64().is_some_and(|y| y <= year)).unwrap_or(&self.scales[0]);
        let number = |v: &Value| v.as_f64().unwrap_or(0.0);
        let list = |v: &Value| v.as_array().map(|a| a.iter().map(number).collect::<Vec<_>>()).unwrap_or_default();
        let tax = if profit <= 0.0 {
            0.0
        } else if !self.sole {
            round2(profit * number(&regime["legal_rate"]) / 100.0)
        } else {
            let mut young: Vec<&Value> = regime["young"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
            young.sort_by_key(|y| y["max_age"].as_i64());
            let group = self.born.filter(|b| *b != 0).and_then(|born| young.into_iter().find(|y| y["max_age"].as_i64().is_some_and(|age| year - born <= age)));
            let (mut sum, mut low) = (0.0, 0.0);
            for (high, rate) in list(&regime["limits"]).into_iter().chain([f64::INFINITY]).zip(list(&group.unwrap_or(regime)["rates"])) {
                sum += (profit.min(high) - low).max(0.0) * rate / 100.0;
                low = high;
            }
            round2(sum)
        };
        let prepay_rate = number(&regime[if self.sole { "prepay_sole" } else { "prepay_legal" }]);
        let prepay = round2((tax * prepay_rate / 100.0 - withheld).max(0.0));
        let due = round2(tax - withheld - prev_prepay + prepay);
        Tax { profit: round2(profit), tax, withheld: round2(withheld), prev_prepay: round2(prev_prepay), prepay, prepay_rate, due, sole: self.sole, regime_year: regime["from_year"].as_i64().unwrap_or(0) }
    }
}

/// Γιατί το κέρδος είναι επισφαλές: κόστος πωληθέντων χωρίς αποθέματα έναρξης και λήξης (_stock_check). `prev`: η προηγούμενη χρήση.
pub fn unsure(p: &Profit, prev: &Profit, year: i32, this_year: i32) -> Option<String> {
    let has = |p: &Profit, of: fn(&Account) -> bool| p.accounts.iter().any(|a| !a.income && of(a));
    let (purchases, closing) = (has(p, Account::is_purchase), has(p, Account::is_closing));
    let start = has(p, Account::is_opening) || has(prev, Account::is_closing);
    if start && closing || !(start || closing || purchases) {
        return None;
    }
    Some(match (start, closing) {
        (false, false) => "χωρίς εγγραφές αποθεμάτων".into(),
        (true, _) if year == this_year => "ανοιχτή χρήση: τα αποθέματα λήξης δηλώνονται στο κλείσιμο".into(),
        (true, _) => "χωρίς αποθέματα λήξης".into(),
        _ => format!("χωρίς αποθέματα έναρξης (ούτε λήξης στο {})", year - 1),
    })
}

// ---------------------------------------------------------------- Δήλωση ΦΠΑ (Φ2)

/// Κατηγορία ΦΠΑ → (κωδ. βάσης, κωδ. φόρου, συντελεστής).
const OUTPUT: [(&str, &str, &str, f64); 8] = [
    ("2", "301", "331", 0.13),
    ("3", "302", "332", 0.06),
    ("1", "303", "333", 0.24),
    ("5", "304", "334", 0.09),
    ("6", "305", "335", 0.04),
    ("10", "305", "335", 0.04),
    ("4", "306", "336", 0.17),
    ("9", "309", "339", 0.03),
];

pub type Codes = BTreeMap<&'static str, f64>;

fn output_code(category: &str) -> Option<&'static str> {
    OUTPUT.iter().find(|o| o.0 == category).map(|o| o.1)
}

/// Κωδικός γραμμής εσόδου χωρίς ΦΠΑ, από την κατηγορία εξαίρεσης· None = εκτός Φ2.
fn exempt_code(d: &ReportDoc, line: &DocLine) -> Option<&'static str> {
    Some(match d.exempt.get(&line.number?)?.as_str() {
        "14" => "342",
        // Υπηρεσίες εκτός Ελλάδας: το 345 είναι μόνο για άλλο κράτος-μέλος.
        "4" if !d.country.is_empty() && d.country != "GR" && !names::EU.contains(&d.country.as_str()) => "349",
        "4" => "345",
        "8" | "28" | "11" | "12" | "13" => "348",
        "3" | "9" | "10" | "25" | "16" | "26" | "27" => "349",
        "7" | "21" => "310",
        _ => return None,
    })
}

fn input_codes(kind: &str) -> Option<(&'static str, &'static str)> {
    Some(match kind {
        "VAT_361" => ("361", "381"),
        "VAT_362" => ("362", "382"),
        "VAT_363" => ("363", "383"),
        "VAT_364" => ("364", "384"),
        "VAT_365" => ("365", "385"),
        "VAT_366" => ("366", "386"),
        _ => return None,
    })
}

/// Πράξεις λήπτη: ο φόρος δηλώνεται και στις εκροές και στις εισροές.
fn reverse_charge(kind: &str) -> bool {
    matches!(kind, "VAT_364" | "VAT_365" | "VAT_366")
}

/// Γραμμές με μοναδικό αριθμό: σε διπλό μετρά η τελευταία, στη θέση της πρώτης (όπως ένα dict της Python).
fn by_number(lines: &[DocLine]) -> Vec<&DocLine> {
    let mut out: Vec<&DocLine> = vec![];
    for l in lines {
        match out.iter_mut().find(|o| o.number == l.number) {
            Some(slot) => *slot = l,
            None => out.push(l),
        }
    }
    out
}

struct Input<'a> {
    kind: &'a str,
    base: f64,
    tax: f64,
    /// Οι γραμμές που καλύπτει ο χαρακτηρισμός· κενό = όλο το παραστατικό.
    lines: Vec<&'a DocLine>,
}

/// Οι γραμμές που καλύπτει κάθε χαρακτηρισμός (`entries`: μόνο Ε3 ή μόνο ΦΠΑ)· κενό = όλο το παραστατικό.
fn cls_lines<'a>(entries: &[&Cls], lines: &[&'a DocLine]) -> Vec<Vec<&'a DocLine>> {
    let near = |a: f64, b: f64| (a - b).abs() <= 0.02;
    let net = |ls: &[&DocLine]| ls.iter().map(|l| l.net).sum::<f64>();
    let mut groups: Vec<(&str, Vec<&DocLine>)> = vec![];
    for l in lines {
        match groups.iter_mut().find(|g| g.0 == l.category) {
            Some(g) => g.1.push(l),
            None => groups.push((&l.category, vec![l])),
        }
    }
    entries
        .iter()
        .map(|e| {
            // Το «line» του myDATA είναι η γραμμή μόνο όταν τα ποσά συμφωνούν· αλλιώς αύξων ομάδας ανά κατηγορία ΦΠΑ.
            let on_line: f64 = entries.iter().filter(|o| o.line == e.line).map(|o| o.amount).sum();
            match lines.iter().find(|l| l.number == e.line) {
                Some(l) if near(on_line, l.net) => vec![*l],
                _ => groups.iter().find(|g| e.amount != 0.0 && near(net(&g.1), e.amount)).map(|g| g.1.clone()).unwrap_or_default(),
            }
        })
        .collect()
}

fn input_vat(d: &ReportDoc) -> Vec<Input<'_>> {
    let entries: Vec<&Cls> = d.cls.iter().filter(|e| input_codes(&e.kind).is_some()).collect();
    let all: f64 = entries.iter().map(|e| e.amount).sum();
    let all = if all == 0.0 { 1.0 } else { all };
    entries
        .iter()
        .zip(cls_lines(&entries, &by_number(&d.lines)))
        .map(|(e, covered)| {
            let covered_net: f64 = covered.iter().map(|l| l.net).sum();
            let has_vat = covered_net != 0.0 && covered.iter().any(|l| l.vat != 0.0);
            let tax = if reverse_charge(&e.kind) && !has_vat {
                round2(d.sign() * e.amount * 0.24)
            } else if covered_net != 0.0 {
                d.sign() * covered.iter().map(|l| l.vat).sum::<f64>() * e.amount / covered_net
            } else {
                d.sign() * d.vat * e.amount / all
            };
            Input { kind: &e.kind, base: d.sign() * e.amount, tax, lines: covered }
        })
        .collect()
}

/// Κωδικοί Φ2 → ποσά. `credit` = 401, `debit` = 483. «carry»: χρεωστικό έως 30 € → 483 της επόμενης περιόδου.
/// Επιστρέφει και τον ΦΠΑ εκροών όπως χρεώθηκε στα τιμολόγια.
pub fn f2<'a>(income: impl Iterator<Item = &'a ReportDoc>, expense: impl Iterator<Item = &'a ReportDoc>, credit: f64, debit: f64) -> (Codes, f64) {
    let mut c = Codes::new();
    let mut invoiced = 0.0;
    for d in income.filter(|d| d.sent()) {
        for l in &d.lines {
            if let Some(code) = output_code(&l.category) {
                *c.entry(code).or_default() += d.sign() * l.net;
                invoiced += d.sign() * l.vat;
            } else if let Some(code) = exempt_code(d, l) {
                *c.entry(code).or_default() += d.sign() * l.net;
            }
        }
    }
    for d in expense.filter(|d| d.sent() && !d.dropped && (!d.vat_cash || d.informational())) {
        for i in input_vat(d) {
            let Some((base_code, tax_code)) = input_codes(i.kind) else { continue };
            if reverse_charge(i.kind) {
                let net: f64 = i.lines.iter().map(|l| l.net).sum();
                if net != 0.0 {
                    for l in &i.lines {
                        *c.entry(output_code(&l.category).unwrap_or("303")).or_default() += i.base * l.net / net;
                    }
                } else {
                    *c.entry("303").or_default() += i.base;
                }
                *c.entry("313").or_default() += i.base;
            }
            if i.tax != 0.0 {
                *c.entry(base_code).or_default() += i.base;
                *c.entry(tax_code).or_default() += i.tax;
            }
        }
    }
    c.values_mut().for_each(|v| *v = round2(*v));
    for (_, base, tax, rate) in OUTPUT {
        if let Some(v) = c.get(base) {
            c.insert(tax, round2(v * rate));
        }
    }
    let sum = |c: &Codes, codes: &[&str]| codes.iter().filter_map(|k| c.get(k)).sum::<f64>();
    let invoiced = round2(invoiced + round2(sum(&c, &["384", "385", "386"])));
    c.insert("307", round2(sum(&c, &["301", "302", "303", "304", "305", "306", "309"])));
    c.insert("337", round2(sum(&c, &["331", "332", "333", "334", "335", "336", "339"])));
    c.insert("311", round2(c["307"] + sum(&c, &["342", "345", "348", "349", "310"])));
    c.entry("313").or_default();
    c.insert("312", round2(c["311"] - c["313"]));
    c.insert("367", round2(sum(&c, &["361", "362", "363", "364", "365", "366"])));
    c.insert("387", round2(sum(&c, &["381", "382", "383", "384", "385", "386"])));
    // Φόρος κατά συντελεστή ≠ ΦΠΑ τιμολογίων (στρογγυλοποίηση ανά γραμμή) → 422 ή 402.
    let diff = round2(invoiced - c["337"]);
    for (code, total, v) in [("422", "428", diff.max(0.0)), ("402", "410", (-diff).max(0.0))] {
        c.insert(code, v);
        c.insert(total, v);
    }
    c.insert("430", round2(c["387"] + c["410"] - c["428"]));
    let balance = round2(c["337"] - c["430"]);
    c.insert("480", balance.max(0.0));
    c.insert("470", (-balance).max(0.0));
    c.insert("401", round2(credit));
    c.insert("483", round2(debit));
    let last = round2(c["480"] - c["470"] - c["401"] + c["483"]);
    c.insert("carry", if last > 0.0 && last <= 30.0 { last } else { 0.0 });
    c.insert("511", if last > 30.0 { last } else { 0.0 });
    c.insert("502", (-last).max(0.0));
    (c, invoiced)
}

// ---------------------------------------------------------------- Συμφωνία Φ2

/// Στήλες της συμφωνίας που δεν είναι κωδικοί του Φ2: εκτός Φ2, ΦΠΑ μη εκπιπτόμενος, άρθρο 46 (αξία, ΦΠΑ).
pub const OUT: &str = "out";
pub const ND: &str = "nd";
pub const A46: &str = "a46";
pub const A46V: &str = "a46v";
/// Γραμμή για τα πληροφοριακά (πληρωμές άρθρου 46).
pub const INFO_ROW: &str = "2.95";
const EXEMPT: [&str; 5] = ["310", "342", "345", "348", "349"];

/// Ένα βιβλίο: γραμμές οι λογαριασμοί Ε3 («» = χωρίς), στήλες οι κωδικοί του Φ2 που γεμίζουν.
#[derive(Default)]
pub struct Matrix {
    pub cols: Vec<&'static str>,
    pub rows: Vec<(String, Vec<f64>, f64)>,
    pub totals: Vec<f64>,
    pub net: f64,
    /// Καθαρή αξία του βιβλίου στην περίοδο· συμφωνεί όταν ισούται με το `net`.
    pub total: f64,
    pub ok: bool,
    /// (Ε3, στήλη) → MARK → ποσό.
    pub docs: BTreeMap<(String, &'static str), BTreeMap<String, f64>>,
}

/// Στήλη αξίας → η στήλη του φόρου της. None για φόρους και για αξίες χωρίς φόρο.
fn tax_of(col: &str) -> Option<&'static str> {
    let input = (1..=6).filter_map(|i| input_codes(["VAT_361", "VAT_362", "VAT_363", "VAT_364", "VAT_365", "VAT_366"][i - 1]));
    OUTPUT.iter().map(|o| (o.1, o.2)).chain(input).chain([(A46, A46V)]).find(|p| p.0 == col).map(|p| p.1)
}

/// Αξίες και «εκτός» αθροίζουν στην καθαρή αξία· οι υπόλοιπες στήλες είναι φόροι.
pub fn is_base(col: &str) -> bool {
    col == OUT || EXEMPT.contains(&col) || tax_of(col).is_some()
}

impl Matrix {
    fn add(&mut self, d: &ReportDoc, e3: &str, col: &'static str, v: f64) {
        *self.docs.entry((e3.to_string(), col)).or_default().entry(d.mark.clone()).or_default() += v;
    }

    /// `order`: η σειρά των στηλών· μένουν όσες έχουν ποσό. `cells`: τα ποσά όπως αθροίστηκαν.
    fn finish(mut self, order: &[&'static str], cells: BTreeMap<(String, &'static str), f64>, total: f64) -> Matrix {
        let used = |c: &&&'static str| cells.iter().any(|(k, v)| k.1 == **c && v.abs() >= 0.005);
        self.cols = order.iter().filter(used).copied().collect();
        let mut names: Vec<&String> = cells.keys().map(|k| &k.0).collect();
        names.dedup();
        names.sort_by_key(|k| (k.is_empty(), *k));
        for e3 in names {
            let vals: Vec<f64> = self.cols.iter().map(|c| round2(cells.get(&(e3.clone(), *c)).copied().unwrap_or(0.0))).collect();
            let net = round2(self.cols.iter().zip(&vals).filter(|(c, _)| is_base(c)).map(|(_, v)| v).sum());
            self.rows.push((e3.clone(), vals, net));
        }
        self.totals = (0..self.cols.len()).map(|i| round2(self.rows.iter().map(|r| r.1[i]).sum())).collect();
        self.net = round2(self.rows.iter().map(|r| r.2).sum());
        self.total = round2(total);
        self.ok = (self.net - total).abs() < 0.015;
        self
    }

    /// Ποσά ενός κελιού: οι στήλες αξίας και φόρου του. `col` None = καθαρή αξία (όλες).
    pub fn columns(&self, col: Option<&'static str>) -> (Vec<&'static str>, Vec<&'static str>) {
        let Some(col) = col else { return self.cols.iter().partition(|c| is_base(c)) };
        match OUTPUT.iter().map(|o| o.1).chain(["361", "362", "363", "364", "365", "366", A46]).find(|b| tax_of(b) == Some(col)) {
            Some(base) => (vec![base], vec![col]),
            None if col == ND => (vec![], vec![col]),
            None => (vec![col], tax_of(col).into_iter().collect()),
        }
    }

    /// MARK → (αξία, ΦΠΑ) που συμμετέχει στο κελί. `e3` None = όλοι οι λογαριασμοί.
    pub fn parts(&self, e3: Option<&str>, col: Option<&'static str>) -> HashMap<String, (f64, f64)> {
        let (bases, taxes) = self.columns(col);
        let mut out: HashMap<String, (f64, f64)> = HashMap::new();
        for ((_, c), cell) in self.docs.iter().filter(|((row, _), _)| e3.is_none_or(|e| e == row)) {
            for (mark, v) in cell {
                if bases.contains(c) {
                    out.entry(mark.clone()).or_default().0 += v;
                } else if taxes.contains(c) {
                    out.entry(mark.clone()).or_default().1 += v;
                }
            }
        }
        out.retain(|_, (net, vat)| net.abs() >= 0.005 || vat.abs() >= 0.005);
        out
    }

    /// (αξία, ΦΠΑ) του κελιού όπως φαίνονται στον πίνακα.
    pub fn cell(&self, e3: Option<&str>, col: Option<&'static str>) -> (f64, f64) {
        let row = match e3 {
            Some(e) => self.rows.iter().find(|r| r.0 == e).map(|r| &r.1),
            None => Some(&self.totals),
        };
        let sum = |cols: Vec<&str>| round2(self.cols.iter().zip(row.into_iter().flatten()).filter(|(c, _)| cols.contains(c)).map(|(_, v)| v).sum());
        let (bases, taxes) = self.columns(col);
        (sum(bases), sum(taxes))
    }
}

/// Από ποιους λογαριασμούς Ε3 γεμίζει το Φ2 και τι μένει εκτός: [έσοδα, έξοδα]. Ίδιοι κανόνες με το `f2`.
pub fn reconcile(income: &[ReportDoc], expense: &[ReportDoc]) -> [Matrix; 2] {
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    // Έσοδα: κάθε χαρακτηρισμός Ε3 → οι γραμμές του → κατηγορία ΦΠΑ → κωδικός ή εκτός.
    let (mut m, mut cells, mut total) = (Matrix::default(), BTreeMap::new(), 0.0);
    for d in income {
        let mut add = |e3: &str, col: &'static str, v: f64| {
            *cells.entry((e3.to_string(), col)).or_insert(0.0) += v;
            m.add(d, e3, col, v);
        };
        let sign = d.sign();
        let net_doc = sign * d.net;
        total += net_doc;
        let lines = by_number(&d.lines);
        let e3: Vec<&Cls> = d.e3().filter(|e| !e.kind.is_empty()).collect();
        let first = e3.first().map_or("", |e| e.kind.as_str());
        if lines.is_empty() {
            add(first, OUT, net_doc);
            continue;
        }
        let covered = cls_lines(&e3, &lines);
        for l in &lines {
            let net = sign * l.net;
            let mut owners: Vec<(&str, f64)> = e3
                .iter()
                .zip(&covered)
                .filter(|(_, ls)| ls.is_empty() || ls.iter().any(|x| x.number == l.number))
                .map(|(e, _)| (e.kind.as_str(), e.amount))
                .collect();
            if owners.is_empty() {
                owners.push(("", 1.0));
            }
            let weight: f64 = owners.iter().map(|o| o.1.abs()).sum();
            let weight = if weight == 0.0 { 1.0 } else { weight };
            for (kind, amount) in owners {
                let k = amount.abs() / weight;
                let output = OUTPUT.iter().find(|o| o.0 == l.category);
                match (d.sent(), output, exempt_code(d, l)) {
                    (true, Some((_, base, tax, rate)), _) => {
                        add(kind, base, net * k);
                        add(kind, tax, net * k * rate);
                    }
                    (true, None, Some(code)) => add(kind, code, net * k),
                    _ => add(kind, OUT, net * k),
                }
            }
        }
        // Γραμμές που δεν αθροίζουν στη σύνοψη: στο εκτός, για να συμφωνεί.
        let diff = net_doc - sign * lines.iter().map(|l| l.net).sum::<f64>();
        if diff.abs() >= 0.005 {
            add(first, OUT, diff);
        }
    }
    let mut order: Vec<&str> = OUTPUT.iter().flat_map(|o| [o.1, o.2]).collect();
    order.sort_by_key(|c| (c[1..].parse::<u32>().unwrap_or(0) % 30, *c));
    order.dedup();
    order.extend(EXEMPT);
    order.push(OUT);
    let income = m.finish(&order, cells, total);

    // Έξοδα: χαρακτηρισμοί ΦΠΑ → 36x/38x, στον Ε3 της ίδιας γραμμής και ποσού· το υπόλοιπο εκτός.
    let (mut m, mut cells, mut total) = (Matrix::default(), BTreeMap::new(), 0.0);
    for d in expense {
        let mut add = |e3: &str, col: &'static str, v: f64| {
            *cells.entry((e3.to_string(), col)).or_insert(0.0) += v;
            m.add(d, e3, col, v);
        };
        let sign = d.sign();
        let net_doc = sign * d.net;
        total += net_doc;
        let info = d.informational();
        let mut owners: Vec<(&str, f64, Option<i64>)> = d.e3().filter(|e| !e.kind.is_empty()).map(|e| (e.kind.as_str(), e.amount, e.line)).collect();
        if owners.is_empty() {
            owners.push((if info { INFO_ROW } else { "" }, 1.0, None));
        }
        let weight: f64 = owners.iter().map(|o| sign * o.1).sum();
        let nets: Vec<f64> = owners.iter().map(|o| if weight != 0.0 { net_doc * sign * o.1 / weight } else { net_doc / owners.len() as f64 }).collect();
        let mut left = nets.clone();
        let size = |v: &[f64]| v.iter().map(|x| x.abs()).sum::<f64>();
        let or_one = |v: f64| if v == 0.0 { 1.0 } else { v };
        let mut lost = 0.0;
        if d.sent() && !d.dropped && d.vat_cash && !info {
            // Άρθρο 46 (39β): ο ΦΠΑ εκκρεμεί, εκπίπτει με τις πληρωμές.
            for (i, o) in owners.iter().enumerate() {
                add(o.0, A46, left[i]);
                add(o.0, A46V, sign * d.vat * nets[i].abs() / or_one(size(&nets)));
                left[i] = 0.0;
            }
        } else if d.sent() && !d.dropped {
            let mut free: Vec<usize> = (0..owners.len()).collect();
            let mut taxed = 0.0;
            for (input, entry) in input_vat(d).into_iter().zip(d.cls.iter().filter(|e| e.kind.starts_with("VAT_"))) {
                let Some((base_code, tax_code)) = input_codes(input.kind).filter(|_| input.tax != 0.0) else { continue };
                let pair = free.iter().position(|&i| owners[i].2 == entry.line && near(owners[i].1, entry.amount));
                let targets = match pair {
                    Some(p) => vec![free.remove(p)],
                    None if free.is_empty() => (0..owners.len()).collect(),
                    None => free.clone(),
                };
                // Τα βάρη μετριούνται ξανά σε κάθε στόχο, όπως στο web, ώστε να βγαίνουν τα ίδια ποσά.
                let weigh = |left: &[f64]| targets.iter().map(|&i| left[i].abs()).sum::<f64>();
                let start = weigh(&left);
                let start = if start == 0.0 { targets.len() as f64 } else { start };
                for &i in &targets {
                    let k = if weigh(&left) != 0.0 { left[i].abs() / start } else { 1.0 / targets.len() as f64 };
                    add(owners[i].0, base_code, input.base * k);
                    add(owners[i].0, tax_code, input.tax * k);
                    left[i] -= input.base * k;
                }
                taxed += input.tax;
            }
            lost = sign * d.vat - taxed;
        }
        for (o, v) in owners.iter().zip(&left) {
            add(o.0, OUT, *v);
        }
        if lost.abs() >= 0.005 {
            let source = if size(&left) != 0.0 { &left } else { &nets };
            for (o, v) in owners.iter().zip(source) {
                add(o.0, ND, lost * v.abs() / or_one(size(source)));
            }
        }
    }
    let order = ["361", "381", "362", "382", "363", "383", "364", "384", "365", "385", "366", "386", A46, A46V, OUT, ND];
    [income, m.finish(&order, cells, total)]
}

/// Πρώτη και τελευταία μέρα της περιόδου ΦΠΑ `n`: τρίμηνο ή μήνας.
pub fn vat_bounds(year: i32, quarterly: bool, n: u32) -> (NaiveDate, NaiveDate) {
    let (first, last) = if quarterly { (3 * n - 2, 3 * n) } else { (n, n) };
    let day = |y, m| NaiveDate::from_ymd_opt(y, m, 1).expect("μήνας 1–12");
    let next = if last == 12 { day(year + 1, 1) } else { day(year, last + 1) };
    (day(year, first), next.pred_opt().expect("ημερομηνία"))
}

/// Η περίοδος που δηλώνεται τώρα: η προηγούμενη της τρέχουσας.
pub fn vat_due(today: NaiveDate, quarterly: bool) -> (i32, u32) {
    let (n, per_year) = if quarterly { (today.month0() / 3 + 1, 4) } else { (today.month(), 12) };
    if n > 1 { (today.year(), n - 1) } else { (today.year() - 1, per_year) }
}

/// (401, 483) από την αλυσίδα όλων των προηγούμενων περιόδων, από το έτος `first`.
pub fn vat_carry(income: &[ReportDoc], expense: &[ReportDoc], first: i32, year: i32, quarterly: bool, n: u32) -> (f64, f64) {
    let (mut credit, mut debit) = (0.0, 0.0);
    for y in first..=year {
        for i in 1..=(if quarterly { 4 } else { 12 }) {
            if (y, i) >= (year, n) {
                break;
            }
            let (from, to) = vat_bounds(y, quarterly, i);
            let (from, to) = (from.to_string(), to.to_string());
            let within = |d: &&ReportDoc| d.date >= from && d.date <= to;
            let (codes, _) = f2(income.iter().filter(within), expense.iter().filter(within), credit, debit);
            (credit, debit) = (codes["502"], codes["carry"]);
        }
    }
    (credit, debit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(kind: &str, vat: f64, lines: &str, cls: &str) -> ReportDoc {
        ReportDoc {
            mark: "1".into(), date: "2026-02-03".into(), invoice_type: kind.into(), net: 100.0, vat, extra: [0.0; 5], status: "confirmed".into(),
            dropped: false, vat_cash: false, lines: parse_lines(lines), cls: parse_cls(cls), exempt: HashMap::new(), country: String::new(),
        }
    }

    #[test]
    fn f2_known_amounts() {
        let sale = doc("1.1", 24.0, r#"[{"line_number": 1, "net_value": 100.0, "vat_amount": 24.01, "vat_category": "1"}]"#, "[]");
        let credit = doc("5.1", 6.0, r#"[{"line_number": 1, "net_value": 25.0, "vat_amount": 6.0, "vat_category": 1}]"#, "[]");
        let buy = doc("1.1", 24.0, "[]", r#"[{"type": "VAT_361", "amount": 50.0}, {"type": "E3_102_001", "category": "category2_1", "amount": 100.0}]"#);
        let eu = doc("14.1", 0.0, r#"[{"line_number": 1, "net_value": 100.0, "vat_amount": 0, "vat_category": "7"}]"#, r#"[{"type": "VAT_364", "amount": 100.0, "line": 1}]"#);
        let (c, invoiced) = f2([&sale, &credit].into_iter(), [&buy, &eu].into_iter(), 0.0, 40.0);
        // Εκροές 75 + 100 πράξη λήπτη· εισροές 50 + 100· 0,01 στρογγυλοποίηση στο 422.
        assert_eq!((c["303"], c["333"], c["313"], c["312"]), (175.0, 42.0, 100.0, 75.0));
        assert_eq!((c["361"], c["381"], c["364"], c["384"], c["422"]), (50.0, 24.0, 100.0, 24.0, 0.01));
        assert_eq!((invoiced, c["430"], c["470"], c["511"], c["502"]), (42.01, 47.99, 5.99, 34.01, 0.0));
    }

    #[test]
    fn income_tax_known_amounts() {
        let sole = TaxPayer::new(true, Some(2000), "");
        // 900 + 2.200 + 2.800 + 5.000 × 36%· προκαταβολή 55% μείον 1.000 παρακρατήσεις.
        let t = sole.tax(35000.0, 2025, 1000.0, 500.0);
        assert_eq!((t.tax, t.prepay, t.due, t.regime_year), (7700.0, 3235.0, 9435.0, 2020));
        assert_eq!(sole.tax(35000.0, 2026, 0.0, 0.0).tax, 900.0 + 900.0 + 2600.0 + 1700.0); // 26 ετών
        assert_eq!((TaxPayer::new(false, None, "null").tax(1000.0, 2025, 0.0, 0.0).tax, sole.tax(-5.0, 2025, 0.0, 0.0).tax), (220.0, 0.0));
    }

    #[test]
    fn reconcile_known_amounts() {
        let sale = doc("1.1", 24.0, r#"[{"line_number": 1, "net_value": 100.0, "vat_amount": 24.0, "vat_category": "1"}]"#, r#"[{"type": "E3_561_001", "category": "category1_1", "amount": 100.0, "line": 1}]"#);
        let buy = doc("1.1", 24.0, "[]", r#"[{"type": "VAT_361", "amount": 50.0}, {"type": "E3_102_001", "category": "category2_1", "amount": 100.0}]"#);
        let new = doc("1.1", 24.0, "[]", "[]");
        let [a, b] = reconcile(&[sale], &[buy, new]);
        assert_eq!((a.cols.clone(), a.rows[0].0.as_str(), a.totals.clone(), a.ok), (vec!["303", "333"], "E3_561_001", vec![100.0, 24.0], true));
        // Το μισό της αγοράς και όλο το αχαρακτήριστο μένουν εκτός.
        assert_eq!((b.cols.clone(), b.totals.clone(), b.net, b.ok), (vec!["361", "381", OUT, ND], vec![50.0, 24.0, 150.0, 24.0], 200.0, true));
        assert_eq!((b.rows[1].0.as_str(), b.cell(Some(""), Some(OUT)), b.cell(None, Some("381")), b.cell(None, None)), ("", (100.0, 0.0), (50.0, 24.0), (200.0, 48.0)));
        assert_eq!(b.parts(Some("E3_102_001"), Some("361"))["1"], (50.0, 24.0));
    }

    #[test]
    fn periods() {
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        assert_eq!(vat_bounds(2024, false, 2), (d("2024-02-01"), d("2024-02-29")));
        assert_eq!(vat_bounds(2026, true, 4), (d("2026-10-01"), d("2026-12-31")));
        assert_eq!((vat_due(d("2026-01-05"), true), vat_due(d("2026-12-24"), false)), ((2025, 4), (2026, 11)));
    }

    /// Τροφοδοτείται από το tests/reports.py: όλα τα βιβλία και όλες οι δηλώσεις της βάσης σε JSON.
    #[test]
    #[ignore]
    fn compat_reports() {
        use crate::{db, mydata::Kind};
        let out = std::env::var("COMPAT_OUT").expect("τρέξε το μέσω tests/reports.py");
        let conn = db::open(&db::default_path()).unwrap();
        let day = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let mut all = serde_json::Map::new();
        for company in db::companies(&conn).unwrap() {
            let years = db::years(&conn, company.id).unwrap();
            let Some(first) = years.last().copied() else { continue };
            let load = |kind, xml| db::report_docs(&conn, company.id, kind, day(first, 1, 1), day(years[0], 12, 31), xml).unwrap();
            let docs = [load(Kind::Income, true), load(Kind::Expense, true)];
            for &year in &years {
                let of_year = |d: &&ReportDoc| d.date.starts_with(&year.to_string());
                for (kind, docs) in [Kind::Income, Kind::Expense].into_iter().zip(&docs) {
                    for (unclassified, stock) in [(false, true), (true, true), (false, false)] {
                        let picked = docs.iter().filter(of_year).filter(|d| !d.informational() && counts(kind, &d.status, unclassified));
                        all.insert(format!("book {} {year} {} {unclassified} {stock}", company.id, kind.key()), serde_json::json!(monthly(picked, stock)));
                    }
                }
                let of = |i: usize, year: i32| {
                    let kind = [Kind::Income, Kind::Expense][i];
                    docs[i].iter().filter(move |d| d.date.starts_with(&year.to_string()) && !d.informational() && counts(kind, &d.status, false))
                };
                let (p, prev) = (profit(of(0, year), of(1, year)), profit(of(0, year - 1), of(1, year - 1)));
                let why = unsure(&p, &prev, year, chrono::Local::now().year()).unwrap_or_default();
                all.insert(
                    format!("profit {} {year}", company.id),
                    serde_json::json!([p.income, p.opening, p.purchases, p.closing, p.cogs, p.expense, p.depreciation, p.assets, p.profit, why]),
                );
                let payer = db::tax_payer(&conn, company.id).unwrap();
                let withheld = |y| total(&monthly(of(0, y), true))[2];
                let prepay = payer.tax(prev.profit, year - 1, withheld(year - 1), 0.0).prepay;
                let t = payer.tax(p.profit, year, withheld(year), prepay);
                let accounts: Vec<_> = p
                    .accounts
                    .iter()
                    .map(|a| {
                        let docs: BTreeMap<_, _> = of(!a.income as usize, year).filter_map(|d| d.account(&a.kind, &a.category).map(|v| (d.mark.clone(), round2(v)))).collect();
                        let name = |list, code| names::find(list, code).unwrap_or_default();
                        serde_json::json!([a.income, a.kind, a.category, a.amount, a.count, name(names::CLS_TYPES, &a.kind), name(names::CLS_CATEGORIES, &a.category), docs])
                    })
                    .collect();
                let nets = [0, 1].map(|i| total(&monthly(of(i, year), true))[0]);
                all.insert(
                    format!("e3 {} {year}", company.id),
                    serde_json::json!([accounts, p.nondeductible, nets, p.gross, [t.profit, t.tax, t.withheld, t.prev_prepay, t.prepay, t.prepay_rate, t.due, t.sole as i32 as f64, t.regime_year as f64]]),
                );
                for quarterly in [false, true] {
                    for n in 1..=(if quarterly { 4 } else { 12 }) {
                        let (credit, debit) = vat_carry(&docs[0], &docs[1], first, year, quarterly, n);
                        let (from, to) = vat_bounds(year, quarterly, n);
                        let within = |d: &&ReportDoc| d.date >= from.to_string() && d.date <= to.to_string();
                        let (codes, invoiced) = f2(docs[0].iter().filter(within), docs[1].iter().filter(within), credit, debit);
                        all.insert(format!("f2 {} {year} {quarterly} {n}", company.id), serde_json::json!([codes, invoiced]));
                        let xml = |kind| db::report_docs(&conn, company.id, kind, from, to, true).unwrap();
                        for (kind, m) in ["income", "expense"].iter().zip(reconcile(&xml(Kind::Income), &xml(Kind::Expense))) {
                            // Κάθε κελί, γραμμής ή συνόλου, και τα παραστατικά του.
                            let mut parts = serde_json::Map::new();
                            for e3 in m.rows.iter().map(|r| Some(r.0.as_str())).chain([None]) {
                                for col in m.cols.iter().map(|c| Some(*c)).chain([None]) {
                                    let docs: BTreeMap<_, _> = m.parts(e3, col).into_iter().map(|(k, v)| (k, [round2(v.0), round2(v.1)])).collect();
                                    parts.insert(format!("{} {}", e3.unwrap_or("*"), col.unwrap_or("net")), serde_json::json!([docs, m.cell(e3, col)]));
                                }
                            }
                            all.insert(format!("agree {} {year} {quarterly} {n} {kind}", company.id), serde_json::json!([m.cols, m.rows, m.totals, m.net, m.total, m.ok, parts]));
                        }
                    }
                }
            }
        }
        std::fs::write(out, serde_json::to_string(&all).unwrap()).unwrap();
    }
}
