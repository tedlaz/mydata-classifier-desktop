//! Ανάκτηση παραστατικών από το myDATA REST API. ΜΟΝΟ GET, μόνο τα endpoints του `Endpoint`,
//! πάντα με τα κλειδιά της ίδιας της εταιρείας (ποτέ entityVatNumber / λογιστής).
//! Πιστή μεταφορά του mydata_client.py: ίδια απάντηση → ίδιες εγγραφές στη βάση (tests/compat.py).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::NaiveDate;
use roxmltree::{Document, Node};
use serde_json::{Map, Value, json};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Endpoint {
    /// Όσα διαβίβασαν άλλοι και μας αφορούν ως λήπτη.
    RequestDocs,
    /// Όσα διαβιβάσαμε εμείς: έσοδα, αυτοτιμολογούμενα έξοδα, οι χαρακτηρισμοί μας.
    RequestTransmittedDocs,
    /// Χαρακτηρισμοί που έγιναν στην πύλη myDATA: μόνο αυτά τα δύο τους δίνουν.
    RequestE3Info,
    RequestVatInfo,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Income,
    Expense,
}

impl Kind {
    pub fn key(self) -> &'static str {
        match self {
            Kind::Income => "income",
            Kind::Expense => "expense",
        }
    }
}

/// Ένα <invoice> της απάντησης· από το `cls` και κάτω το συμπληρώνει η κατάταξη σε βιβλίο.
#[derive(Clone, Debug, Default)]
pub struct Doc {
    pub mark: String,
    pub uid: Option<String>,
    pub issuer: (Option<String>, Option<String>),
    pub counterpart: (Option<String>, Option<String>),
    pub invoice_type: Option<String>,
    pub series: Option<String>,
    pub aa: Option<String>,
    pub date: Option<String>,
    pub net: Option<f64>,
    pub vat: Option<f64>,
    pub gross: Option<f64>,
    /// Παρακρατήσεις, λοιποί φόροι, χαρτόσημο, τέλη, κρατήσεις (σειρά EXTRA_TOTALS του db.py).
    pub extra: [Option<f64>; 5],
    pub taxes: Vec<Value>,
    pub lines: Vec<Value>,
    pub xml: String,
    cancelled: bool,
    self_pricing: bool,
    summary_expense_cls: bool,
    income_cls: Option<Vec<Value>>,
    pub cls: Vec<Value>,
    pub cls_mark: String,
    pub classified: bool,
}

/// Εγγραφή για τον «κουβά» (mydata_archive).
#[derive(Clone, Debug)]
pub struct Record {
    pub kind: &'static str,
    pub mark: String,
    pub endpoint: Option<&'static str>,
    pub invoice_mark: Option<String>,
    pub uid: Option<String>,
    pub issue_date: Option<String>,
    pub invoice_type: Option<String>,
    pub issuer_vat: Option<String>,
    pub counterpart_vat: Option<String>,
    pub event_date: Option<String>,
    pub amount: Option<f64>,
    pub xml: String,
}

#[derive(Default)]
pub struct Book {
    /// Πρώτα τα αχαρακτήριστα, μετά τα χαρακτηρισμένα.
    pub docs: Vec<Doc>,
    pub cancelled: HashSet<String>,
}

/// Τι ζητάμε από το myDATA.
#[derive(Clone, Copy, Debug)]
pub enum Span {
    /// Ημερομηνία έκδοσης στο [από, έως]· προαιρετικά μόνο το ένα βιβλίο.
    Period(NaiveDate, NaiveDate, Option<Kind>),
    /// Ό,τι διαβιβάστηκε μετά το MARK κάθε endpoint, χωρίς φίλτρο ημερομηνίας (τα MARK είναι χρονολογικά).
    After { transmitted: u64, received: u64 },
}

/// Τα MARK μιας απάντησης: το μεγαλύτερο, των παραστατικών, και όσων αφορούν χαρακτηρισμοί/ακυρώσεις.
#[derive(Default)]
pub struct Seen {
    pub top: u64,
    pub docs: HashSet<String>,
    pub refs: HashSet<String>,
}

impl Seen {
    fn add(&mut self, xml: &Document) {
        for n in xml.descendants().filter(|n| n.is_element()) {
            let value = n.text().unwrap_or("").trim();
            let tag = n.tag_name().name();
            if ["mark", "classificationMark", "cancellationMark"].contains(&tag) {
                self.top = self.top.max(value.parse().unwrap_or(0));
            }
            if tag == "mark" && n.parent().is_some_and(|p| is(p, "invoice")) {
                self.docs.insert(value.to_string());
            } else if tag == "invoiceMark" && !value.is_empty() {
                self.refs.insert(value.to_string());
            }
        }
    }
}

pub struct Fetched {
    pub span: Span,
    pub transmitted: Seen,
    pub received: Seen,
    pub income: Book,
    pub expense: Book,
    pub records: Vec<Record>,
    /// Οι χαρακτηρισμοί της πύλης δεν ήρθαν: μένουν ως έχουν ως την επόμενη ανάκτηση.
    pub portal_failed: bool,
}

