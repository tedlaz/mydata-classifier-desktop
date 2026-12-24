//! Ανάλυση Ε3 μιας χρήσης: οι γραμμές της οθόνης και η σελίδα εκτύπωσης, από τα ίδια στοιχεία.
//! Μεταφορά των _yearly_e3.html, _tax.html και yearly_e3_print.html του mydata-classifier.

use crate::pdf::{BOLD, Cell, Doc, MUTED, RULE, Row, SANS, cell, line, number, soft, span, tone};
use crate::reports::{Account, Profit, Tax};
use crate::{Company, E3Line, E3Result, money, names};

#[derive(Default)]
pub struct Page {
    pub year: i32,
    pub lines: Vec<E3Line>,
    pub profit: Vec<E3Result>,
    pub warning: String,
    pub tax: Vec<E3Result>,
    pub note: String,
}

// E3Line.style
const SECTION: i32 = 0;
const ACCOUNT: i32 = 1;
const SUM: i32 = 2;
const SUBHEAD: i32 = 3;
const PLAIN: i32 = 4;
// E3Result.style
const ROW: i32 = 0;
const SUBTOTAL: i32 = 1;
const TOTAL: i32 = 2;
const HEAD: i32 = 3;

/// `nets`: καθαρή αξία εσόδων, εξόδων στον πίνακα. `unsure`: βλ. reports::unsure.
pub fn page(year: i32, p: &Profit, prev: &Profit, nets: [f64; 2], tax: &Tax, unsure: Option<&str>) -> Page {
    let mut lines = vec![];
    let line = |style, tone, name: &str, detail: String, amount: String| E3Line { style, tone, name: name.into(), detail: detail.into(), amount: amount.into(), account: -1, ..Default::default() };
    let section = |n: i32, name: &str, tone, note: &str| line(SECTION, tone, &format!("{n}. {name}"), note.into(), String::new());
    let accounts = |income: bool, minus: bool, of: &dyn Fn(&Account) -> bool| -> Vec<E3Line> {
        let row = |(i, a): (usize, &Account)| {
            let label = names::find(names::CLS_CATEGORIES, &a.category).unwrap_or_default();
            E3Line {
                style: ACCOUNT,
                code: if a.kind.is_empty() { "—" } else { &a.kind }.into(),
                name: names::find(names::CLS_TYPES, &a.kind).unwrap_or("Χωρίς τύπο Ε3").into(),
                detail: if label.is_empty() { a.category.clone() } else { format!("{} · {label}", a.category) }.into(),
                count: a.count.to_string().into(),
                amount: format!("{}{}", if minus { "− " } else { "" }, money(a.amount)).into(),
                account: i as i32,
                tone: if income { 1 } else { 2 },
                asset: a.is_asset(),
                depreciation: a.is_depreciation(),
            }
        };
        p.accounts.iter().enumerate().filter(|(_, a)| a.income == income && of(a)).map(row).collect()
    };
    let empty = |rows: Vec<E3Line>| if rows.is_empty() { vec![line(PLAIN, 0, "Κανένας χαρακτηρισμός Ε3.", String::new(), String::new())] } else { rows };

    lines.push(section(1, "Έσοδα", 1, ""));
    lines.extend(empty(accounts(true, false, &|_| true)));
    let differs = |e3: f64, net: f64| (e3 - net).abs() >= 0.01;
    let note = if differs(p.income, nets[0]) { format!("(καθαρή αξία πίνακα {})", money(nets[0])) } else { String::new() };
    lines.push(line(SUM, 1, "Σύνολο εσόδων", note, money(p.income)));

    let stock = [accounts(false, false, &|a| a.is_opening()), accounts(false, false, &|a| a.is_purchase()), accounts(false, true, &|a| a.is_closing())].concat();
    let cogs = !stock.is_empty();
    if cogs {
        lines.push(section(2, "Κόστος πωληθέντων", 2, "έναρξης + αγορές − λήξης"));
        lines.extend(stock);
        lines.push(line(SUM, 2, "= Κόστος πωληθέντων", String::new(), money(p.cogs)));
    }
    let n = if cogs { 3 } else { 2 };
    lines.push(section(n, "Έξοδα χρήσης", 2, ""));
    lines.extend(empty(accounts(false, false, &|a| a.is_running())));
    lines.push(line(SUM, 2, "Σύνολο εξόδων χρήσης", String::new(), money(p.expense)));

    let assets = accounts(false, false, &|a| a.is_asset());
    let [nd, nd_in, nd_out] = p.nondeductible;
    if !assets.is_empty() || nd != 0.0 {
        lines.push(section(n + 1, "Πληροφοριακά στοιχεία", 0, "εκτός κέρδους"));
    }
    if !assets.is_empty() {
        lines.push(line(SUBHEAD, 0, "Αγορές παγίων", String::new(), String::new()));
        lines.extend(assets);
        lines.push(line(SUM, 2, "Σύνολο αγορών παγίων", String::new(), money(p.assets)));
    }
    if nd != 0.0 {
        lines.push(line(SUBHEAD, 0, "ΦΠΑ μη εκπιπτόμενος", String::new(), String::new()));
        lines.push(line(PLAIN, 0, "Στα ποσά Ε3 (ήδη στα έξοδα)", String::new(), money(nd_in)));
        lines.push(line(PLAIN, 0, "Εκτός Ε3", String::new(), money(nd_out)));
        lines.push(line(SUM, 3, "Σύνολο ΦΠΑ μη εκπιπτόμενου", String::new(), money(nd)));
    }

    let result = |style, sign: &str, label: String, note: String, v: f64| E3Result { style, label: label.into(), note: note.into(), amount: format!("{sign}{} €", money(v)).into() };
    let mut profit = vec![result(ROW, "", "Έσοδα".into(), "(1)".into(), p.income)];
    if cogs {
        profit.push(result(ROW, "− ", "− Κόστος πωληθέντων".into(), "(2)".into(), p.cogs));
        profit.push(result(SUBTOTAL, "", "= Μικτό κέρδος".into(), String::new(), p.gross));
    }
    profit.push(result(ROW, "− ", "− Έξοδα χρήσης".into(), format!("({n})"), p.expense));
    profit.push(result(TOTAL, "", format!("= Καθαρό κέρδος{}", if unsure.is_some() { " ?" } else { "" }), String::new(), p.profit));

    let mut warning = String::new();
    if let Some(why) = unsure {
        warning = format!(
            "⚠ Επισφαλές αποτέλεσμα {year}: {why}. Η χρήση έχει κόστος πωληθέντων (αγορές αποθεμάτων ή αποθέματα) χωρίς αποθέματα έναρξης \
             και λήξης· η μεταβολή των αποθεμάτων δεν είναι γνωστή, οπότε το κέρδος μπορεί να διαφέρει σημαντικά."
        );
        if !p.accounts.iter().any(Account::is_opening) && prev.accounts.iter().any(Account::is_closing) {
            warning += &format!(" Αποθέματα λήξης {}: {} € (= αποθέματα έναρξης {year}, χωρίς εγγραφή).", year - 1, money(prev.closing));
        }
    }

    let who = if tax.sole { "ατομική, κλίμακα" } else { "νομικό πρόσωπο" };
    let tax = vec![
        E3Result { style: HEAD, label: format!("Φόρος εισοδήματος {year}").into(), note: format!("· {who} (κλίμακα από {})", tax.regime_year).into(), ..Default::default() },
        result(ROW, "", format!("Φόρος επί κέρδους {} €", money(tax.profit)), String::new(), tax.tax),
        result(ROW, "− ", "− Παρακρατήσεις που έγιναν (myDATA)".into(), String::new(), tax.withheld),
        result(ROW, "− ", format!("− Προκαταβολή που πληρώθηκε με τη χρήση {}", year - 1), String::new(), tax.prev_prepay),
        result(ROW, "+ ", format!("+ Προκαταβολή χρήσης {}", year + 1), format!("({}% του φόρου − παρακρατήσεις)", tax.prepay_rate.to_string().replace('.', ",")), tax.prepay),
        result(TOTAL, "", if tax.due >= 0.0 { "Πληρωτέο" } else { "Επιστροφή / συμψηφισμός" }.into(), String::new(), tax.due.abs()),
    ];

    let e3 = p.opening + p.purchases + p.closing + p.expense + p.assets;
    let note = if differs(p.income, nets[0]) || differs(e3, nets[1]) {
        "Το Ε3 διαφέρει από την καθαρή αξία του πίνακα όταν ο ΦΠΑ μπαίνει στο Ε3 (π.χ. κατηγορία 2.5 χωρίς δικαίωμα έκπτωσης) ή όταν υπάρχουν \
         παραστατικά χωρίς χαρακτηρισμό Ε3."
    } else {
        ""
    };
    Page { year, lines, profit, warning, tax, note: note.into() }
}

