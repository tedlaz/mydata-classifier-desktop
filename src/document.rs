//! Προβολή ενός παραστατικού: στοιχεία, δέντρο όλων των πεδίων και στοιχισμένο XML.

use roxmltree::{Document, Node as Xml};
use serde_json::Value;
use slint::Model;

use crate::mydata::text;
use crate::names::{self, Names, find};
use crate::{GridCell, GridRow, Field, Node, Paper, PaperLine, Party, Rate, Tag, model, money, number};

fn coded(names: Names, code: &str) -> String {
    match find(names, code) {
        Some(name) => format!("{code} · {name}"),
        None => code.to_string(),
    }
}

fn field(label: impl Into<slint::SharedString>, value: impl Into<slint::SharedString>) -> Field {
    Field { label: label.into(), value: value.into() }
}

fn vat_rate(category: &str) -> &str {
    match category {
        "1" => "24%",
        "2" => "13%",
        "3" => "6%",
        "4" => "17%",
        "5" => "9%",
        "6" | "10" => "4%",
        "7" => "0%",
        "8" => "χωρίς",
        "9" => "3%",
        other => other,
    }
}

fn nonempty(s: String) -> Option<String> {
    Some(s).filter(|s| !s.is_empty())
}

fn number_of(n: Xml, tag: &str) -> f64 {
    text(n, &[tag]).parse().unwrap_or(0.0)
}

/// Τρόποι πληρωμής (κωδικός, ποσό) που γράφει το XML.
pub fn payments(xml: &str) -> Vec<(String, f64)> {
    let Ok(doc) = Document::parse(xml) else { return vec![] };
    doc.descendants().filter(|n| n.tag_name().name() == "paymentMethodDetails").map(|n| (text(n, &["type"]), number_of(n, "amount"))).collect()
}

/// Διόρθωση του χρήστη στον τρόπο πληρωμής, πάνω από όσους γράφει το XML.
pub fn choose_method(p: &mut Paper, code: &str) {
    let mut all = vec![tag(find(names::PAYMENT_METHODS, code).unwrap_or(code), "ορίστηκε στην εφαρμογή", None, 9)];
    all.extend(p.payments.iter());
    p.payments = model(all);
}

fn tag(head: impl Into<String>, body: impl Into<String>, amount: Option<f64>, tone: i32) -> Tag {
    Tag { head: head.into().into(), text: body.into().into(), amount: amount.map(money).unwrap_or_default().into(), scope: "".into(), tone }
}

fn date(iso: String) -> String {
    iso.split('-').rev().collect::<Vec<_>>().join("/")
}

/// Φόροι γραμμής: ετικέτα, πεδίο ποσού, πεδίο κατηγορίας, κωδικοί.
const LINE_TAXES: [(&str, &str, &str, Names); 5] = [
    ("Παρακράτηση", "withheldAmount", "withheldPercentCategory", names::WITHHELD),
    ("Τέλη", "feesAmount", "feesPercentCategory", names::FEES),
    ("Λοιποί φόροι", "otherTaxesAmount", "otherTaxesPercentCategory", names::OTHER_TAXES),
    ("Χαρτόσημο", "stampDutyAmount", "stampDutyPercentCategory", names::STAMP_DUTY),
    ("Κρατήσεις", "deductionsAmount", "", &[]),
];

/// Το παραστατικό όπως θα τυπωνόταν. `cls_json`: ο ισχύων χαρακτηρισμός της βάσης, μαζί με τον τοπικό του mydata-classifier.
/// `own`: το ΑΦΜ της εταιρείας.
pub fn paper(xml: &str, cls_json: &str, own: &str, name: impl Fn(&str) -> String) -> Result<Paper, String> {
    paper_split(xml, cls_json, own, name, "\n")
}