type ClsMap = HashMap<String, (Vec<Value>, String)>;

/// Διακίνηση και αποδείξεις POS: ούτε έσοδο ούτε έξοδο.
const OFF_BOOKS: [&str; 3] = ["9.3", "8.4", "8.5"];
/// Έξοδα που διαβιβάζει ο ίδιος ο λήπτης (έρχονται από το RequestTransmittedDocs).
const SELF_EXPENSE: [&str; 19] = [
    "13.1", "13.2", "13.3", "13.4", "13.30", "13.31", "14.1", "14.2", "14.3", "14.4", "14.5", "14.30", "14.31",
    "15.1", "16.1", "17.1", "17.2", "17.5", "17.6",
];
/// (taxType, πεδίο ποσού, πεδίο κατηγορίας) των φόρων γραμμής.
const LINE_TAXES: [(&str, &str, &str); 5] = [
    ("1", "withheldAmount", "withheldPercentCategory"),
    ("2", "feesAmount", "feesPercentCategory"),
    ("3", "otherTaxesAmount", "otherTaxesPercentCategory"),
    ("4", "stampDutyAmount", "stampDutyPercentCategory"),
    ("5", "deductionsAmount", ""),
];
const EXTRA_TAGS: [&str; 5] =
    ["totalWithheldAmount", "totalOtherTaxesAmount", "totalStampDutyAmount", "totalFeesAmount", "totalDeductionsAmount"];

impl Doc {
    fn off_books(&self) -> bool {
        OFF_BOOKS.contains(&self.type_code())
    }

    fn type_code(&self) -> &str {
        self.invoice_type.as_deref().unwrap_or("")
    }

    /// Έξοδο που διαβιβάζουμε εμείς: 13.x–17.x, τίτλοι κτήσης 3.x, αυτοτιμολόγηση.
    pub fn self_issued(&self) -> bool {
        SELF_EXPENSE.contains(&self.type_code()) || self.type_code().split('.').next() == Some("3") || self.self_pricing
    }

    /// Διαβίβαση από λήπτη λόγω παράλειψης εκδότη: εκδότης είναι ο προμηθευτής, άρα έξοδο.
    fn by_recipient(&self, own_vat: &str) -> bool {
        self.issuer.0.as_deref().is_some_and(|v| !v.is_empty() && v != own_vat)
    }

    /// Ημερομηνία έκδοσης στο [from, to]· χωρίς αναγνώσιμη ημερομηνία: ναι.
    fn in_range(&self, from: NaiveDate, to: NaiveDate) -> bool {
        let day = self.date.as_deref().and_then(|d| d.get(..10)).and_then(|d| d.parse::<NaiveDate>().ok());
        day.is_none_or(|d| (from..=to).contains(&d))
    }

    fn line_cls(&self) -> Vec<Value> {
        self.lines.iter().flat_map(|l| l["classifications"].as_array().cloned().unwrap_or_default()).collect()
    }

    fn embedded_expense_cls(&self) -> bool {
        self.summary_expense_cls || self.lines.iter().any(|l| l["has_expenses_classification"] == true)
    }
}

pub fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|c| c.tag_name().name() == name)
}

/// Κείμενο στο μονοπάτι (local names, ανοχή σε namespaces)· None αν λείπει το στοιχείο.
fn get(node: Node, path: &[&str]) -> Option<String> {
    path.iter().try_fold(node, |n, name| child(n, name)).map(|n| n.text().unwrap_or("").trim().to_string())
}

pub fn text(node: Node, path: &[&str]) -> String {
    get(node, path).unwrap_or_default()
}

fn full(node: Node, path: &[&str]) -> Option<String> {
    get(node, path).filter(|s| !s.is_empty())
}

fn num(s: &str) -> Option<f64> {
    s.parse().ok()
}

fn amount(node: Node, path: &[&str]) -> Option<f64> {
    get(node, path).and_then(|t| num(&t))
}

fn is(node: Node, name: &str) -> bool {
    node.tag_name().name() == name
}

/// Το στοιχείο ως αυτοτελές XML: στην αρχική ετικέτα προστίθενται τα namespaces που είχε δηλωμένα η σελίδα.
fn standalone(page: &str, el: Node) -> String {
    let raw = &page[el.range()];
    let name_end = raw.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(raw.len());
    let tag = &raw[..raw.find('>').unwrap_or(raw.len())];
    let mut out = raw[..name_end].to_string();
    for ns in el.namespaces().filter(|n| n.name() != Some("xml")) {
        let attr = ns.name().map_or("xmlns=".to_string(), |n| format!("xmlns:{n}="));
        if !tag.contains(&attr) {
            out += &format!(" {attr}\"{}\"", ns.uri().replace('&', "&amp;").replace('"', "&quot;"));
        }
    }
    out + &raw[name_end..]
}

/// {"type", "category", "amount"} από τα παιδιά ενός στοιχείου χαρακτηρισμού.
fn cls_entry(node: Node, mut entry: Map<String, Value>) -> Map<String, Value> {
    for n in node.children() {
        let value = n.text().map(|t| t.trim());
        match n.tag_name().name() {
            "classificationType" => entry.insert("type".into(), json!(value)),
            "classificationCategory" => entry.insert("category".into(), json!(value)),
            "amount" => entry.insert("amount".into(), json!(value.and_then(num))),
            _ => None,
        };
    }
    entry
}