pub const TAX_NOTE: &str = "Εκτίμηση: χωρίς μεταφορά ζημιών, ελάχιστο τεκμαρτό εισόδημα, εισφορά αλληλεγγύης και λοιπά εισοδήματα. Δεν αντικαθιστά το εκκαθαριστικό.";

/// Η Ανάλυση Ε3 σε A4.
pub fn pdf(page: &Page, company: &Company, now: &str) -> Doc {
    let (ink, purple) = (0x1c2333, tone(4));
    let mut d = Doc::new(format!("Ε3 {} - {}", page.year, company.name), false);
    let vat = if company.vat.is_empty() { String::new() } else { format!("ΑΦΜ {}", company.vat) };
    d.header(
        vec![span("Καθαρό κέρδος ανά χαρακτηρισμό Ε3", BOLD, 15.0, ink), line(company.name.as_str(), BOLD, 9.5, ink), line(vat, SANS, 8.5, MUTED)],
        vec![span("Φορολογικό έτος", SANS, 9.0, MUTED), line(page.year.to_string(), BOLD, 17.0, purple)],
        purple,
    );
    let small = |t: &str| span(format!(" {t}"), SANS, 8.0, MUTED);
    let rows: Vec<Row> = page.lines.iter().map(|l| {
        let bold = |c| span(l.name.as_str(), BOLD, 9.0, c);
        let wide = |cols, spans| Cell { cols, ..cell(spans) };
        let amount = |font| number(l.amount.as_str(), font, 9.0, ink);
        let row = Row { rule: Some((0.5, RULE)), pad: 3.5, ..Default::default() };
        match l.style {
            SECTION => Row { cells: vec![wide(4, vec![span("■ ", SANS, 9.0, tone(l.tone)), bold(ink), small(&l.detail)])], fill: Some(0xf4f5fa), pad: 5.0, keep: true, ..row },
            SUBHEAD => Row { cells: vec![wide(4, vec![bold(MUTED)])], keep: true, ..row },
            SUM => Row { cells: vec![wide(3, vec![bold(ink), small(&l.detail)]), amount(BOLD)], rule: Some((1.2, 0xc3c9d6)), ..row },
            PLAIN => Row { cells: vec![cell(vec![]), wide(2, vec![span(l.name.as_str(), SANS, 9.0, ink)]), amount(SANS)], ..row },
            _ => {
                let mut name = vec![span(l.name.as_str(), SANS, 9.0, ink)];
                if l.depreciation {
                    name.push(span(" · απόσβεση", BOLD, 8.0, MUTED));
                }
                name.push(line(l.detail.as_str(), SANS, 8.0, MUTED));
                let cells = vec![cell(vec![span(l.code.as_str(), SANS, 9.0, ink)]), cell(name), number(l.count.as_str(), SANS, 9.0, ink), amount(SANS)];
                Row { cells, fill: l.asset.then(|| soft(tone(2))), ..row }
            }
        }
    }).collect();
    let heads = ["Ε3", "Περιγραφή · κατηγορία", "Παραστατικά", "Ποσό"].into_iter().enumerate();
    let head = Row { cells: heads.map(|(i, t)| Cell { right: i > 1, ..cell(vec![span(t, BOLD, 9.0, ink)]) }).collect(), fill: Some(0xeef0f6), pad: 4.0, ..Default::default() };
    let room = d.room();
    d.table(&[80.0, room - 235.0, 70.0, 85.0], &[head], &rows);

    let results = |d: &mut Doc, list: &[E3Result]| {
        let rows: Vec<Row> = list.iter().map(|r| {
            let (font, size, color) = match r.style {
                ROW => (SANS, 9.5, ink),
                TOTAL => (BOLD, 11.0, purple),
                _ => (BOLD, 9.5, ink),
            };
            let cells = vec![cell(vec![span(r.label.as_str(), font, size, color), small(&r.note)]), number(r.amount.as_str(), font, size, color)];
            Row { cells, fill: Some(0xf1edfb), rule: [SUBTOTAL, TOTAL].contains(&r.style).then_some((0.7, 0xcbbdf0)), pad: 3.5, ..Default::default() }
        }).collect();
        d.gap(11.0);
        d.block(&[room - 120.0, 120.0], &rows);
    };
    results(&mut d, &page.profit);
    if !page.warning.is_empty() {
        d.gap(9.0);
        d.block(&[room], &[Row { cells: vec![cell(vec![span(page.warning.as_str(), SANS, 9.0, ink)])], fill: Some(0xfdf3dc), pad: 6.0, ..Default::default() }]);
    }
    results(&mut d, &page.tax);
    d.gap(6.0);
    d.paragraph(TAX_NOTE);
    d.paragraph(&page.note);
    d.foot = format!("Εκτυπώθηκε {now} · Πληροφοριακή κατάσταση από τα δεδομένα myDATA. Δεν αποτελεί δήλωση.");
    d
}