/// `split`: ανάμεσα σε όσα στο χαρτί πιάνουν δική τους σειρά το καθένα.
pub fn paper_split(xml: &str, cls_json: &str, own: &str, name: impl Fn(&str) -> String, split: &str) -> Result<Paper, String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let inv = doc.root_element();
    let head = |tag: &str| text(inv, &["invoiceHeader", tag]);
    let all = |parent: Xml<'_, '_>, tag: &str| -> Vec<String> {
        parent.children().filter(|n| n.tag_name().name() == tag).filter_map(|n| n.text()).map(|t| t.trim().to_string()).collect()
    };
    let party = |tag: &str| {
        let get = |path: &[&str]| text(inv, &[&[tag], path].concat());
        let vat = get(&["vatNumber"]);
        let country = nonempty(get(&["country"])).filter(|c| c != "GR").map(|c| coded(names::COUNTRIES, &c));
        let branch = nonempty(get(&["branch"])).filter(|b| b != "0").map(|b| format!("Εγκατάσταση {b}"));
        let lines = [place(inv, &[tag, "address"]), country, branch];
        Party {
            name: nonempty(get(&["name"])).or_else(|| nonempty(vat.clone()).map(|v| name(&v))).unwrap_or_default().into(),
            own: !vat.is_empty() && vat == own,
            vat: vat.into(),
            address: lines.into_iter().flatten().collect::<Vec<_>>().join(split).into(),
        }
    };

    // Χαρακτηρισμοί: κάτω από τη γραμμή τους, και αθροιστικά ανά κωδικό στο τέλος.
    let cls: Vec<Value> = serde_json::from_str(cls_json).unwrap_or_default();
    let nets: Vec<(String, f64)> = inv.children().filter(|n| n.tag_name().name() == "invoiceDetails").map(|n| (text(n, &["lineNumber"]), number_of(n, "netValue"))).collect();
    // Συχνά όλο το παραστατικό χαρακτηρίζεται πάνω στην πρώτη γραμμή: τα ποσά ξεπερνούν την αξία της (Ε3 και ΦΠΑ χωριστά).
    let scope = |e: &Value| {
        let Some(line) = e["line"].as_i64() else { return "στο σύνολο" };
        let vat = |x: &Value| x["type"].as_str().is_some_and(|t| t.starts_with("VAT"));
        let sum: f64 = cls.iter().filter(|x| x["line"] == e["line"] && vat(x) == vat(e)).filter_map(|x| x["amount"].as_f64()).sum();
        let net: f64 = nets.iter().filter(|(l, _)| *l == line.to_string()).map(|(_, net)| net).sum();
        if nets.len() > 1 && sum.abs() > net.abs() + 0.011 { "σε πολλές γραμμές" } else { "ανά γραμμή" }
    };
    let cls_tag = |e: &Value, amount: Option<f64>| {
        let get = |k: &str| e[k].as_str().unwrap_or_default();
        let (kind, category) = (get("type"), get("category"));
        let body = [find(names::CLS_TYPES, kind).map(String::from), nonempty(coded(names::CLS_CATEGORIES, category))];
        let mode = nonempty(get("transaction_mode").to_string()).map(|m| format!("Κατάσταση συναλλαγής: {}", coded(names::TRANSACTION_MODES, &m)));
        // Οι κωδικοί Φ2 (VAT_…) έχουν το χρώμα του ΦΠΑ.
        let tone = if mode.is_some() { 8 } else if kind.starts_with("VAT") { 3 } else { 6 };
        tag(kind, body.into_iter().chain([mode]).flatten().collect::<Vec<_>>().join(split), amount, tone)
    };
    let mut sums: Vec<(&Value, Option<f64>)> = vec![];
    for e in &cls {
        let same = |x: &Value| x["type"] == e["type"] && x["category"] == e["category"] && x["transaction_mode"] == e["transaction_mode"] && scope(x) == scope(e);
        match sums.iter_mut().find(|(x, _)| same(x)) {
            Some((_, sum)) => *sum = sum.zip(e["amount"].as_f64()).map(|(a, b)| a + b).or(*sum).or(e["amount"].as_f64()),
            None => sums.push((e, e["amount"].as_f64())),
        }
    }
    let summary = sums.iter().map(|(e, sum)| Tag { scope: scope(e).into(), ..cls_tag(e, *sum) }).collect();

    let (mut lines, mut rates): (_, Vec<(String, f64, f64)>) = (vec![], vec![]);
    for n in inv.children().filter(|n| n.tag_name().name() == "invoiceDetails") {
        let get = |tag: &str| text(n, &[tag]);
        // recType 7: αντίθετο πρόσημο αξιών.
        let sign = if get("recType") == "7" { -1.0 } else { 1.0 };
        let (net, vat, quantity) = (sign * number_of(n, "netValue"), sign * number_of(n, "vatAmount"), number_of(n, "quantity"));
        let rate = vat_rate(&get("vatCategory")).to_string();
        match rates.iter_mut().find(|(r, ..)| *r == rate) {
            Some((_, a, b)) => (*a, *b) = (*a + net, *b + vat),
            None => rates.push((rate.clone(), net, vat)),
        }
        let mut tags = vec![];
        if let Some(e) = nonempty(get("vatExemptionCategory")) {
            tags.push(tag("Χωρίς ΦΠΑ", coded(names::EXEMPTIONS, &e), None, 3));
        }
        if sign < 0.0 {
            tags.push(tag("Αφαιρείται", "Γραμμή με αντίθετο πρόσημο", None, 8));
        }
        for (label, field, category, codes) in LINE_TAXES {
            if number_of(n, field) != 0.0 {
                tags.push(tag(label, coded(codes, &get(category)), Some(number_of(n, field)), 5));
            }
        }
        // Όσοι καλύπτουν κι άλλες γραμμές είναι μόνο στο τέλος.
        let own = cls.iter().filter(|e| e["line"].as_i64().is_some_and(|l| l.to_string() == get("lineNumber")) && scope(e) == "ανά γραμμή");
        tags.extend(own.map(|e| cls_tag(e, e["amount"].as_f64())));
        lines.push(PaperLine {
            number: get("lineNumber").into(),
            code: get("itemCode").into(),
            description: [get("itemDescr"), get("lineComments")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(split).into(),
            quantity: get("quantity").replace('.', ",").into(),
            unit: find(names::UNITS, &get("measurementUnit")).unwrap_or_default().into(),
            // Το myDATA δεν έχει τιμή μονάδας· βγαίνει από την καθαρή αξία (μετά την έκπτωση).
            price: unit_price(net, quantity).into(),
            net: money(net).into(),
            rate: rate.into(),
            vat: money(vat).into(),
            gross: money(net + vat).into(),
            tags: model(tags),
        });
    }

    let mut info = vec![];
    let mut add = |label: &str, value: String| {
        if !value.is_empty() {
            info.push(field(label, value));
        }
    };
    add("Νόμισμα", Some(head("currency")).filter(|c| c != "EUR").map(|c| coded(names::CURRENCIES, &c)).unwrap_or_default());
    add("Ισοτιμία", Some(head("exchangeRate")).filter(|r| r.parse::<f64>().is_ok_and(|r| r != 1.0 && r != 0.0)).unwrap_or_default().replace('.', ","));
    let header = inv.children().find(|n| n.tag_name().name() == "invoiceHeader");
    let marks = |tag: &str| header.map(|h| all(h, tag).join(", ")).unwrap_or_default();
    add("Συσχετιζόμενα ΜΑΡΚ", marks("correlatedInvoices"));
    add("Συνδεδεμένα ΜΑΡΚ", marks("multipleConnectedMarks"));
    for n in header.iter().flat_map(|h| h.children()).filter(|n| n.tag_name().name() == "otherCorrelatedEntities") {
        let get = |tag: &str| text(n, &["entityData", tag]);
        let parts = [nonempty(get("vatNumber")), nonempty(get("name")), place(n, &["entityData", "address"])];
        add("Άλλη οντότητα", parts.into_iter().flatten().collect::<Vec<_>>().join(" · "));
    }

    let note = &["invoiceHeader", "otherDeliveryNoteHeader"];
    let moves = [
        ("Σκοπός", nonempty(head("movePurpose")).map(|p| coded(names::MOVE_PURPOSES, &p))),
        ("Τίτλος σκοπού", nonempty(head("otherMovePurposeTitle"))),
        ("Αποστολή", nonempty(format!("{} {}", date(head("dispatchDate")), head("dispatchTime")).trim().to_string())),
        ("Όχημα", nonempty(head("vehicleNumber"))),
        ("Φόρτωση", place(inv, &[note[0], note[1], "loadingAddress"])),
        ("Παράδοση", place(inv, &[note[0], note[1], "deliveryAddress"])),
    ];
    let moves = moves.into_iter().filter_map(|(label, v)| Some(field(label, v?))).collect();

    let mut notices = vec![];
    if let Some(by) = nonempty(text(inv, &["cancelledByMark"])) {
        notices.push(tag("ΑΚΥΡΩΜΕΝΟ", format!("από το ΜΑΡΚ {by}"), None, 8));
    }
    for (field, body) in [("vatPaymentSuspension", "Αναστολή καταβολής ΦΠΑ"), ("selfPricing", "Αυτοτιμολόγηση"), ("isDeliveryNote", "Και δελτίο αποστολής")] {
        if head(field) == "true" {
            notices.push(tag("", body, None, if field == "isDeliveryNote" { 10 } else { 5 }));
        }
    }

    let (mut payments, mut taxes) = (vec![], vec![]);
    for n in doc.descendants() {
        let get = |tag: &str| text(n, &[tag]);
        match n.tag_name().name() {
            "paymentMethodDetails" => {
                let method = find(names::PAYMENT_METHODS, &get("type")).map(String::from).unwrap_or_else(|| get("type"));
                let tip = Some(number_of(n, "tipAmount")).filter(|t| *t != 0.0).map(|t| format!("Φιλοδώρημα {}", money(t)));
                let more = [nonempty(get("paymentMethodInfo")), tip].into_iter().flatten().collect::<Vec<_>>().join(split);
                payments.push(tag(method, more, Some(number_of(n, "amount")), 9));
            }
            "taxes" => {
                let kind = get("taxType");
                let category = coded(tax_categories(&kind), &get("taxCategory"));
                let on = Some(number_of(n, "underlyingValue")).filter(|v| *v != 0.0).map(|v| format!("επί {}", money(v)));
                let kind = find(names::TAX_TYPES, &kind).map(String::from).unwrap_or(kind);
                taxes.push(tag(kind, [nonempty(category), on].into_iter().flatten().collect::<Vec<_>>().join(split), Some(number_of(n, "taxAmount")), 5));
            }
            _ => {}
        }
    }

    let sum = |tag: &str| text(inv, &["invoiceSummary", tag]).parse::<f64>().unwrap_or(0.0);
    let mut totals = vec![tag("Καθαρή αξία", "", Some(sum("totalNetValue")), 0), tag("ΦΠΑ", "", Some(sum("totalVatAmount")), 3)];
    for (label, field, sign) in [
        ("+ Τέλη", "totalFeesAmount", 1.0),
        ("+ Λοιποί φόροι", "totalOtherTaxesAmount", 1.0),
        ("+ Χαρτόσημο / Ψηφ. τέλος", "totalStampDutyAmount", 1.0),
        ("− Παρακρατήσεις", "totalWithheldAmount", -1.0),
        ("− Κρατήσεις", "totalDeductionsAmount", -1.0),
    ] {
        if sum(field) != 0.0 {
            totals.push(tag(label, "", Some(sign * sum(field)), 5));
        }
    }

    let kind = head("invoiceType");
    // Μόνο http(s): ο σύνδεσμος έρχεται από τον εκδότη και ανοίγει στον browser.
    let link = |tag: &str| {
        let url = text(inv, &[tag]);
        let web = ["https://", "http://"].iter().any(|p| url.to_ascii_lowercase().starts_with(p));
        slint::SharedString::from(if web { url } else { String::new() })
    };
    let code = nonempty(text(inv, &["qrCodeUrl"])).and_then(|url| qr(&url));
    Ok(Paper {
        title: find(names::INVOICE_TYPES, &kind).map(String::from).unwrap_or_else(|| "Παραστατικό".into()).into(),
        credit: crate::CREDIT.contains(&kind.as_str()),
        code: kind.into(),
        number: number(&head("series"), &head("aa")).into(),
        date: date(head("issueDate")).into(),
        issuer: party("issuer"),
        receiver: party("counterpart"),
        notices: model(notices),
        info: model(info),
        moves: model(moves),
        lines: model(lines),
        rates: model(rates.into_iter().map(|(rate, net, vat)| Rate { rate: rate.into(), net: money(net).into(), vat: money(vat).into() }).collect()),
        payments: model(payments),
        taxes: model(taxes),
        cls: model(summary),
        totals: model(totals),
        gross: money(sum("totalGrossValue")).into(),
        currency: Some(head("currency")).filter(|c| !c.is_empty() && c != "EUR").unwrap_or_else(|| "€".into()).into(),
        mark: text(inv, &["mark"]).into(),
        uid: text(inv, &["uid"]).into(),
        auth: text(inv, &["authenticationCode"]).into(),
        url: link("downloadingInvoiceUrl"),
        aade_url: link("qrCodeUrl"),
        cls_mark: "".into(),
        cls_origin: "".into(),
        has_qr: code.is_some(),
        qr: code.unwrap_or_default(),
    })
}