fn embedded(parent: Node, tag: &str) -> Vec<Value> {
    parent.children().filter(|n| is(*n, tag)).map(|n| cls_entry(n, Map::new())).filter(|e| !e.is_empty()).map(Value::Object).collect()
}

fn with_line(mut entry: Value, line: Value) -> Value {
    entry["line"] = line;
    entry
}

fn parse_invoice(page: &str, inv: Node) -> Doc {
    // Η επωνυμία όπως ήρθε, με τα κενά της: έτσι την κρατά και το mydata-classifier.
    let name = |tag: &str| child(inv, tag).and_then(|p| child(p, "name")).map(|n| n.text().unwrap_or("").to_string());
    let party = |tag: &str| (get(inv, &[tag, "vatNumber"]), name(tag));
    let head = |tag: &str| get(inv, &["invoiceHeader", tag]);
    let summary = child(inv, "invoiceSummary");
    let nonzero = |v: &Option<f64>| v.is_some_and(|v| v != 0.0);

    let (mut lines, mut income, mut has_income) = (vec![], vec![], false);
    for det in inv.children().filter(|n| is(*n, "invoiceDetails")) {
        let number = get(det, &["lineNumber"]).and_then(|t| t.parse::<i64>().ok()).unwrap_or(1);
        let expense = embedded(det, "expensesClassification");
        for entry in embedded(det, "incomeClassification") {
            has_income = true;
            income.push(with_line(entry, json!(number)));
        }
        let taxes: Vec<Value> = LINE_TAXES
            .iter()
            .map(|(code, tag, category)| (code, amount(det, &[tag]), text(det, &[category])))
            .filter(|(_, value, _)| nonzero(value))
            .map(|(code, value, category)| json!({"type": code, "category": category, "amount": value}))
            .collect();
        lines.push(json!({
            "line_number": number,
            "net_value": amount(det, &["netValue"]).unwrap_or(0.0),
            "vat_amount": amount(det, &["vatAmount"]).unwrap_or(0.0),
            "vat_category": get(det, &["vatCategory"]),
            "has_expenses_classification": !expense.is_empty(),
            "classifications": expense,
            "taxes": taxes,
        }));
    }
    if let Some(s) = summary {
        has_income |= child(s, "incomeClassification").is_some();
        if income.is_empty() {
            income = embedded(s, "incomeClassification").into_iter().map(|e| with_line(e, Value::Null)).collect();
        }
    }
    let taxes = inv
        .children()
        .filter(|n| is(*n, "taxesTotals"))
        .flat_map(|t| t.children().filter(|n| n.is_element()))
        .filter(|t| nonzero(&amount(*t, &["taxAmount"])))
        .map(|t| {
            json!({"type": text(t, &["taxType"]), "category": text(t, &["taxCategory"]),
                   "base": amount(t, &["underlyingValue"]), "amount": amount(t, &["taxAmount"])})
        })
        .collect();
    let total = |tag: &str| summary.and_then(|s| amount(s, &[tag]));
    Doc {
        mark: text(inv, &["mark"]),
        uid: full(inv, &["uid"]),
        issuer: party("issuer"),
        counterpart: party("counterpart"),
        invoice_type: head("invoiceType"),
        series: head("series"),
        aa: head("aa"),
        date: head("issueDate"),
        net: total("totalNetValue"),
        vat: total("totalVatAmount"),
        gross: total("totalGrossValue"),
        extra: EXTRA_TAGS.map(|tag| summary.map(|s| amount(s, &[tag]).unwrap_or(0.0))),
        taxes,
        lines,
        xml: standalone(page, inv),
        cancelled: full(inv, &["cancelledByMark"]).is_some(),
        self_pricing: head("selfPricing").as_deref() == Some("true"),
        summary_expense_cls: summary.is_some_and(|s| child(s, "expensesClassification").is_some()),
        income_cls: has_income.then_some(income),
        ..Default::default()
    }
}

/// Οι χαρακτηρισμοί μέσα σε ένα παραστατικό ή μία υποβολή, στη μορφή του cls_json. Της σύνοψης μόνο αν δεν έχουν οι
/// γραμμές: αλλιώς είναι τα ίδια ποσά αθροισμένα.
pub fn classifications(xml: &str) -> Vec<Value> {
    let Ok(doc) = Document::parse(xml) else { return vec![] };
    let names = ["incomeClassification", "expensesClassification", "incomeClassificationDetailData", "expensesClassificationDetailData"];
    let (total, lines): (Vec<_>, Vec<_>) = doc
        .descendants()
        .filter(|n| names.contains(&n.tag_name().name()))
        .partition(|n| n.parent().is_some_and(|p| is(p, "invoiceSummary")));
    let read = |n: Node| {
        let line = n.parent().and_then(|p| full(p, &["lineNumber"])).and_then(|l| l.parse::<i64>().ok());
        Value::Object(cls_entry(n, Map::from_iter([("line".to_string(), json!(line))])))
    };
    let all: Vec<_> = if lines.is_empty() { total } else { lines }.into_iter().map(read).collect();
    let mode = text(doc.root_element(), &["transactionMode"]);
    if all.is_empty() && ["1", "2"].contains(&mode.as_str()) { vec![json!({"transaction_mode": mode})] } else { all }
}

/// MARK → (χαρακτηρισμοί, MARK χαρακτηρισμού) από τις ξεχωριστές υποβολές· η νεότερη αντικαθιστά την παλιά.
fn submissions(xml: &Document, income: bool, out: &mut ClsMap) {
    let (doc, item, details, data) = if income {
        ("incomeClassificationsDoc", "incomeInvoiceClassification", "invoicesIncomeClassificationDetails", "incomeClassificationDetailData")
    } else {
        ("expensesClassificationsDoc", "expensesInvoiceClassification", "invoicesExpensesClassificationDetails", "expensesClassificationDetailData")
    };
    for cls in xml.descendants().filter(|n| is(*n, doc)).flat_map(|d| d.children().filter(|n| is(*n, item))) {
        let mut entries = vec![];
        for det in cls.children().filter(|n| is(*n, details)) {
            let mut line = Value::Null;
            for node in det.children() {
                if is(node, "lineNumber") {
                    line = json!(node.text().and_then(|t| t.trim().parse::<i64>().ok()));
                } else if is(node, data) {
                    let entry = cls_entry(node, Map::from_iter([("line".to_string(), line.clone())]));
                    if ["type", "category"].iter().any(|k| entry.get(*k).and_then(Value::as_str).is_some_and(|s| !s.is_empty())) {
                        entries.push(Value::Object(entry));
                    }
                }
            }
        }
        // Σκέτη απόρριψη (1) / απόκλιση (2), χωρίς αναλυτικά στοιχεία.
        let mode = text(cls, &["transactionMode"]);
        if !income && entries.is_empty() && ["1", "2"].contains(&mode.as_str()) {
            entries.push(json!({"transaction_mode": mode}));
        }
        if let Some(mark) = full(cls, &["invoiceMark"]) {
            out.insert(mark, (entries, text(cls, &["classificationMark"])));
        }
    }
}

fn cancellations(xml: &Document, out: &mut HashSet<String>) {
    let docs = xml.descendants().filter(|n| is(*n, "cancelledInvoicesDoc"));
    out.extend(docs.flat_map(|d| d.descendants().filter(|n| is(*n, "invoiceMark"))).filter_map(|n| n.text()).map(|t| t.trim().to_string()));
}

/// Όλες οι εγγραφές ενός XML (σελίδα του myDATA ή αποθηκευμένο raw_xml / cls_xml) για τον κουβά.
pub fn records(page: &str, endpoint: Option<Endpoint>) -> Result<Vec<Record>> {
    let xml = parse(page)?;
    let name = endpoint.map(|e| match e {
        Endpoint::RequestDocs => "RequestDocs",
        _ => "RequestTransmittedDocs",
    });
    let record = |el: Node| {
        let (kind, mark_tag) = match el.tag_name().name() {
            "invoice" => ("invoice", "mark"),
            "expensesInvoiceClassification" => ("expenses_cls", "classificationMark"),
            "incomeInvoiceClassification" => ("income_cls", "classificationMark"),
            "cancelledInvoice" => ("cancel", "cancellationMark"),
            _ => return None,
        };
        let inv = kind == "invoice";
        let of_invoice = |path: &[&str]| if inv { full(el, path) } else { None };
        let date = of_invoice(&["invoiceHeader", "issueDate"]);
        let amounts: Vec<f64> = el.descendants().filter(|n| is(*n, "amount")).map(|n| n.text().and_then(|t| num(t.trim())).unwrap_or(0.0)).collect();
        Some(Record {
            kind,
            mark: full(el, &[mark_tag])?,
            endpoint: name,
            invoice_mark: if inv { None } else { full(el, &["invoiceMark"]) },
            uid: of_invoice(&["uid"]),
            invoice_type: of_invoice(&["invoiceHeader", "invoiceType"]),
            issuer_vat: of_invoice(&["issuer", "vatNumber"]),
            counterpart_vat: of_invoice(&["counterpart", "vatNumber"]),
            event_date: if inv { date.clone() } else { full(el, &["cancellationDate"]) },
            issue_date: date,
            amount: if inv { amount(el, &["invoiceSummary", "totalGrossValue"]) } else { (!amounts.is_empty()).then(|| amounts.iter().sum()) },
            xml: standalone(page, el),
        })
    };
    Ok(xml.descendants().filter_map(record).collect())
}

fn parse(page: &str) -> Result<Document<'_>> {
    Document::parse(page).map_err(|e| format!("Μη αναγνώσιμη απάντηση του myDATA: {e}"))
}