/// Δύο δεκαδικά, ή τέσσερα όταν τα δύο δεν δίνουν την καθαρή αξία (βίδες των 0,0056 €).
fn unit_price(net: f64, quantity: f64) -> String {
    if quantity <= 0.0 {
        return String::new();
    }
    let price = net / quantity;
    if ((price * 100.0).round() / 100.0 * quantity - net).abs() < 0.006 { money(price) } else { format!("{price:.4}").replace('.', ",") }
}

/// Διεύθυνση σε μία γραμμή.
fn place(n: Xml, path: &[&str]) -> Option<String> {
    let get = |tag: &str| text(n, &[path, &[tag]].concat());
    let join = |a: &str, b: &str| nonempty([get(a), Some(get(b)).filter(|v| v != "0").unwrap_or_default()].join(" ").trim().to_string());
    nonempty([join("street", "number"), join("postalCode", "city")].into_iter().flatten().collect::<Vec<_>>().join(", "))
}

/// Ένα pixel ανά τετραγωνάκι· το μεγεθύνει το Slint χωρίς εξομάλυνση.
fn qr(url: &str) -> Option<slint::Image> {
    let code = qrcodegen::QrCode::encode_text(url, qrcodegen::QrCodeEcc::Low).ok()?;
    let (margin, size) = (3, code.size());
    let side = (size + 2 * margin) as u32;
    let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(side, side);
    for (i, p) in pixels.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as i32 % side as i32 - margin, i as i32 / side as i32 - margin);
        *p = if code.get_module(x, y) { [0, 0, 0] } else { [255, 255, 255] }.into();
    }
    Some(slint::Image::from_rgb8(pixels))
}