type Params = Vec<(&'static str, String)>;

/// Όλες οι σελίδες μιας κλήσης.
fn pages(get: &mut impl FnMut(Endpoint, &[(&str, String)]) -> Result<String>, endpoint: Endpoint, base: Params) -> Result<Vec<String>> {
    let (mut out, mut token) = (vec![], None);
    loop {
        let mut params = base.clone();
        if let Some((partition, row)) = &token {
            params.push(("nextPartitionKey", String::clone(partition)));
            params.push(("nextRowKey", String::clone(row)));
        }
        let page = get(endpoint, &params)?;
        let next = {
            let xml = parse(&page)?;
            let last = |tag: &str| xml.descendants().filter(|n| is(*n, tag)).last().and_then(|n| n.text()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
            last("nextPartitionKey").zip(last("nextRowKey"))
        };
        out.push(page);
        if next.is_none() {
            return Ok(out);
        }
        if next == token {
            return Err("Το myDATA επέστρεψε δύο φορές την ίδια σελίδα.".into());
        }
        token = next;
    }
}

/// Χαρακτηρισμοί από RequestE3Info + RequestVatInfo (και όσοι έγιναν στην πύλη). Επίπεδο παραστατικού (line null).
fn portal(get: &mut impl FnMut(Endpoint, &[(&str, String)]) -> Result<String>, from: NaiveDate, to: NaiveDate) -> Result<HashMap<String, Vec<Value>>> {
    let day = |d: NaiveDate| d.format("%d/%m/%Y").to_string();
    let mut info = |endpoint| -> Result<Vec<Vec<(String, String)>>> {
        let mut rows = vec![];
        for page in pages(get, endpoint, vec![("dateFrom", day(from)), ("dateTo", day(to)), ("GroupedPerDay", "false".into())])? {
            let xml = parse(&page)?;
            for rec in xml.root_element().children().filter(|n| n.is_element() && !n.tag_name().name().to_lowercase().contains("continuation")) {
                let fields = rec.children().filter(|n| n.is_element());
                rows.push(fields.map(|n| (n.tag_name().name().to_string(), n.text().unwrap_or("").trim().to_string())).collect());
            }
        }
        Ok(rows)
    };
    let value = |row: &[(String, String)], key: &str| row.iter().rfind(|(k, v)| k == key && !v.is_empty()).map(|(_, v)| v.clone());
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    for row in info(Endpoint::RequestE3Info)? {
        let (kind, category) = (value(&row, "V_Class_Type"), value(&row, "V_Class_Category"));
        // «ΜΗ ΧΑΡΑΚΤΗΡΙΣΜΕΝΑ ΕΞΟΔΑ» αντί για κωδικό: δεν είναι χαρακτηρισμός.
        if category.as_deref().is_some_and(|c| !c.starts_with("category")) || (kind.is_none() && category.is_none()) {
            continue;
        }
        let Some(mark) = value(&row, "V_Mark") else { continue };
        let entry = json!({"line": null, "type": kind, "category": category, "amount": value(&row, "V_Class_Value").and_then(|v| num(&v))});
        let entries = out.entry(mark).or_default();
        if !entries.contains(&entry) {
            entries.push(entry); // η ΑΑΔΕ δίνει κάποτε την ίδια εγγραφή πολλές φορές
        }
    }
    for row in info(Endpoint::RequestVatInfo)? {
        if let Some(entries) = value(&row, "Mark").and_then(|m| out.get_mut(&m)) {
            let vat = row.iter().filter(|(k, v)| k.starts_with("Vat36") && !v.is_empty());
            let new: Vec<_> = vat.map(|(k, v)| json!({"line": null, "type": format!("VAT_{}", &k[3..]), "amount": num(v)})).filter(|e| !entries.contains(e)).collect();
            entries.extend(new);
        }
    }
    Ok(out)
}

/// (τύπος, κατηγορία) → σύνολο σε λεπτά, για σύγκριση χαρακτηρισμών.
fn cls_totals(entries: &[Value]) -> HashMap<(String, String), i64> {
    let mut sums: HashMap<_, f64> = HashMap::new();
    for e in entries.iter().filter(|e| e["transaction_mode"].is_null()) {
        let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
        *sums.entry((s("type"), s("category"))).or_default() += e["amount"].as_f64().unwrap_or(0.0).abs();
    }
    sums.into_iter().map(|(k, v)| (k, (v * 100.0).round() as i64)).collect()
}

/// Κάθε MARK μία φορά, το πρώτο.
fn unique(docs: Vec<Doc>) -> Vec<Doc> {
    let mut seen = HashSet::new();
    docs.into_iter().filter(|d| seen.insert(d.mark.clone())).collect()
}

/// Έσοδα & έξοδα του `span`. `get` = μία σελίδα: (endpoint, params) → XML.
pub fn fetch(
    mut get: impl FnMut(Endpoint, &[(&str, String)]) -> Result<String>,
    own_vat: &str,
    span: Span,
    today: NaiveDate,
) -> Result<Fetched> {
    let period = |from: NaiveDate, to: NaiveDate| -> Params {
        vec![("mark", "0".into()), ("dateFrom", from.format("%d/%m/%Y").to_string()), ("dateTo", to.format("%d/%m/%Y").to_string())]
    };
    let (sent_query, received_query, only) = match span {
        // Οι δικές μας διαβιβάσεις έως σήμερα: μεταγενέστερος χαρακτηρισμός/ακύρωση έρχεται μόνο έτσι.
        Span::Period(from, to, only) => (period(from, today), period(from, to), only),
        Span::After { transmitted, received } => (vec![("mark", transmitted.to_string())], vec![("mark", received.to_string())], None),
    };
    let inside = |d: &Doc| if let Span::Period(from, to, _) = span { d.in_range(from, to) } else { true };
    let transmitted = pages(&mut get, Endpoint::RequestTransmittedDocs, sent_query)?;
    let received = if only == Some(Kind::Income) { vec![] } else { pages(&mut get, Endpoint::RequestDocs, received_query)? };
    let (mut seen_sent, mut seen_received) = (Seen::default(), Seen::default());

    let (mut income, mut expense) = (Book::default(), Book::default());
    let (mut income_cls, mut sent_cls, mut cls) = (ClsMap::new(), ClsMap::new(), ClsMap::new());
    let (mut sales, mut purchases, mut own_expenses, mut all) = (vec![], vec![], vec![], vec![]);
    for page in &transmitted {
        let xml = parse(page)?;
        seen_sent.add(&xml);
        for doc in xml.descendants().filter(|n| is(*n, "invoice")).map(|n| parse_invoice(page, n)) {
            if doc.self_issued() || (doc.by_recipient(own_vat) && !doc.off_books()) {
                own_expenses.push(doc);
            } else if !doc.off_books() && inside(&doc) {
                if doc.cancelled {
                    income.cancelled.insert(doc.mark);
                } else {
                    sales.push(doc);
                }
            }
        }
        submissions(&xml, true, &mut income_cls);
        submissions(&xml, false, &mut sent_cls);
        cancellations(&xml, &mut income.cancelled);
        cancellations(&xml, &mut expense.cancelled);
        all.extend(records(page, Some(Endpoint::RequestTransmittedDocs))?);
    }
    for page in &received {
        let xml = parse(page)?;
        seen_received.add(&xml);
        for doc in xml.descendants().filter(|n| is(*n, "invoice")).map(|n| parse_invoice(page, n)) {
            // Λήπτης άλλος (π.χ. 13.1 πελάτη για δική μας λιανική): έξοδο δικό του.
            if doc.counterpart.0.as_deref().is_some_and(|v| !v.is_empty() && v != own_vat) {
                expense.cancelled.insert(doc.mark);
            } else {
                purchases.push(doc);
            }
        }
        submissions(&xml, false, &mut cls);
        cancellations(&xml, &mut expense.cancelled);
        all.extend(records(page, Some(Endpoint::RequestDocs))?);
    }
    if sales.iter().chain(&purchases).chain(&own_expenses).any(|d| d.mark.is_empty()) {
        return Err("Το myDATA επέστρεψε παραστατικό χωρίς MARK.".into());
    }

    for mut doc in unique(sales).into_iter().filter(|d| !income.cancelled.contains(&d.mark)).collect::<Vec<_>>() {
        if let Some((entries, mark)) = income_cls.remove(&doc.mark) {
            (doc.cls, doc.cls_mark, doc.classified) = (entries, mark, true);
        } else if let Some(entries) = doc.income_cls.take() {
            (doc.cls, doc.cls_mark, doc.classified) = (entries, doc.mark.clone(), true);
        }
        income.docs.push(doc);
    }

    cls.extend(sent_cls); // οι δικές μας υποβολές υπερισχύουν
    let mut portal_failed = false;
    let (mut docs, own_expenses) = (unique(purchases), unique(own_expenses));
    let days = docs.iter().chain(&own_expenses).filter(|d| !cls.contains_key(&d.mark));
    let days: Vec<Option<NaiveDate>> = days.map(|d| d.date.as_deref().and_then(|d| d.get(..10)?.parse().ok())).collect();
    let portal_span = match span {
        Span::Period(from, to, _) => (!days.is_empty()).then_some((from, to)),
        Span::After { .. } => days.iter().flatten().min().zip(days.iter().flatten().max()).map(|(a, z)| (*a, *z)),
    };
    if let Some((from, to)) = portal_span.filter(|_| only != Some(Kind::Income)) {
        let found = portal(&mut get, from, to).unwrap_or_else(|_| {
            portal_failed = true;
            HashMap::new()
        });
        for doc in docs.iter().chain(&own_expenses).filter(|d| !cls.contains_key(&d.mark)).collect::<Vec<_>>() {
            // Στα ενσωματωμένα μόνο αν διαφέρει: το E3Info επιστρέφει και τον ίδιο τον ενσωματωμένο.
            if let Some(entries) = found.get(&doc.mark)
                && !(doc.embedded_expense_cls() && cls_totals(entries) == cls_totals(&doc.line_cls()))
            {
                cls.insert(doc.mark.clone(), (entries.clone(), String::new()));
            }
        }
    }
    docs.extend(own_expenses.into_iter().filter(|d| inside(d)));
    let mut docs = unique(docs);
    expense.cancelled.extend(docs.iter().filter(|d| d.cancelled).map(|d| d.mark.clone()));
    docs.retain(|d| !d.off_books() && !expense.cancelled.contains(&d.mark));
    for doc in &mut docs {
        if let Some((entries, mark)) = cls.get(&doc.mark) {
            (doc.cls, doc.cls_mark, doc.classified) = (entries.clone(), mark.clone(), true);
        } else if doc.embedded_expense_cls() {
            (doc.cls, doc.cls_mark, doc.classified) = (doc.line_cls(), doc.mark.clone(), true);
        }
    }
    expense.docs = docs;
    for book in [&mut income, &mut expense] {
        book.docs.sort_by_key(|d| d.classified); // σταθερή ταξινόμηση
    }
    match only {
        Some(Kind::Income) => expense = Book::default(),
        Some(Kind::Expense) => income = Book::default(),
        None => {}
    }
    Ok(Fetched { span, transmitted: seen_sent, received: seen_received, income, expense, records: all, portal_failed })
}

fn agent(timeout: u64) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    // Πιστοποιητικά των Windows: δουλεύει και πίσω από antivirus/proxy που ελέγχει HTTPS.
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(0) // τα κλειδιά δεν ακολουθούν ανακατεύθυνση σε άλλον host
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(timeout)))
        .build()
        .into()
}