fn tax_categories(kind: &str) -> Names {
    match kind {
        "1" => names::WITHHELD,
        "2" => names::FEES,
        "3" => names::OTHER_TAXES,
        "4" => names::STAMP_DUTY,
        _ => &[],
    }
}

/// Χρώμα (Tone) κάθε ομάδας στοιχείων· τα υπόλοιπα παίρνουν της ομάδας όπου ανήκουν.
fn group_tone(tag: &str) -> Option<i32> {
    Some(match tag {
        "issuer" => 3,
        "counterpart" => 7,
        "invoiceHeader" => 4,
        "otherDeliveryNoteHeader" | "otherTransportDetails" => 10,
        "paymentMethods" => 9,
        "invoiceDetails" => 2,
        "taxesTotals" => 5,
        "invoiceSummary" => 1,
        t if t.contains("lassification") && !t.starts_with("classification") => 6,
        _ => return None,
    })
}

/// Κάθε πεδίο του XML με ελληνική ετικέτα και την περιγραφή του κωδικού του, σε χρωματιστές ομάδες (βάθος 0). Όσα το
/// XML έχει έξω από ομάδα (UID, ΜΑΡΚ…) μαζεύονται στην πρώτη, «Ταυτότητα».
pub fn tree(xml: &str) -> Vec<Node> {
    fn walk(n: Xml, depth: i32, tone: i32, out: &mut Vec<Node>) {
        for c in n.children().filter(|c| c.is_element()) {
            let tag = c.tag_name().name();
            let value = c.text().unwrap_or("").trim();
            let codes: Names = match tag {
                "type" if n.tag_name().name() == "paymentMethodDetails" => names::PAYMENT_METHODS,
                "taxCategory" => tax_categories(&text(n, &["taxType"])),
                "invoiceType" => names::INVOICE_TYPES,
                "vatCategory" => names::VAT_CATEGORIES,
                "classificationType" => names::CLS_TYPES,
                "classificationCategory" => names::CLS_CATEGORIES,
                "taxType" => names::TAX_TYPES,
                "withheldPercentCategory" => names::WITHHELD,
                "feesPercentCategory" => names::FEES,
                "otherTaxesPercentCategory" => names::OTHER_TAXES,
                "stampDutyPercentCategory" => names::STAMP_DUTY,
                "measurementUnit" => names::UNITS,
                "vatExemptionCategory" => names::EXEMPTIONS,
                "transactionMode" => names::TRANSACTION_MODES,
                "movePurpose" => names::MOVE_PURPOSES,
                "country" => names::COUNTRIES,
                "currency" => names::CURRENCIES,
                "invoiceVariationType" => names::VARIATIONS,
                _ => &[],
            };
            let mut label = find(names::LABELS, tag).unwrap_or(tag).to_string();
            if ["invoiceDetails", "invoicesExpensesClassificationDetails", "invoicesIncomeClassificationDetails"].contains(&tag) {
                label = format!("{label} {}", text(c, &["lineNumber"]));
            }
            let tone = group_tone(tag).unwrap_or(tone);
            out.push(Node { depth, label: label.trim_end().into(), value: coded(codes, value).into(), tone, diff: false });
            walk(c, depth + 1, tone, out);
        }
    }
    let mut out = vec![];
    if let Ok(doc) = Document::parse(xml) {
        walk(doc.root_element(), 0, 0, &mut out);
    }
    let loose = |i: usize| out[i].depth == 0 && out.get(i + 1).is_none_or(|n| n.depth == 0);
    let (single, groups): (Vec<_>, Vec<_>) = (0..out.len()).partition(|&i| loose(i));
    let head = (!single.is_empty()).then(|| Node { label: "Ταυτότητα".into(), ..Default::default() });
    let single = single.into_iter().map(|i| Node { depth: 1, ..out[i].clone() });
    head.into_iter().chain(single).chain(groups.into_iter().map(|i| out[i].clone())).collect()
}