pub struct Client {
    agent: ureq::Agent,
    base: &'static str,
    user_id: String,
    key: String,
}

impl Client {
    pub fn new(user_id: &str, key: &str, prod: bool) -> Self {
        Client {
            agent: agent(120),
            base: if prod { "https://mydatapi.aade.gr/myDATA/" } else { "https://mydataapidev.aade.gr/" },
            user_id: user_id.into(),
            key: key.into(),
        }
    }

    /// Η μοναδική κλήση προς την ΑΑΔΕ. Προσωρινά 502/503/504: έως 3 νέες προσπάθειες (1, 2, 4 δλ).
    pub fn get(&self, endpoint: Endpoint, params: &[(&str, String)]) -> Result<String> {
        let url = format!("{}{endpoint:?}", self.base);
        let mut wait = 1;
        loop {
            let mut resp = self
                .agent
                .get(&url)
                .query_pairs(params.iter().map(|(k, v)| (*k, v.as_str())))
                .header("aade-user-id", &self.user_id)
                .header("Ocp-Apim-Subscription-Key", &self.key)
                .call()
                .map_err(|e| format!("Σφάλμα επικοινωνίας με το myDATA: {e}"))?;
            let status = resp.status().as_u16();
            if matches!(status, 502..=504) && wait <= 4 {
                std::thread::sleep(Duration::from_secs(wait));
                wait *= 2;
                continue;
            }
            let body = resp.body_mut().with_config().limit(1 << 30).read_to_string();
            return match status {
                200 => body.map_err(|e| format!("Η απάντηση του myDATA διακόπηκε: {e}")),
                401 | 403 => Err(format!("Μη έγκυρα κλειδιά myDATA (HTTP {status}). Έλεγξε User ID, Subscription Key και περιβάλλον.")),
                500.. => Err(format!("Το myDATA δεν απάντησε (HTTP {status}). Προσωρινό πρόβλημα της ΑΑΔΕ, δοκίμασε ξανά σε λίγο.")),
                _ => Err(format!("HTTP {status}: {}", body.unwrap_or_default().chars().take(300).collect::<String>())),
            };
        }
    }
}