/// Τα στοιχεία του `tree` σε πυκνό πλέγμα έξι θέσεων: επικεφαλίδα, εκδότης και λήπτης δίπλα δίπλα, και οι άλλες ομάδες
/// με όσα χωρά κάθε σειρά. Μακριές τιμές πιάνουν μισή ή ολόκληρη σειρά, ώστε να μην κόβονται.
pub fn grid(nodes: &[Node]) -> Vec<GridRow> {
    const WIDTH: i32 = 6;
    let mut groups: Vec<&[Node]> = nodes.chunk_by(|_, next| next.depth > 0).collect();
    let is = |g: &[Node], tag: &str| g[0].label == find(names::LABELS, tag).unwrap_or(tag) && g[0].depth == 0;
    let (issuer, receiver) = (groups.iter().position(|g| is(g, "issuer")), groups.iter().position(|g| is(g, "counterpart")));
    if let (Some(i), Some(h)) = (issuer, groups.iter().position(|g| is(g, "invoiceHeader")))
        && i < h
    {
        // Πρώτα τι παραστατικό είναι, μετά ποιος και σε ποιον, και μετά τα υπόλοιπα.
        let head = groups.remove(h);
        let parties: Vec<_> = if receiver == Some(i + 1) { groups.drain(i..i + 2).collect() } else { vec![groups.remove(i)] };
        let at = i - groups[..i].iter().rev().take_while(|g| g[0].depth == 0).count();
        groups.splice(at..at, std::iter::once(head).chain(parties));
    }
    let cell = |n: &Node, span: i32| GridCell { label: n.label.clone(), value: n.value.clone(), tone: n.tone, head: n.depth <= 0, title: n.depth < 0, at: 0, span };
    let filler = |tone, span| GridCell { tone, span, ..Default::default() };
    let mut out: Vec<Vec<GridCell>> = vec![];
    let mut skip = false;
    for (i, g) in groups.iter().enumerate() {
        if std::mem::take(&mut skip) {
            continue;
        }
        if let Some(other) = groups.get(i + 1).filter(|o| is(g, "issuer") && is(o, "counterpart")) {
            skip = true;
            for r in 0..g.len().max(other.len()) {
                out.push([*g, *other].iter().map(|side| side.get(r).map_or(filler(side[0].tone, WIDTH / 2), |n| cell(n, WIDTH / 2))).collect());
            }
            continue;
        }
        out.push(vec![cell(&g[0], WIDTH)]);
        let mut row: Vec<GridCell> = vec![];
        let mut used = 0;
        for n in &g[1..] {
            let sub = n.value.is_empty();
            let span = match n.label.chars().count() + n.value.chars().count() {
                _ if sub => 2,
                0..=42 => 2,
                43..=68 => 3,
                _ => WIDTH,
            };
            // Κάθε υποομάδα (π.χ. ένας χαρακτηρισμός) ξεκινά δική της σειρά.
            if used > 0 && (sub || used + span > WIDTH) {
                row.push(filler(g[0].tone, WIDTH - used));
                out.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push(cell(n, span));
            used += span;
        }
        if used > 0 {
            row.push(filler(g[0].tone, WIDTH - used));
            out.push(row);
        }
    }
    let mut at = 0;
    let mut place = |mut c: GridCell| {
        c.at = at;
        at = (at + c.span) % WIDTH;
        c
    };
    out.into_iter().map(|cells| GridRow { cells: crate::model(cells.into_iter().filter(|c| c.span > 0).map(&mut place).collect()) }).collect()
}

/// Μία ετικέτα ανά γραμμή, με εσοχές. Αλλάζει μόνο τα κενά ανάμεσα στις ετικέτες.
pub fn pretty(xml: &str) -> String {
    if xml.contains("<!") {
        return xml.to_string(); // σχόλια/CDATA: όπως ήρθε
    }
    let (mut out, mut depth, mut rest, mut inline) = (String::new(), 0usize, xml.trim(), false);
    while let Some(start) = rest.find('<') {
        let content = &rest[..start];
        // Τέλος ετικέτας: το πρώτο > έξω από εισαγωγικά.
        let mut quote = None;
        let end = rest[start..].char_indices().find(|&(_, c)| match (quote, c) {
            (None, '>') => true,
            (None, '"' | '\'') => {
                quote = Some(c);
                false
            }
            (Some(q), c) if c == q => {
                quote = None;
                false
            }
            _ => false,
        });
        let Some((end, _)) = end else { return xml.to_string() };
        let tag = &rest[start..=start + end];
        rest = &rest[start + end + 1..];
        let closing = tag.starts_with("</");
        if closing {
            depth = depth.saturating_sub(1);
        }
        // <a>κείμενο</a> και <a></a> σε μία γραμμή.
        if closing && inline {
            out.push_str(content);
        } else if !out.is_empty() {
            out.push('\n');
            out.push_str(&"  ".repeat(depth));
        }
        out.push_str(tag);
        inline = !closing && !tag.ends_with("/>") && !tag.starts_with("<?");
        depth += inline as usize;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = "<invoice><mark>4</mark><issuer><vatNumber>800000000</vatNumber><country>GR</country></issuer><invoiceHeader><issueDate>2026-01-05</issueDate>\
         </invoiceHeader><paymentMethods><paymentMethodDetails><type>3</type><amount>12.4</amount></paymentMethodDetails></paymentMethods><invoiceDetails>\
         <lineNumber>1</lineNumber><netValue>10</netValue><vatCategory>1</vatCategory><vatAmount>2.4</vatAmount><itemDescr a=\"x>y\"> α &amp; β </itemDescr></invoiceDetails>\
         <invoiceSummary><totalWithheldAmount>0.00</totalWithheldAmount><totalGrossValue>12.4</totalGrossValue></invoiceSummary></invoice>";

    #[test]
    fn reads_document() {
        let nodes = tree(XML);
        assert!(nodes.iter().any(|n| n.depth == 1 && n.label == "Χώρα" && n.value == "GR · Ελλάδα"));
        assert!(nodes.iter().any(|n| n.label == "Γραμμή 1"));
        // Κάθε ομάδα με το χρώμα της, και το ΜΑΡΚ, που είναι έξω από ομάδα, στην πρώτη.
        let groups: Vec<_> = nodes.iter().filter(|n| n.depth == 0).map(|n| (n.label.as_str(), n.tone)).collect();
        assert_eq!(groups, [("Ταυτότητα", 0), ("Εκδότης", 3), ("Επικεφαλίδα", 4), ("Τρόποι πληρωμής", 9), ("Γραμμή 1", 2), ("Σύνοψη", 1)]);
        assert_eq!((nodes[1].label.as_str(), nodes[1].depth), ("ΜΑΡΚ", 1));
        // Στο πλέγμα: επικεφαλίδα πρώτη, εκδότης και λήπτης στην ίδια σειρά, και καμία τιμή δεν χάνεται.
        let both = tree(&XML.replace("</issuer>", "</issuer><counterpart><vatNumber>7</vatNumber></counterpart>"));
        let rows: Vec<Vec<_>> = grid(&both).iter().map(|r| r.cells.iter().collect()).collect();
        let heads: Vec<_> = rows.iter().flatten().filter(|c| c.head).map(|c| (c.label.as_str(), c.at)).collect();
        assert_eq!(heads[..4], [("Επικεφαλίδα", 0), ("Εκδότης", 0), ("Λήπτης", 3), ("Ταυτότητα", 0)]);
        assert!(rows.iter().all(|r| r.iter().map(|c| c.span).sum::<i32>() == 6));
        assert_eq!(rows.iter().flatten().filter(|c| !c.label.is_empty()).count(), both.len());
    }

    #[test]
    fn prints_document() {
        let cls = r#"[{"type": "E3_561_001", "category": "category1_1", "amount": 6.0, "line": 1}, {"type": "E3_561_001", "category": "category1_1", "amount": 4.0, "line": 1},
            {"type": "VAT_361", "amount": 10.0, "line": null}]"#;
        let p = paper(XML, cls, "800000000", |vat| format!("Όνομα {vat}")).unwrap();
        assert!(p.issuer.own && p.issuer.name == "Όνομα 800000000" && !p.receiver.own && p.receiver.name.is_empty());
        let line = p.lines.row_data(0).unwrap();
        assert_eq!((line.description.as_str(), line.net.as_str(), line.gross.as_str(), line.tags.row_count()), ("α & β", "10,00", "12,40", 2));
        // Ίδιος κωδικός: ένα άθροισμα. Ο χαρακτηρισμός συνόλου μένει χωριστά.
        let sums: Vec<_> = p.cls.iter().map(|t| (t.head.to_string(), t.amount.to_string(), t.scope.to_string(), t.tone)).collect();
        assert_eq!(sums, [("E3_561_001".into(), "10,00".into(), "ανά γραμμή".into(), 6), ("VAT_361".into(), "10,00".into(), "στο σύνολο".into(), 3)]);
        let paid = p.payments.row_data(0).unwrap();
        assert_eq!((paid.head.as_str(), paid.amount.as_str(), p.gross.as_str()), ("Μετρητά", "12,40", "12,40"));
        assert_eq!([unit_price(10.0, 2.0), unit_price(0.56, 100.0), unit_price(5.0, 0.0)], ["5,00", "0,0056", ""]);
        assert!(qr("https://example.org/?q=1").unwrap().size().width > 21);
    }

    #[test]
    fn shared_classifications_go_last() {
        let line = |n: i32, net: f64| format!("<invoiceDetails><lineNumber>{n}</lineNumber><netValue>{net}</netValue></invoiceDetails>");
        let xml = format!("<invoice>{}{}</invoice>", line(1, 60.0), line(2, 40.0));
        // Γραμμή 1: κανένας Ε3 δεν ξεπερνά μόνος του την αξία της, μαζί όμως ναι. Ο ΦΠΑ μετριέται χωριστά και χωρά. Γραμμή 2: δικός της.
        let cls = r#"[{"type": "E3_585_011", "amount": 55.0, "line": 1}, {"type": "E3_585_009", "amount": 5.01, "line": 1}, {"type": "E3_585_009", "amount": 9.0, "line": 1},
            {"type": "VAT_361", "amount": 60.0, "line": 1}, {"type": "E3_585_009", "amount": 40.0, "line": 2}]"#;
        let p = paper(&xml, cls, "", |_| String::new()).unwrap();
        let tags: Vec<Vec<_>> = p.lines.iter().map(|l| l.tags.iter().map(|t| t.head.to_string()).collect()).collect();
        assert_eq!(tags, [["VAT_361"], ["E3_585_009"]]);
        let sums: Vec<_> = p.cls.iter().map(|t| (t.head.to_string(), t.amount.to_string(), t.scope.to_string())).collect();
        let row = |h: &str, a: &str, s: &str| (h.to_string(), a.to_string(), s.to_string());
        assert_eq!(sums, [row("E3_585_011", "55,00", "σε πολλές γραμμές"), row("E3_585_009", "14,01", "σε πολλές γραμμές"), row("VAT_361", "60,00", "ανά γραμμή"), row("E3_585_009", "40,00", "ανά γραμμή")]);
    }

    /// Σε κάθε παραστατικό της βάσης του MYDATA_DATA_DIR: η ανάλυση ΦΠΑ, οι γραμμές και οι φόροι δίνουν τα σύνολα του XML.
    #[test]
    #[ignore]
    fn compat_paper() {
        let value = |s: &str| s.replace('.', "").replace(',', ".").parse::<f64>().unwrap();
        let conn = crate::db::open(&crate::db::default_path()).unwrap();
        let mut q = conn.prepare("SELECT unz(raw_xml), COALESCE(cls_json, ''), mark FROM documents WHERE raw_xml IS NOT NULL").unwrap();
        let docs: Vec<(String, String, String)> = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect();
        let (mut off, mut lost) = (vec![], vec![]);
        for (xml, cls, mark) in &docs {
            let p = paper(xml, cls, "", |_| String::new()).unwrap();
            let totals: Vec<f64> = p.totals.iter().map(|t| value(&t.amount)).collect();
            let (net, vat) = p.rates.iter().fold((0.0, 0.0), |s, r| (s.0 + value(&r.net), s.1 + value(&r.vat)));
            if (net - totals[0]).abs() > 0.015 || (vat - totals[1]).abs() > 0.015 || (totals.iter().sum::<f64>() - value(&p.gross)).abs() > 0.015 {
                off.push(mark);
            }
            let items: Vec<Value> = serde_json::from_str(cls).unwrap_or_default();
            let shown: usize = p.lines.iter().map(|l| l.tags.iter().filter(|t| t.head.starts_with("E3_") || t.head.starts_with("VAT_") || t.head.starts_with("NOT_")).count()).sum();
            // Όσοι καλύπτουν πολλές γραμμές είναι μόνο στο τέλος.
            let shared = p.cls.iter().any(|t| t.scope == "σε πολλές γραμμές");
            if !shared && shown != items.iter().filter(|e| e["line"].is_i64() && e["type"].as_str().is_some_and(|t| !t.is_empty())).count() {
                lost.push(mark);
            }
        }
        println!("{} παραστατικά, σύνολα που δεν βγαίνουν: {off:?}, χαρακτηρισμοί εκτός γραμμής: {lost:?}", docs.len());
    }

    #[test]
    fn only_web_links() {
        let p = |url: &str| paper(&format!("<invoice><downloadingInvoiceUrl>{url}</downloadingInvoiceUrl></invoice>"), "", "", |_| String::new()).unwrap().url;
        assert_eq!((p("HTTPS://a.gr/x?a=1&amp;b=2").as_str(), p("file:///c:/x.exe").as_str(), p("calc.exe").as_str()), ("HTTPS://a.gr/x?a=1&b=2", "", ""));
    }

    #[test]
    fn pretty_changes_only_layout() {
        let p = pretty(XML);
        assert!(p.starts_with("<invoice>\n  <mark>4</mark>\n  <issuer>\n    <vatNumber>") && p.ends_with("\n</invoice>"), "{p}");
        assert_eq!(p.lines().map(|l| l.trim_start()).collect::<String>(), XML);
        assert_eq!(pretty("<a><b></b><c/></a>"), "<a>\n  <b></b>\n  <c/>\n</a>");
    }
}