/// Επωνυμίες ελληνικών ΑΦΜ από το VIES (το myDATA δεν τις δίνει). Βοηθητικό: ό,τι αποτύχει απλώς λείπει.
pub fn vies_names(vats: &[String]) -> Vec<(String, String)> {
    let agent = agent(15);
    let lookup = |vat: &String| -> Option<(String, String)> {
        let url = format!("https://ec.europa.eu/taxation_customs/vies/rest-api/ms/EL/vat/{vat}");
        let mut resp = agent.get(&url).header("Accept", "application/json").call().ok()?;
        let json: serde_json::Value = resp.body_mut().read_json().ok()?;
        let name = json["name"].as_str()?.trim();
        (!name.is_empty() && name != "---").then(|| (vat.clone(), name.to_string()))
    };
    std::thread::scope(|s| {
        let workers: Vec<_> = vats
            .chunks(vats.len().div_ceil(8).max(1))
            .map(|chunk| s.spawn(move || chunk.iter().filter_map(lookup).collect::<Vec<_>>()))
            .collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &str = "123456789";

    fn inv(mark: &str, issuer: &str, counterpart: &str, typ: &str, date: &str, extra: &str) -> String {
        let party = |tag: &str, vat: &str| if vat.is_empty() { String::new() } else { format!("<{tag}><vatNumber>{vat}</vatNumber></{tag}>") };
        format!(
            "<invoice><mark>{mark}</mark>{extra}{}{}<invoiceHeader><issueDate>{date}</issueDate><invoiceType>{typ}</invoiceType></invoiceHeader>\
             <invoiceDetails><lineNumber>1</lineNumber><netValue>100.10</netValue></invoiceDetails></invoice>",
            party("issuer", issuer),
            party("counterpart", counterpart)
        )
    }

    fn page(body: &str) -> String {
        format!("<RequestedDoc xmlns=\"http://www.aade.gr/myDATA/invoice/v1.0\" xmlns:icls=\"urn:icls\">{body}</RequestedDoc>")
    }

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn routes_pages_cancellations_and_classifications() {
        let (supplier, d) = ("800000000", "2026-01-10");
        let mut calls = vec![];
        let f = fetch(
            |ep, params| {
                calls.push(format!("{ep:?} {}", params.iter().find(|(k, _)| *k == "dateTo").unwrap().1));
                assert!(params.iter().all(|(k, _)| *k != "entityVatNumber"));
                Ok(match (ep, params.len()) {
                    (Endpoint::RequestTransmittedDocs, 3) => page(&(
                        inv("1", OWN, "111111111", "1.1", d, "")            // έσοδο
                        + &inv("2", OWN, "", "17.1", d, "")                 // μισθοδοσία → έξοδο
                        + &inv("3", supplier, OWN, "2.1", d, "")            // διαβίβαση από λήπτη → έξοδο
                        + &inv("4", OWN, "111111111", "9.3", d, "")         // διακίνηση → εκτός
                        + &inv("5", OWN, "111111111", "1.1", "2026-02-01", "") // εκτός διαστήματος
                        + &inv("6", OWN, "111111111", "1.1", d, "<cancelledByMark>60</cancelledByMark>")
                        + "<expensesClassificationsDoc><expensesInvoiceClassification><invoiceMark>20</invoiceMark>\
                           <classificationMark>70</classificationMark><transactionMode>1</transactionMode></expensesInvoiceClassification></expensesClassificationsDoc>\
                           <continuationToken><nextPartitionKey>p</nextPartitionKey><nextRowKey>r</nextRowKey></continuationToken>")),
                    (Endpoint::RequestTransmittedDocs, 5) => page(&(
                        inv("7", OWN, "", "11.1", d, "") + &inv("9", OWN, "", "11.1", d, "")
                        + "<cancelledInvoicesDoc><cancelledInvoice><invoiceMark>9</invoiceMark></cancelledInvoice></cancelledInvoicesDoc>")),
                    (Endpoint::RequestDocs, _) => page(&(
                        inv("20", supplier, OWN, "1.1", d, "")
                        + &inv("21", OWN, supplier, "13.1", d, "")          // έξοδο άλλου
                        + &inv("22", supplier, "", "8.4", d, ""))),         // POS
                    (Endpoint::RequestE3Info, _) => "<R><I><V_Mark>3</V_Mark><V_Class_Category>category2_5</V_Class_Category><V_Class_Value>5</V_Class_Value></I></R>".into(),
                    (Endpoint::RequestVatInfo, _) => "<R/>".into(),
                    _ => unreachable!(),
                })
            },
            OWN,
            Span::Period(day("2026-01-01"), day("2026-01-31"), None),
            day("2026-03-05"),
        )
        .unwrap();
        let marks = |b: &Book| b.docs.iter().map(|d| (d.mark.clone(), d.classified)).collect::<Vec<_>>();
        let row = |m: &str, c| (m.to_string(), c);
        assert_eq!(marks(&f.income), [row("1", false), row("7", false)]);
        assert_eq!(marks(&f.expense), [row("2", false), row("20", true), row("3", true)]);
        assert_eq!(f.expense.docs[1].cls, [json!({"transaction_mode": "1"})]);
        assert!(f.income.cancelled.contains("6") && f.income.cancelled.contains("9") && f.expense.cancelled.contains("21"));
        // Διαβιβάσεις έως σήμερα, τα υπόλοιπα έως το τέλος του διαστήματος.
        assert_eq!(calls[0], "RequestTransmittedDocs 05/03/2026");
        assert!(calls[2..].iter().all(|c| c.ends_with("31/01/2026")) && calls.len() == 5);
        let xml = Document::parse(&f.income.docs[0].xml).unwrap(); // αυτοτελές
        assert_eq!(text(xml.root_element(), &["mark"]), "1");
    }

    #[test]
    fn errors_are_not_swallowed() {
        let run = |body: String| fetch(|_, _| Ok(body.clone()), OWN, Span::Period(day("2026-01-01"), day("2026-01-31"), None), day("2026-01-31")).err();
        assert!(run("<html>".into()).is_some());
        assert!(run(page("<nextPartitionKey>p</nextPartitionKey><nextRowKey>r</nextRowKey>")).is_some()); // όχι ατέρμονος βρόχος
    }

    /// Πραγματική κλήση με ψεύτικα κλειδιά: TLS, host και μήνυμα 401. `cargo test -- --ignored live`
    #[test]
    #[ignore]
    fn live_rejects_bad_keys() {
        for prod in [true, false] {
            let err = Client::new("x", "x", prod).get(Endpoint::RequestDocs, &[("mark", "0".into())]).unwrap_err();
            assert!(err.contains("Μη έγκυρα κλειδιά"), "{err}");
        }
    }
}
