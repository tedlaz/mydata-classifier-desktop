#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Βιβλίο εσόδων-εξόδων myDATA, μόνο για ανάγνωση. Σχεδίαση μόνο με CPU (Slint software renderer).

mod archive;
mod auth;
mod codec;
mod db;
mod document;
mod e3;
mod f2_form;
mod ledger;
mod mydata;
mod names;
mod pdf;
mod reports;
mod retrieve;
mod vat;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use chrono::{Datelike, Local, Months, NaiveDate};
use auth::Vault;
use db::{BookRow, Company};
use mydata::Kind;
use reports::{Amounts, ReportDoc};
use retrieve::Job;
use rusqlite::Connection;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel, Weak};
use vat::none as no_vat;

slint::include_modules!();

/// Πιστωτικά: μειώνουν έσοδα/έξοδα (όπως CREDIT_INVOICE_TYPES του mydata-classifier).
const CREDIT: [&str; 5] = ["4", "5.1", "5.2", "11.4", "13.31"];
// Τιμές του `dialog` στο app.slint.
const EDIT: i32 = 2;
/// Κλείσιμο υπολοίπων πολλών συναλλασσομένων.
const CLOSING: i32 = 7;
const DELETE: i32 = 6;
const PASSWORD: i32 = 10;
const REGISTRY: i32 = 11;
const NO_XML: &str = "Δεν υπάρχει αποθηκευμένο XML (τοπική εγγραφή του mydata-classifier).";
const BAD_DATES: &str = "Δώσε έγκυρες ημερομηνίες (ηη/μμ/εεεε), με το «Από» πριν από το «Έως».";

const MONTHS: [&str; 12] = ["Ιαν.", "Φεβ.", "Μαρ.", "Απρ.", "Μαΐ.", "Ιουν.", "Ιουλ.", "Αυγ.", "Σεπ.", "Οκτ.", "Νοέ.", "Δεκ."];
const QUARTERS: [&str; 4] = ["Α΄ τρίμηνο", "Β΄ τρίμηνο", "Γ΄ τρίμηνο", "Δ΄ τρίμηνο"];

/// Κοινά για όλα τα παράθυρα.
struct State {
    conn: Connection,
    companies: Vec<Company>,
    vault: Option<Vault>,
    /// Το κλειδί φυλάσσεται στον υπολογιστή: ανοίγει χωρίς κωδικό.
    remembered: bool,
    /// Εκκρεμεί η λήψη στο άνοιγμα της εφαρμογής (περιμένει τον κωδικό).
    fetch_due: bool,
    login: Option<LoginWindow>,
    /// Το κύριο παράθυρο έχει ανοίξει στην αποθηκευμένη θέση του.
    placed: std::cell::Cell<bool>,
    /// Ανοιχτά παράθυρα (τα κλειστά φεύγουν στο επόμενο άνοιγμα).
    windows: Vec<AppWindow>,
    lists: Vec<ListWindow>,
    documents: Vec<((i64, String), DocWindow)>,
    /// Καρτέλες συναλλασσομένων: εταιρεία και ΑΦΜ.
    parties: Vec<((i64, String), PartyWindow)>,
    /// Η φόρμα ανάκτησης και η εταιρεία της· μία, γιατί μία ανάκτηση τρέχει τη φορά.
    fetching: Option<(i64, FetchWindow)>,
    /// Αναλύσεις MARK.
    marks: Vec<((i64, String), MarkWindow)>,
    /// Η ανάλυση που περιμένει ξεκλείδωμα για να κατεβάσει το παραστατικό της.
    wanted: Option<(i64, String)>,
}

type Shared = Rc<RefCell<State>>;

/// Τι δείχνει ένα κύριο παράθυρο.
#[derive(Default)]
struct View {
    shown: Vec<BookRow>,
    years: Vec<i32>,
    /// Το αρχείο και η εταιρεία: το ίδιο id σε άλλη βάση είναι άλλη εταιρεία.
    database: PathBuf,
    company: i64,
    /// Περίοδος που έδειχνε το Φ2 (έτος, τριμηνιαία)· αλλάζει με την εταιρεία.
    vat_ready: bool,
    /// Συμφωνία Φ2 της περιόδου: έσοδα, έξοδα.
    agreement: Vec<reports::Matrix>,
    /// Ανάλυση Ε3 του έτους και οι λογαριασμοί της.
    e3: e3::Page,
    accounts: Vec<reports::Account>,
    /// ΑΦΜ των γραμμών στους Πελάτες ή Προμηθευτές.
    parties: Vec<String>,
    /// Από πού ξεκινά η επιλογή με Shift.
    anchor: usize,
    /// Έτη στο «myDATA λοιπά».
    archive_years: Vec<i32>,
    /// ΑΦΜ και υπόλοιπα (σε λεπτά) που δείχνει ο διάλογος κλεισίματος.
    closing: Vec<(String, i64)>,
}

impl State {
    fn company(&self, ui: &AppWindow) -> Option<&Company> {
        usize::try_from(ui.get_company()).ok().and_then(|i| self.companies.get(i))
    }

    fn forget_closed(&mut self) {
        // Όσο τρέχει ανάκτηση, το παράθυρό της περιμένει το τέλος της.
        self.windows.retain(|w| w.window().is_visible() || w.get_busy());
        self.lists.retain(|w| w.window().is_visible());
        self.documents.retain(|(_, w)| w.window().is_visible());
        self.parties.retain(|(_, w)| w.window().is_visible());
        self.marks.retain(|(_, w)| w.window().is_visible());
    }
}

fn parse_date(s: &str) -> Option<NaiveDate> {
    // %Y δέχεται και «26»: έτος 26 μ.Χ.
    NaiveDate::parse_from_str(s.trim(), "%d/%m/%Y").ok().filter(|d| d.year() >= 2020)
}

const MONTH_NAMES: [&str; 12] =
    ["Ιανουάριος", "Φεβρουάριος", "Μάρτιος", "Απρίλιος", "Μάιος", "Ιούνιος", "Ιούλιος", "Αύγουστος", "Σεπτέμβριος", "Οκτώβριος", "Νοέμβριος", "Δεκέμβριος"];

/// Ημέρα `months` μήνες και `days` ημέρες μετά· εκτός των ετών που δέχεται το parse_date μένει στη θέση της.
fn step(date: NaiveDate, months: i32, days: i32) -> NaiveDate {
    let by = Months::new(months.unsigned_abs());
    let moved = if months < 0 { date.checked_sub_months(by) } else { date.checked_add_months(by) };
    moved.and_then(|d| d.checked_add_signed(chrono::Duration::days(days.into()))).filter(|d| (2020..=2099).contains(&d.year())).unwrap_or(date)
}

/// Έξι εβδομάδες από Δευτέρα, γύρω από τον μήνα της ημέρας.
fn month_days(date: NaiveDate) -> Vec<Day> {
    let first = date - chrono::Duration::days(date.day0().into());
    let monday = first - chrono::Duration::days(first.weekday().num_days_from_monday().into());
    let day = |d: NaiveDate| Day {
        label: d.day().to_string().into(),
        date: d.format("%d/%m/%Y").to_string().into(),
        inside: d.month() == date.month(),
        valid: d.year() >= 2020,
    };
    monday.iter_days().take(42).map(day).collect()
}

/// Κάθε παράθυρο με πεδία ημερομηνίας έχει το δικό του Calendar.
fn wire_calendar(c: Calendar) {
    let at = |s: SharedString| parse_date(&s).unwrap_or_else(|| Local::now().date_naive());
    c.on_days(move |s| model(month_days(at(s))));
    c.on_title(move |s| format!("{} {}", MONTH_NAMES[at(s.clone()).month0() as usize], at(s).year()).into());
    c.on_move(move |s, months, days| step(at(s), months, days).format("%d/%m/%Y").to_string().into());
}

fn dates(ui: &AppWindow) -> Option<(NaiveDate, NaiveDate)> {
    let (from, to) = (parse_date(&ui.get_from())?, parse_date(&ui.get_to())?);
    (from <= to).then_some((from, to))
}

/// 1234.5 → «1.234,50»
fn money(v: f64) -> String {
    let cents = (v * 100.0).round() as i64;
    let digits = (cents.abs() / 100).to_string();
    let mut out = String::from(if cents < 0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    format!("{out},{:02}", cents.abs() % 100)
}

/// Για αναζήτηση/ταξινόμηση: πεζά, χωρίς τόνους, ς = σ.
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'ά' => 'α',
            'έ' => 'ε',
            'ή' => 'η',
            'ί' | 'ϊ' | 'ΐ' => 'ι',
            'ό' => 'ο',
            'ύ' | 'ϋ' | 'ΰ' => 'υ',
            'ώ' => 'ω',
            'ς' => 'σ',
            c => c,
        })
        .collect()
}

fn type_name(code: &str) -> String {
    match names::find(names::INVOICE_TYPES, code) {
        Some(name) => format!("{code} {name}"),
        None => code.to_string(),
    }
}

fn number(series: &str, aa: &str) -> String {
    [series, aa].iter().filter(|s| !s.is_empty() && **s != "0").copied().collect::<Vec<_>>().join(" / ")
}

/// Σειρά «φυσική» για αριθμούς: 9 πριν από 10.
fn number_key(r: &BookRow) -> (String, u64, String) {
    (fold(&r.series), r.aa.parse().unwrap_or(u64::MAX), r.aa.clone())
}

/// Η στήλη του τρόπου πληρωμής στα βιβλία (Col.w, Col.shown).
const PAYMENT: i32 = 11;

fn sort_rows(rows: &mut [BookRow], column: i32, descending: bool) {
    rows.sort_by(|a, b| {
        let by = match column {
            1 => a.invoice_type.cmp(&b.invoice_type),
            2 => number_key(a).cmp(&number_key(b)),
            3 => fold(&a.party).cmp(&fold(&b.party)),
            4 => a.vat_no.cmp(&b.vat_no),
            5 => a.net.total_cmp(&b.net),
            6 => a.vat.total_cmp(&b.vat),
            7 => a.gross.total_cmp(&b.gross),
            8 => a.status.cmp(&b.status),
            9 => a.part.0.total_cmp(&b.part.0),
            10 => a.part.1.total_cmp(&b.part.1),
            PAYMENT => a.payment.cmp(&b.payment),
            _ => a.date.cmp(&b.date),
        };
        let by = by.then(a.date.cmp(&b.date)).then(a.mark.cmp(&b.mark));
        if descending { by.reverse() } else { by }
    });
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn say(ui: &AppWindow, message: &str, failed: bool) {
    ui.set_status(message.into());
    ui.set_failed(failed);
}

/// Νέα λίστα εταιρειών σε όλα τα παράθυρα· το καθένα κρατά την εταιρεία του (αλλιώς την ενεργή του mydata-classifier).
fn reload_companies(state: &mut State) -> Result<(), String> {
    let old = std::mem::replace(&mut state.companies, db::companies(&state.conn)?);
    let active = db::active_company(&state.conn)?;
    for ui in &state.windows {
        let id = usize::try_from(ui.get_company()).ok().and_then(|i| old.get(i)).map_or(active, |c| c.id);
        fill_companies(ui, state, id);
    }
    Ok(())
}

fn fill_companies(ui: &AppWindow, state: &State, select: i64) {
    let labels = state.companies.iter().map(|c| format!("{} · {}{}", c.name, c.vat, if c.prod { "" } else { " (δοκιμαστικό)" }).into());
    ui.set_companies(model(labels.collect()));
    let index = state.companies.iter().position(|c| c.id == select).or((!state.companies.is_empty()).then_some(0));
    ui.set_company(index.map_or(-1, |i| i as i32));
}

/// Ξανασχεδιάζει κάθε κύριο παράθυρο και καρτέλα (μετά από ανάκτηση, πληρωμή, αλλαγή εταιρείας ή βάσης).
fn reload_all(state: &Shared) {
    let windows: Vec<_> = state.borrow().windows.iter().map(|w| w.as_weak()).collect();
    windows.iter().filter_map(Weak::upgrade).for_each(|w| w.invoke_reload());
    let cards: Vec<_> = state.borrow().parties.iter().map(|(_, w)| w.as_weak()).collect();
    cards.iter().filter_map(Weak::upgrade).for_each(|w| w.invoke_changed());
    let marks: Vec<_> = state.borrow().marks.iter().map(|(_, w)| w.as_weak()).collect();
    marks.iter().filter_map(Weak::upgrade).for_each(|w| w.invoke_reload());
}

/// Η τρέχουσα οθόνη από τη βάση, με τα τρέχοντα φίλτρα.
fn reload(ui: &AppWindow, state: &State, view: &mut View) -> Result<(), String> {
    ui.set_remembered(state.remembered);
    let company = state.company(ui).cloned().unwrap_or_default();
    let today = Local::now().date_naive();
    let database = db::path(&state.conn);
    if view.company != company.id || view.database != database {
        *view = View { company: company.id, database, ..Default::default() };
        ui.set_selected(-1);
    }
    // Έτη: όσα έχουν παραστατικά και το τρέχον· η επιλογή μένει στο ίδιο έτος.
    let mut years = db::years(&state.conn, company.id)?;
    if !years.contains(&today.year()) {
        years.push(today.year());
        years.sort_by(|a, b| b.cmp(a));
    }
    if years != view.years {
        let old = std::mem::replace(&mut view.years, years);
        let place = |i: i32| {
            let year = old.get(i as usize).copied().unwrap_or(today.year());
            view.years.iter().position(|y| *y == year).unwrap_or(0) as i32
        };
        let (book, vat) = (place(ui.get_book_year()), place(ui.get_vat_year()));
        ui.set_years(model(view.years.iter().map(|y| y.to_string().into()).collect()));
        ui.set_book_year(book);
        ui.set_vat_year(vat);
    }
    match ui.get_page() {
        0 | 1 => reload_documents(ui, state, view, &company),
        2 => reload_year(ui, state, view, &company),
        3 => reload_vat(ui, state, view, &company),
        5 | 6 => reload_balances(ui, state, view, &company),
        7 => reload_archive(ui, state, view, &company),
        _ => {
            let path = db::path(&state.conn);
            ui.set_default_database(db::same_file(&path, &db::default_path()));
            ui.set_settings(Settings {
                company: company.name.into(),
                vat: company.vat.into(),
                prod: company.prod,
                quarterly: company.quarterly,
                registry: !company.registry.0.is_empty() && !company.registry.1.is_empty(),
                database: path.display().to_string().into(),
            });
            Ok(())
        }
    }
}

/// myDATA λοιπά: οι κάρτες, και οι γραμμές της κατηγορίας που είναι ανοιχτή.
fn reload_archive(ui: &AppWindow, state: &State, view: &mut View, company: &Company) -> Result<(), String> {
    let all = archive::load(&state.conn, company.id, &company.vat)?;
    let years = archive::years(&all);
    // Η πρώτη θέση είναι «Όλα»· η επιλογή μένει στο ίδιο έτος.
    let year = usize::try_from(ui.get_archive_year() - 1).ok().and_then(|i| view.archive_years.get(i)).filter(|y| years.contains(y)).copied();
    ui.set_archive_years(model(std::iter::once("Όλα".into()).chain(years.iter().map(|y| y.to_string().into())).collect()));
    ui.set_archive_year(year.and_then(|y| years.iter().position(|x| *x == y)).map_or(0, |i| i as i32 + 1));
    view.archive_years = years;
    let year = year.map(|y| y.to_string()).unwrap_or_default();
    let shown: Vec<_> = all.iter().filter(|e| e.date.starts_with(&year)).collect();
    let of = |category| shown.iter().filter(|e| e.category == category).copied().collect::<Vec<_>>();
    ui.set_archive_total(shown.len() as i32);
    ui.set_archive_cards(model((0..archive::CATEGORIES.len()).map(|c| archive::card(&of(c), c)).collect()));
    let Ok(category) = usize::try_from(ui.get_archive_category()) else { return Ok(()) };
    let rows = of(category);
    let (table, count) = archive::table(&rows, category, |vat| db::party_name(&state.conn, vat));
    if ui.get_archive_selected() >= table.len() as i32 {
        ui.set_archive_selected(-1);
    }
    ui.set_archive_sum(money(archive::total(&rows)).into());
    ui.set_archive_count(count as i32);
    ui.set_archive_rows(model(table));
    Ok(())
}

/// Με το πρόσημο των βιβλίων: τα πιστωτικά αφαιρούνται.
fn signed(mut rows: Vec<BookRow>) -> Vec<BookRow> {
    for r in rows.iter_mut().filter(|r| CREDIT.contains(&r.invoice_type.as_str())) {
        (r.net, r.vat, r.gross) = (-r.net, -r.vat, -r.gross);
    }
    rows
}

/// Κατάσταση και χρώμα της (Tone στο common.slint).
fn status(key: &str) -> (&str, i32) {
    match key {
        "unclassified" => ("Αχαρακτήριστο", 5),
        "classified" => ("Χαρακτηρισμένο", 6),
        "sent" => ("Απεσταλμένο", 7),
        "confirmed" => ("Ολοκληρωμένο", 1),
        // Συμμετοχή ενός παραστατικού σε κελί της Συμφωνίας Φ2.
        "whole" => ("Ολόκληρο", 1),
        "partial" => ("Μερικώς", 5),
        other => (other, 0),
    }
}

fn table(rows: &[BookRow]) -> (ModelRc<Row>, Totals) {
    let sum = |f: fn(&BookRow) -> f64| money(rows.iter().map(f).sum()).into();
    let totals = Totals {
        label: format!("Σύνολα ({} παραστατικά, τα πιστωτικά αφαιρούνται)", rows.len()).into(),
        net: sum(|r| r.net),
        vat: sum(|r| r.vat),
        gross: sum(|r| r.gross),
        ..Default::default()
    };
    let view = rows.iter().map(|r| Row {
        date: r.date.format("%d/%m/%Y").to_string().into(),
        r#type: type_name(&r.invoice_type).into(),
        number: number(&r.series, &r.aa).into(),
        party: r.party.as_str().into(),
        vat_no: r.vat_no.as_str().into(),
        net: money(r.net).into(),
        vat: money(r.vat).into(),
        gross: money(r.gross).into(),
        part: money(r.part.0).into(),
        part_vat: money(r.part.1).into(),
        payment: r.payment.as_str().into(),
        status: status(&r.status).0.into(),
        tone: status(&r.status).1,
        credit: CREDIT.contains(&r.invoice_type.as_str()),
    });
    (model(view.collect()), totals)
}

/// Βιβλίο εσόδων ή εξόδων. Η επιλογή μένει στο ίδιο παραστατικό.
fn reload_documents(ui: &AppWindow, state: &State, view: &mut View, company: &Company) -> Result<(), String> {
    let range = dates(ui);
    match range {
        None => say(ui, BAD_DATES, true),
        Some(_) if ui.get_status() == BAD_DATES => say(ui, "", false),
        _ => {}
    }
    let kept = usize::try_from(ui.get_selected()).ok().and_then(|i| view.shown.get(i)).map(|r| r.mark.clone());
    let kind = if ui.get_page() == 0 { Kind::Income } else { Kind::Expense };
    let mut rows = match range {
        Some((from, to)) => signed(db::book(&state.conn, company, kind, from, to)?),
        None => vec![],
    };
    let words: Vec<String> = fold(&ui.get_search()).split_whitespace().map(String::from).collect();
    rows.retain(|r| {
        let hay = fold(&format!("{} {} {} {} {}", r.party, r.vat_no, number(&r.series, &r.aa), type_name(&r.invoice_type), r.mark));
        words.iter().all(|w| hay.contains(w))
    });
    if let Some((from, to)) = range && ui.global::<Col>().get_shown().row_data(PAYMENT as usize) == Some(true) {
        let mut methods = ledger::methods(&state.conn, company.id, kind, from, to)?;
        for r in &mut rows {
            let (codes, chosen) = methods.remove(&r.mark).unwrap_or_default();
            r.payment = method_text(&codes, chosen);
        }
    }
    sort_rows(&mut rows, ui.get_sort_column(), ui.get_sort_descending());
    let (table, totals) = table(&rows);
    ui.set_rows(table);
    ui.set_totals(totals);
    ui.set_selected(kept.and_then(|m| rows.iter().position(|r| r.mark == m)).map_or(-1, |i| i as i32));
    view.shown = rows;
    Ok(())
}

fn year_docs(state: &State, company: i64, kind: Kind, year: i32) -> Result<Vec<ReportDoc>, String> {
    let day = |m, d| NaiveDate::from_ymd_opt(year, m, d).ok_or("Μη έγκυρο έτος.");
    let mut docs = db::report_docs(&state.conn, company, kind, day(1, 1)?, day(12, 31)?, false)?;
    docs.retain(|d| !d.informational());
    Ok(docs)
}

/// Ποσά ανά μήνα που έχει ήδη φτάσει: στο τρέχον έτος έως και τον τρέχοντα.
fn book_months(docs: &[ReportDoc], kind: Kind, unclassified: bool, stock: bool, year: i32, today: NaiveDate) -> Vec<Amounts> {
    let last = if year == today.year() { today.month() as usize } else { 12 };
    reports::monthly(docs.iter().filter(|d| reports::counts(kind, &d.status, unclassified)), stock)[..last].to_vec()
}

fn reload_year(ui: &AppWindow, state: &State, view: &mut View, company: &Company) -> Result<(), String> {
    let today = Local::now().date_naive();
    let year = view.years[ui.get_book_year().max(0) as usize];
    let (unclassified, quarterly, stock) = (ui.get_book_unclassified(), ui.get_book_quarterly(), db::stock_in_yearly(&state.conn)?);
    let docs = [year_docs(state, company.id, Kind::Income, year)?, year_docs(state, company.id, Kind::Expense, year)?];
    // Πάντα μόνο τα χαρακτηρισμένα, όλου του έτους: το αχαρακτήριστο δεν έχει λογαριασμό Ε3.
    let before = [year_docs(state, company.id, Kind::Income, year - 1)?, year_docs(state, company.id, Kind::Expense, year - 1)?];
    fn classified(docs: &[ReportDoc], kind: Kind) -> impl Iterator<Item = &ReportDoc> {
        docs.iter().filter(move |d| reports::counts(kind, &d.status, false))
    }
    let p = reports::profit(classified(&docs[0], Kind::Income), classified(&docs[1], Kind::Expense));
    let prev = reports::profit(classified(&before[0], Kind::Income), classified(&before[1], Kind::Expense));
    let unsure = reports::unsure(&p, &prev, year, today.year());
    let sums = |docs, kind| reports::total(&reports::monthly(classified(docs, kind), true));
    let (income_sums, expense_sums) = (sums(&docs[0], Kind::Income), sums(&docs[1], Kind::Expense));
    let payer = db::tax_payer(&state.conn, company.id)?;
    let prepaid = payer.tax(prev.profit, year - 1, sums(&before[0], Kind::Income)[2], 0.0).prepay;
    let tax = payer.tax(p.profit, year, income_sums[2], prepaid);
    view.e3 = e3::page(year, &p, &prev, [income_sums[0], expense_sums[0]], &tax, unsure.as_deref());
    ui.set_e3(E3Page {
        title: format!("Καθαρό κέρδος {year} · ανά χαρακτηρισμό Ε3").into(),
        lines: model(view.e3.lines.clone()),
        profit: model(view.e3.profit.clone()),
        warning: view.e3.warning.as_str().into(),
        tax: model(view.e3.tax.clone()),
        tax_note: e3::TAX_NOTE.into(),
        note: view.e3.note.as_str().into(),
    });
    let mut notes = vec![];
    if let Some(why) = &unsure {
        notes.push(format!("Επισφαλές: {why}."));
    }
    if p.depreciation == 0.0 && [p.assets, prev.assets, prev.depreciation].iter().any(|v| *v != 0.0) {
        notes.push(format!("Χωρίς καταχωρημένες αποσβέσεις (E3_587) στο {year}."));
    }
    ui.set_book_profit_note(notes.join(" ").into());
    ui.set_book_unclassified_count(docs.iter().flatten().filter(|d| d.status == "unclassified").count() as i32);
    let income = book_months(&docs[0], Kind::Income, unclassified, stock, year, today);
    let expense = book_months(&docs[1], Kind::Expense, unclassified, stock, year, today);

    let step = if quarterly { 3 } else { 1 };
    let dash = |v: f64| -> SharedString { if v == 0.0 { "–".into() } else { money(v).into() } };
    // Καθαρή αξία, υπόλοιπο, και μετά οι υπόλοιπες στήλες.
    let cells = |a: &Amounts, balance: SharedString| {
        let mut row: Vec<SharedString> = a.iter().map(|v| dash(*v)).collect();
        row.insert(1, balance);
        model(row)
    };
    let mut rows = vec![];
    for (i, (inc, exp)) in income.chunks(step).zip(expense.chunks(step)).enumerate() {
        let (inc, exp) = (reports::total(inc), reports::total(exp));
        let label: SharedString = if quarterly { QUARTERS[i] } else { MONTHS[i] }.into();
        let current = year == today.year() && today.month0() as usize / step == i;
        let negative = inc[0] < exp[0];
        let row = |kind: &str, a: &Amounts, balance: SharedString| YearRow {
            negative,
            label: label.clone(),
            kind: kind.into(),
            income: kind == "Έσοδα",
            cells: cells(a, balance),
            period: i as i32,
            current,
        };
        rows.push(row("Έσοδα", &inc, dash(inc[0] - exp[0])));
        rows.push(row("Έξοδα", &exp, "".into()));
    }
    let (inc, exp) = (reports::total(&income), reports::total(&expense));
    let diff: Amounts = std::array::from_fn(|i| reports::round2(inc[i] - exp[i]));
    let mut totals = vec![];
    for (kind, a, balance) in [("Έσοδα", &inc, dash(diff[0])), ("Έξοδα", &exp, "".into()), ("Διαφορά", &diff, "".into())] {
        let label = if kind == "Έσοδα" { format!("Σύνολα {year}") } else { String::new() };
        totals.push(YearRow { negative: diff[0] < 0.0, label: label.into(), kind: kind.into(), income: kind == "Έσοδα", cells: cells(a, balance), period: -1, current: false });
    }
    ui.set_book_rows(model(rows));
    ui.set_book_totals(model(totals));
    let figure = |label: &str, v: f64, tone| Figure { label: label.into(), value: format!("{} €", money(v)).into(), tone };
    ui.set_book_profit(model(vec![
        figure("Έσοδα Ε3", p.income, 1),
        figure("− Κόστος πωληθέντων", p.cogs, 2),
        figure("− Έξοδα χρήσης", reports::round2(p.expense - p.depreciation), 2),
        figure("− Αποσβέσεις παγίων", p.depreciation, 2),
        figure("= Καθαρό κέρδος", p.profit, if p.profit < 0.0 { 8 } else { 1 }),
    ]));
    ui.set_book_assets(format!("{} €", money(p.assets)).into());
    view.accounts = p.accounts;
    Ok(())
}

/// Ποσό που έγραψε ο χρήστης: «1.234,56», «1234.56»· None όταν είναι κενό.
fn typed_amount(s: &str) -> Result<Option<f64>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let plain = if s.contains(',') { s.replace('.', "").replace(',', ".") } else { s.to_string() };
    plain.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0).map(Some).ok_or_else(|| format!("«{s}»: δεν είναι έγκυρο ποσό."))
}

fn reload_vat(ui: &AppWindow, state: &State, view: &mut View, company: &Company) -> Result<(), String> {
    let quarterly = company.quarterly;
    if !view.vat_ready {
        let (year, n) = reports::vat_due(Local::now().date_naive(), quarterly);
        // Χωρίς παραστατικά στο έτος που δηλώνεται: η ίδια περίοδος του νεότερου έτους.
        ui.set_vat_year(view.years.iter().position(|y| *y == year).unwrap_or(0) as i32);
        ui.set_vat_periods(model(if quarterly { QUARTERS.to_vec() } else { MONTHS.to_vec() }.into_iter().map(SharedString::from).collect()));
        ui.set_vat_period(n as i32 - 1);
        ui.set_vat_credit("".into());
        ui.set_vat_debit("".into());
        view.vat_ready = true;
    }
    let (year, n) = (view.years[ui.get_vat_year().max(0) as usize], ui.get_vat_period().max(0) as u32 + 1);
    let (from, to) = reports::vat_bounds(year, quarterly, n);
    let first = view.years.last().copied().unwrap_or(year);
    let docs = |kind, from, to, xml| db::report_docs(&state.conn, company.id, kind, from, to, xml);
    let start = NaiveDate::from_ymd_opt(first, 1, 1).ok_or("Μη έγκυρο έτος.")?;
    let auto = reports::vat_carry(&docs(Kind::Income, start, from, false)?, &docs(Kind::Expense, start, from, false)?, first, year, quarterly, n);
    let (credit, debit) = (typed_amount(&ui.get_vat_credit()), typed_amount(&ui.get_vat_debit()));
    match credit.as_ref().and(debit.as_ref()) {
        Err(e) => say(ui, e, true),
        Ok(_) if ui.get_failed() => say(ui, "", false),
        _ => {}
    }
    let (credit, debit) = (credit.ok().flatten(), debit.ok().flatten());
    let (income, expense) = (docs(Kind::Income, from, to, true)?, docs(Kind::Expense, from, to, true)?);
    let (c, invoiced) = reports::f2(income.iter(), expense.iter(), credit.unwrap_or(auto.0), debit.unwrap_or(auto.1));
    view.agreement = reports::reconcile(&income, &expense).into();
    ui.set_vat_range(format!("{} – {}", from.format("%d/%m/%Y"), to.format("%d/%m/%Y")).into());
    ui.set_vat_income(agreement(&view.agreement[0], INCOME_NOTE));
    ui.set_vat_expense(agreement(&view.agreement[1], EXPENSE_NOTE));

    ui.set_vat_values(model(f2_values(company, year, quarterly, n, (from, to), &c)));
    ui.set_vat_auto_credit(money(auto.0).into());
    ui.set_vat_auto_debit(money(auto.1).into());
    let mut notes = vec![];
    if c["carry"] != 0.0 {
        notes.push(format!("Χρεωστικό υπόλοιπο {} € (έως 30 €) — δεν αποδίδεται· μεταφέρεται στον κωδ. 483 της επόμενης φορολογικής περιόδου.", money(c["carry"])));
    }
    for (code, typed, auto, source) in [
        ("483", debit, auto.1, "αυτόματα — χρεωστικό έως 30 € της προηγούμενης περιόδου"),
        ("401", credit, auto.0, "αυτόματα, από το 502 της προηγούμενης περιόδου"),
    ] {
        if c[code] != 0.0 {
            let source = if typed.is_some() { format!("χειροκίνητη τιμή (αυτόματα θα ήταν {})", money(auto)) } else { source.into() };
            notes.push(format!("Κωδ. {code}: {source}."));
        }
    }
    if c["402"] != 0.0 || c["422"] != 0.0 {
        let code = if c["422"] != 0.0 { "422" } else { "402" };
        notes.push(format!("Κωδ. {code}: διαφορά στρογγυλοποίησης ανάμεσα στον φόρο κατά συντελεστή και στον ΦΠΑ των τιμολογίων ({}).", money(invoiced)));
    }
    ui.set_vat_notes(model(notes.into_iter().map(SharedString::from).collect()));
    Ok(())
}

/// Κενό για στήλες που δεν είναι κωδικοί του εντύπου.
fn column_code(col: &str) -> &str {
    if col.parse::<u32>().is_ok() { col } else { "" }
}

fn column_name(col: &str) -> &'static str {
    match col {
        "301" => "Εκροές 13%",
        "302" => "Εκροές 6%",
        "303" => "Εκροές 24%",
        "304" => "Εκροές 9%",
        "305" => "Εκροές 4%",
        "306" => "Εκροές 17%",
        "309" => "Εκροές 3%",
        "331" => "ΦΠΑ 13%",
        "332" => "ΦΠΑ 6%",
        "333" => "ΦΠΑ 24%",
        "334" => "ΦΠΑ 9%",
        "335" => "ΦΠΑ 4%",
        "336" => "ΦΠΑ 17%",
        "339" => "ΦΠΑ 3%",
        "361" => "Αγορές εσωτερικού",
        "362" => "Πάγια",
        "363" => "Εισαγωγές",
        "364" => "Ενδοκ. αποκτήσεις",
        "365" => "Ενδοκ. υπηρεσίες",
        "366" => "Πράξεις λήπτη",
        "381" => "ΦΠΑ αγορών",
        "382" => "ΦΠΑ παγίων",
        "383" => "ΦΠΑ εισαγωγών",
        "384" => "ΦΠΑ ενδοκ. αποκτ.",
        "385" => "ΦΠΑ ενδοκ. υπηρ.",
        "386" => "ΦΠΑ πράξ. λήπτη",
        "342" => "Ενδοκ. παραδόσεις",
        "345" => "Ενδοκ. παροχές υπηρεσιών",
        "348" => "Εξαγωγές, πλοία & αεροσκάφη",
        "349" => "Λοιπές χωρίς ΦΠΑ, με έκπτωση",
        "310" => "Απαλλασσόμενες χωρίς έκπτωση",
        reports::ND => "ΦΠΑ μη εκπιπτόμενος",
        reports::A46 => "Άρθρο 46 (39β), αξία",
        reports::A46V => "ΦΠΑ άρθρου 46, με την πληρωμή",
        _ => "Εκτός Φ2",
    }
}

const INCOME_NOTE: &str = "Ο ΦΠΑ εκροών είναι βάση × συντελεστής, όπως στο Φ2· η διαφορά στρογγυλοποίησης από τα τιμολόγια μπαίνει στο 422 ή στο 402. Εκτός Φ2: γραμμές χωρίς ΦΠΑ που δεν έχουν δικό τους κωδικό.";
const EXPENSE_NOTE: &str = "Εκτός Φ2: χωρίς χαρακτηρισμό ΦΠΑ, αχαρακτήριστα, απορριφθέντα ή ακυρωμένα, μη διαβιβασμένα. ΦΠΑ μη εκπιπτόμενος: ο ΦΠΑ που δεν μπαίνει στις εισροές. Οι πράξεις λήπτη (364–366) μπαίνουν και στις εκροές και στο 313.";

fn agreement(m: &reports::Matrix, note: &str) -> Agreement {
    let cells = |vals: &[f64]| model(vals.iter().map(|v| if *v == 0.0 { "".into() } else { money(*v).into() }).collect::<Vec<SharedString>>());
    let row = |(e3, vals, net): &(String, Vec<f64>, f64)| AgreementRow {
        code: e3.into(),
        name: match e3.as_str() {
            "" => "Χωρίς χαρακτηρισμό Ε3",
            reports::INFO_ROW => "Πληρωμές άρθρου 46 (39β): πληροφοριακά, ο ΦΠΑ στο Φ2",
            e => names::find(names::CLS_TYPES, e).unwrap_or_default(),
        }
        .into(),
        cells: cells(vals),
        net: money(*net).into(),
    };
    let column = |c: &&str| AgreementColumn {
        code: column_code(c).into(),
        name: column_name(c).into(),
        // 0 = το χρώμα του βιβλίου.
        tone: match *c {
            reports::OUT => 5,
            reports::ND => 8,
            reports::A46 | reports::A46V => 4,
            c if reports::is_base(c) => 0,
            _ => 3,
        },
    };
    Agreement {
        columns: model(m.cols.iter().map(column).collect()),
        rows: model(m.rows.iter().map(row).collect()),
        totals: cells(&m.totals),
        net: money(m.net).into(),
        total: money(m.total).into(),
        difference: money(m.total - m.net).into(),
        ok: m.ok,
        note: note.into(),
    }
}

fn rgb(c: u32) -> slint::Color {
    slint::Color::from_argb_encoded(0xff00_0000 | c)
}

fn area([x, y, w, h]: f2_form::Rect, color: slint::Color) -> Area {
    Area { x, y, w, h, color }
}

/// Ό,τι είναι τυπωμένο στο έντυπο: ίδιο για κάθε εταιρεία και περίοδο.
fn draw_f2(ui: &AppWindow) {
    let (fills, lines): (Vec<_>, Vec<_>) = (f2_form::FILLS.to_vec(), f2_form::LINES.to_vec());
    ui.set_vat_fills(model(fills.into_iter().map(|(at, c)| area(at, rgb(c))).collect()));
    ui.set_vat_lines(model(lines.into_iter().map(|(at, thick)| Stroke { x: at[0], y: at[1], w: at[2], h: at[3], thick }).collect()));
    ui.set_vat_signs(model(f2_form::SIGNS.iter().map(|at| area(*at, rgb(0))).collect()));
    ui.set_vat_notes_area(area(f2_form::NOTES, rgb(0)));
    ui.set_vat_size(area([0.0, 0.0, f2_form::SIZE[0], f2_form::SIZE[1]], rgb(0)));
    let printed = f2_form::RUNS.iter().filter(|r| !r.text.starts_with('@')).map(|r| run(r, r.text.into()));
    ui.set_vat_printed(model(printed.collect()));
}

fn run(r: &f2_form::Run, text: SharedString) -> Mark {
    let [x, y, w, h] = r.at;
    Mark { x, y, w, h, text, size: r.size, bold: r.bold, italic: r.italic, mono: r.mono, color: rgb(r.color), spacing: r.spacing, align: r.align, ..Default::default() }
}

/// Ό,τι συμπληρώνεται: στοιχεία, περίοδος και ποσά (κενό όταν είναι 0).
fn f2_values(company: &Company, year: i32, quarterly: bool, n: u32, (from, to): (NaiveDate, NaiveDate), c: &reports::Codes) -> Vec<Mark> {
    let filled = f2_form::RUNS.iter().filter_map(|r| {
        let (text, label) = match r.text {
            "@NAME" => (company.name.clone(), "Επωνυμία"),
            "@VAT" => (company.vat.clone(), "ΑΦΜ"),
            "@YEAR" => (year.to_string(), "Έτος"),
            "@FROM" => (from.format("%d/%m/%y").to_string(), "Από"),
            "@TO" => (to.format("%d/%m/%y").to_string(), "Έως"),
            _ => return None,
        };
        let m = run(r, text.into());
        // Αριστερή στοίχιση: ο χώρος ως το περιθώριο, όχι το πλάτος του δείγματος με το οποίο έγινε η μέτρηση.
        let w = if m.align == 0 { f2_form::SIZE[0] - 25.0 - m.x } else { m.w };
        Some(Mark { label: label.into(), w, ..m })
    });
    let mark = |[x, y, w, h]: f2_form::Rect, text: String, label: String| Mark {
        x, y, w: w - 5.0, h, text: text.into(), label: label.into(), size: 12.5, mono: true, color: rgb(0x111111), align: 2, ..Default::default()
    };
    let amounts = f2_form::CELLS.iter().filter_map(|(code, at)| {
        let v = c.get(code).filter(|v| **v != 0.0)?;
        let m = mark(*at, money(*v), format!("Κωδικός {code}"));
        let total = ["307", "337", "311", "312", "367", "387", "430", "470", "480", "502"].contains(code);
        Some(if *code == "511" { Mark { bold: true, color: rgb(0xb3261e), pay: true, ..m } } else { Mark { bold: total, ..m } })
    });
    let period = f2_form::PERIODS[if quarterly { 12 } else { 0 } + n as usize - 1];
    let cross = Mark { size: 15.0, bold: true, mono: false, align: 1, w: period[2], ..mark(period, "X".into(), "Φορολογική περίοδος".into()) };
    filled.chain(amounts).chain([cross]).collect()
}

/// Φέρνει μπροστά το παράθυρο του `key`, αν είναι ήδη ανοιχτό.
fn raise<W: ComponentHandle>(open: &[((i64, String), W)], key: &(i64, String)) -> Result<bool, String> {
    let Some((_, w)) = open.iter().find(|(k, _)| k == key) else { return Ok(false) };
    // Κρύψιμο και εμφάνιση: το Slint δεν έχει «φέρε μπροστά».
    w.hide().and_then(|()| w.show()).map_err(|e| e.to_string()).map(|()| true)
}

/// Παράθυρο ενός παραστατικού.
fn open_document(shared: &Shared, company: i64, mark: &str) -> Result<(), String> {
    let state = &mut *shared.borrow_mut();
    state.forget_closed();
    let key = (company, mark.to_string());
    if raise(&state.documents, &key)? {
        return Ok(());
    }
    let d = db::document(&state.conn, company, mark)?;
    let chosen = ledger::chosen(&state.conn, company, mark)?;
    let w = DocWindow::new().map_err(|e| e.to_string())?;
    dress(&w);
    w.set_methods(method_choices());
    w.set_method(method_index(chosen.as_deref()));
    let mut declared = ModelRc::default();
    let own = state.companies.iter().find(|c| c.id == company).map(|c| c.vat.as_str()).unwrap_or_default();
    if d.xml.is_empty() {
        w.set_heading(format!("MARK {mark}").into());
        w.set_problem(NO_XML.into());
    } else {
        let mut p = document::paper_split(&d.xml, &d.cls_json, own, |vat| db::party_name(&state.conn, vat), " · ")?;
        declared = p.payments.clone();
        if let Some(code) = &chosen {
            document::choose_method(&mut p, code);
        }
        p.cls_mark = d.cls_mark.as_str().into();
        p.cls_origin = if d.cls_mark == mark {
            "ενσωματωμένος στο παραστατικό"
        } else if d.cls_mark.is_empty() && d.kind == "expense" && p.cls.row_count() > 0 {
            "Από την πύλη myDATA, χωρίς ΜΑΡΚ"
        } else {
            ""
        }
        .into();
        w.set_heading([type_name(&p.code), p.number.to_string(), p.date.to_string()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ").into());
        w.set_paper(p);
    }
    let (status, tone) = status(&d.status);
    w.set_state(status.into());
    w.set_state_tone(tone);
    w.set_income(d.kind == "income");
    w.set_nodes(model(document::tree(&d.xml)));
    w.set_xml(document::pretty(&d.xml).into());
    w.set_cls_xml(document::pretty(&d.cls_xml).into());

    let (weak, st, key_mark) = (w.as_weak(), Rc::downgrade(shared), mark.to_string());
    w.on_set_method(move |i| {
        let (Some(st), w) = (st.upgrade(), weak.unwrap()) else { return };
        let code = method_code(i);
        let saved = ledger::choose(&st.borrow().conn, company, &key_mark, code);
        if let Err(e) = saved {
            return w.set_status(e.into());
        }
        let mut p = w.get_paper();
        p.payments = declared.clone();
        if let Some(code) = code {
            document::choose_method(&mut p, code);
        }
        w.set_paper(p);
        reload_all(&st);
    });
    let (weak, mark) = (w.as_weak(), mark.to_string());
    w.on_save(move |classification| {
        let (name, text) = if classification { (format!("{mark}-χαρακτηρισμός.xml"), d.cls_xml.clone()) } else { (format!("{mark}.xml"), d.xml.clone()) };
        let weak = weak.clone();
        std::thread::spawn(move || {
            let Some(path) = rfd::FileDialog::new().set_title("Αποθήκευση XML").set_file_name(name).add_filter("XML", &["xml"]).save_file() else { return };
            let message = match std::fs::write(&path, text) {
                Ok(()) => format!("Αποθηκεύτηκε: {}", path.display()),
                Err(e) => format!("Δεν αποθηκεύτηκε: {e}"),
            };
            let _ = weak.upgrade_in_event_loop(move |w| w.set_status(message.into()));
        });
    });
    let (weak, st) = (w.as_weak(), Rc::downgrade(shared));
    w.on_open_party(move |vat| {
        let opened = st.upgrade().map_or(Ok(()), |st| open_party(&st, company, &vat));
        if let (Err(e), Some(w)) = (opened, weak.upgrade()) {
            w.set_status(e.into());
        }
    });
    w.show().map_err(|e| e.to_string())?;
    fit(&w, Place::Over(anchor(&state)));
    state.documents.push((key, w));
    Ok(())
}

/// Ανάλυση ενός MARK σε δικό της παράθυρο.
fn open_mark(shared: &Shared, company: i64, mark: &str) -> Result<(), String> {
    let mut state = shared.borrow_mut();
    state.forget_closed();
    let key = (company, mark.to_string());
    if raise(&state.marks, &key)? {
        return Ok(());
    }
    let w = MarkWindow::new().map_err(|e| e.to_string())?;
    dress(&w);
    fill_mark(&w, &state, company, mark)?;
    let fail = |w: &Weak<MarkWindow>, e: String| {
        let w = w.unwrap();
        w.set_failed(true);
        w.set_status(e.into());
    };

    let (weak, st, m) = (w.as_weak(), Rc::downgrade(shared), mark.to_string());
    w.on_reload(move || {
        let Some(st) = st.upgrade() else { return };
        if let Err(e) = fill_mark(&weak.unwrap(), &st.borrow(), company, &m) {
            fail(&weak, e);
        }
    });
    let (weak, st) = (w.as_weak(), Rc::downgrade(shared));
    w.on_open_mark(move |mark| {
        if let Some(Err(e)) = st.upgrade().map(|st| open_mark(&st, company, &mark)) {
            fail(&weak, e);
        }
    });
    let (weak, st) = (w.as_weak(), Rc::downgrade(shared));
    w.on_open_party(move |vat| {
        if let Some(Err(e)) = st.upgrade().map(|st| open_party(&st, company, &vat)) {
            fail(&weak, e);
        }
    });
    let (weak, st) = (w.as_weak(), Rc::downgrade(shared));
    w.on_open_document(move || {
        if let Some(Err(e)) = st.upgrade().map(|st| open_document(&st, company, &weak.unwrap().get_invoice())) {
            fail(&weak, e);
        }
    });
    let (weak, st, wanted) = (w.as_weak(), Rc::downgrade(shared), key.clone());
    w.on_download(move || {
        let Some(st) = st.upgrade() else { return };
        let main = {
            let mut st = st.borrow_mut();
            st.forget_closed();
            st.wanted = Some(wanted.clone());
            // Τον κωδικό τον ζητά ένα κύριο παράθυρο.
            st.windows.first().filter(|w| w.window().is_visible()).map(|w| w.clone_strong())
        };
        match main {
            Some(main) => main.invoke_lookup(),
            None => fail(&weak, "Άνοιξε το κύριο παράθυρο και ξαναδοκίμασε.".into()),
        }
    });

    w.show().map_err(|e| e.to_string())?;
    fit(&w, Place::Over(anchor(&state)));
    state.marks.push((key, w));
    Ok(())
}

fn fill_mark(w: &MarkWindow, state: &State, company: i64, mark: &str) -> Result<(), String> {
    let own = state.companies.iter().find(|c| c.id == company).map(|c| c.vat.as_str()).unwrap_or_default();
    let a = archive::analysis(&state.conn, company, own, mark)?;
    w.set_mark(mark.into());
    w.set_kind(a.kind.into());
    w.set_state(a.state.into());
    w.set_tone(a.tone);
    w.set_why(a.why.into());
    w.set_seen(a.seen.into());
    w.set_invoice(a.invoice.into());
    w.set_in_books(a.in_books);
    w.set_missing(a.missing);
    w.set_uid(a.uid.into());
    let (valid, nodes) = a.valid.unwrap_or_default();
    w.set_valid(valid.into());
    w.set_valid_nodes(model(nodes));
    w.set_grid(model(document::grid(&a.nodes)));
    w.set_nodes(model(a.nodes));
    // Το παραστατικό πρώτο· στη διπλή διαβίβαση πρώτη η σύγκριση.
    if a.paper.is_some() && !w.get_has_paper() && w.get_valid().is_empty() {
        w.set_tab(2);
    }
    w.set_has_paper(a.paper.is_some());
    w.set_income(a.income);
    w.set_paper(a.paper.unwrap_or_default());
    w.set_links(model(a.links));
    w.set_xml(document::pretty(&a.xml).into());
    Ok(())
}

/// Λήψη του παραστατικού μιας ανάλυσης, στο παρασκήνιο. Μπαίνει στον κουβά, όχι στα βιβλία.
fn lookup(ui: &AppWindow, state: &mut State) -> Result<(), String> {
    let Some(key) = state.wanted.clone() else { return Ok(()) };
    let Some(w) = state.marks.iter().find(|(k, _)| *k == key).map(|(_, w)| w.clone_strong()) else { return Ok(()) };
    w.set_failed(true);
    if ui.get_busy() {
        w.set_status("Περίμενε να τελειώσει η ανάκτηση και ξαναδοκίμασε.".into());
        return Ok(());
    }
    state.wanted = None;
    let company = state.companies.iter().find(|c| c.id == key.0).cloned().ok_or("Η εταιρεία δεν υπάρχει πια στη βάση.")?;
    let vault = state.vault.as_ref().ok_or("Η βάση είναι κλειδωμένη.")?;
    let keys = vault.dec(&company.user_id).and_then(|user| Ok((user, vault.dec(&company.key)?)));
    let (user_id, secret) = match keys {
        Ok((user, secret)) if !user.is_empty() && !secret.is_empty() => (user, secret),
        Ok(_) => {
            w.set_status("Η εταιρεία δεν έχει δικά της κλειδιά myDATA: συμπλήρωσέ τα στην «Επεξεργασία εταιρείας».".into());
            return Ok(());
        }
        Err(e) => {
            w.set_status(e.into());
            return Ok(());
        }
    };
    let mark = w.get_invoice().to_string();
    state.windows.iter().for_each(|w| w.set_busy(true)); // μία λήψη τη φορά
    w.set_busy(true);
    w.set_failed(false);
    w.set_status("Λήψη από το myDATA…".into());
    let (weak, main, path) = (w.as_weak(), ui.as_weak(), db::path(&state.conn));
    std::thread::spawn(move || {
        let client = mydata::Client::new(&user_id, &secret, company.prod);
        let done = archive::lookup(|endpoint, params| client.get(endpoint, params), &mark)
            .and_then(|found| if found.is_empty() { Ok(false) } else { db::keep(&mut db::open(&path)?, company.id, &found).map(|()| true) });
        let (message, failed) = match done {
            Ok(true) => (String::new(), false),
            Ok(false) => ("Η εγγραφή δεν βρέθηκε (ούτε στο myDATA).".to_string(), true),
            Err(e) => (format!("Το παραστατικό {mark} δεν έχει ανακτηθεί και η λήψη του από το myDATA απέτυχε: {e}"), true),
        };
        let _ = main.upgrade_in_event_loop(move |main| {
            if let Some(w) = weak.upgrade() {
                w.set_busy(false);
                w.set_failed(failed);
                w.set_status(message.into());
            }
            main.invoke_finished();
        });
    });
    Ok(())
}

/// Όλα τα παραστατικά με ένα ΑΦΜ, ή με όλα: έσοδα και έξοδα.
fn party_rows(conn: &Connection, company: &Company, vat: Option<&str>) -> Result<[Vec<BookRow>; 2], String> {
    let rows = |kind| -> Result<Vec<BookRow>, String> {
        let mut rows = signed(db::book(conn, company, kind, NaiveDate::default(), Local::now().date_naive() + Months::new(1200))?);
        rows.iter_mut().filter(|r| no_vat(&r.vat_no)).for_each(|r| r.vat_no.clear()); // λιανική με ΑΦΜ 000000000 ή χωρίς: ένας
        rows.retain(|r| vat.is_none_or(|v| r.vat_no == v));
        Ok(rows)
    };
    Ok([rows(Kind::Income)?, rows(Kind::Expense)?])
}

const NO_VAT: &str = "Χωρίς ΑΦΜ (π.χ. λιανική)";


/// Πελάτες ή προμηθευτές, μία γραμμή ο καθένας. Η επιλογή μένει στον ίδιο.
fn reload_balances(ui: &AppWindow, state: &State, view: &mut View, company: &Company) -> Result<(), String> {
    let books = party_rows(&state.conn, company, None)?;
    let [customers, suppliers] = ledger::balances(&state.conn, company.id, &books)?;
    let names: std::collections::HashMap<&str, &str> = books.iter().flatten().map(|r| (r.vat_no.as_str(), r.party.as_str())).collect();
    let customers_page = ui.get_page() == 5;
    let places = vat::places(&state.conn, company.id)?;
    let place = |vat: &str| match vat::of(&places, vat) {
        vat::Place::Retail if !customers_page => vat::Place::Domestic, // λιανικής είναι μόνο πελάτες
        place => place,
    };
    let name = |vat: &str| match names.get(vat) {
        _ if no_vat(vat) => if customers_page { "Πελάτες λιανικής" } else { "Χωρίς ΑΦΜ" }.to_string(),
        Some(name) => name.to_string(),
        None => db::party_name(&state.conn, vat), // μόνο πληρωμές, κανένα παραστατικό
    };
    let words: Vec<String> = fold(&ui.get_party_search()).split_whitespace().map(String::from).collect();
    let mut rows: Vec<(String, ledger::Balance)> = if customers_page { customers } else { suppliers }.into_iter().map(|b| (name(&b.vat), b)).collect();
    // Θέση στο φίλτρο: 0 όλοι. Οι προμηθευτές δεν έχουν «λιανικής».
    let wanted = if customers_page { ui.get_customer_place() } else { ui.get_supplier_place() + i32::from(ui.get_supplier_place() > 0) };
    rows.retain(|(name, b)| {
        if wanted > 0 && place(&b.vat).code() != wanted || ui.get_party_open_only() && b.balance() == 0 {
            return false;
        }
        let hay = fold(&format!("{name} {}", b.vat));
        words.iter().all(|w| hay.contains(w))
    });
    let (column, down) = (ui.get_party_sort(), ui.get_party_descending());
    rows.sort_by(|(a_name, a), (b_name, b)| {
        let by = match column {
            1 => a.vat.cmp(&b.vat),
            2 => a.documents.cmp(&b.documents),
            4 => a.debit.cmp(&b.debit),
            5 => a.credit.cmp(&b.credit),
            6 => a.balance().cmp(&b.balance()),
            7 => place(&a.vat).cmp(&place(&b.vat)),
            8 => a.last.cmp(&b.last),
            _ => std::cmp::Ordering::Equal,
        };
        let names = || fold(a_name).cmp(&fold(b_name)).then_with(|| a.vat.cmp(&b.vat));
        let by = by.then_with(names);
        if down { by.reverse() } else { by }
    });
    let mut total = ledger::Balance::default();
    for (_, b) in &rows {
        total.documents += b.documents;
        total.debit += b.debit;
        total.credit += b.credit;
    }
    let row = |name: &str, b: &ledger::Balance| PartyRow {
        name: name.into(),
        vat: b.vat.as_str().into(),
        documents: b.documents.to_string().into(),
        last: b.last.map(|d| d.format("%d/%m/%Y").to_string()).unwrap_or_default().into(),
        debit: cents(b.debit),
        credit: cents(b.credit),
        balance: cents(b.balance()),
        side: side(b.balance()),
        both: b.both,
        due: cents(b.balance().abs()),
        due_side: side(b.balance()),
        marked: false,
        can_rename: !no_vat(&b.vat),
        place: place(&b.vat).label().into(),
        place_tone: place_tone(&place(&b.vat)),
    };
    let kept = usize::try_from(ui.get_party_selected()).ok().and_then(|i| view.parties.get(i)).cloned();
    // Από το view: μετά από αλλαγή εταιρείας είναι κενό, και η παλιά επιλογή δεν μεταφέρεται.
    let marked: Vec<String> = view.parties.iter().zip(ui.get_party_rows().iter()).filter(|(_, r)| r.marked).map(|(v, _)| v.clone()).collect();
    ui.set_party_total(row(&format!("Σύνολα ({})", rows.len()), &total));
    ui.set_party_rows(model(rows.iter().map(|(name, b)| row(name, b)).collect()));
    view.parties = rows.into_iter().map(|(_, b)| b.vat).collect();
    let selected = kept.and_then(|k| view.parties.iter().position(|v| *v == k));
    view.anchor = selected.unwrap_or(0);
    ui.set_party_selected(selected.map_or(-1, |i| i as i32));
    mark_parties(ui, &view.parties.iter().map(|v| selected.is_some() && marked.contains(v)).collect::<Vec<_>>());
    Ok(())
}

fn place_tone(place: &vat::Place) -> i32 {
    match place { vat::Place::Retail => 9, vat::Place::Domestic => 0, vat::Place::Eu(_) => 3, vat::Place::Abroad(_) => 6 }
}

/// Οι ειδικοί κωδικοί του Μητρώου ΑΑΔΕ, αν έχει η εταιρεία.
fn registry_codes(vault: Option<&Vault>, company: &Company) -> Result<Option<vat::Codes>, String> {
    let Some(vault) = vault else { return Ok(None) };
    let codes = (vault.dec(&company.registry.0)?, vault.dec(&company.registry.1)?);
    Ok((!codes.0.is_empty() && !codes.1.is_empty()).then_some(codes))
}

/// Η νέα επιλογή μετά από κλικ στη γραμμή `i`: μόνη της, με Ctrl προσθήκη ή αφαίρεση, με Shift όλες από την `anchor`.
fn picked(mut marks: Vec<bool>, anchor: usize, i: usize, toggle: bool, range: bool) -> Vec<bool> {
    if toggle && !range {
        marks[i] = !marks[i];
        return marks;
    }
    let (from, to) = if range { (anchor.min(i), anchor.max(i)) } else { (i, i) };
    (0..marks.len()).map(|k| (from..=to).contains(&k)).collect()
}

fn mark_parties(ui: &AppWindow, marks: &[bool]) {
    let rows = ui.get_party_rows();
    let (mut count, mut open) = (0, 0);
    for (i, (mut row, &marked)) in rows.iter().zip(marks).enumerate() {
        count += i32::from(marked);
        open += i32::from(marked && row.due_side != 0);
        if row.marked != marked {
            row.marked = marked;
            rows.set_row_data(i, row);
        }
    }
    ui.set_party_marked(count);
    ui.set_party_open(open);
}

/// Σημερινά υπόλοιπα των επιλεγμένων, σε λεπτά με πρόσημο. Τα μηδενικά λείπουν.
fn marked_dues(ui: &AppWindow) -> Vec<(String, i64)> {
    let due = |r: PartyRow| {
        let cents = (typed_amount(&r.due).ok()?? * 100.0).round() as i64;
        Some((r.vat.into(), if r.due_side == 1 { cents } else { -cents }))
    };
    ui.get_party_rows().iter().filter(|r| r.marked && r.due_side != 0).filter_map(due).collect()
}

/// Τι θα καταχωρίσει ο διάλογος κλεισίματος.
fn show_closing(ui: &AppWindow, view: &mut View) {
    view.closing = marked_dues(ui);
    let line = |label: &str, incoming: bool| {
        let of: Vec<i64> = view.closing.iter().map(|d| d.1).filter(|d| (*d > 0) == incoming).collect();
        Field { label: label.into(), value: format!("{} · {} €", of.len(), cents(of.iter().sum::<i64>().abs())).into() }
    };
    ui.set_closing(model(vec![line("Εισπράξεις", true), line("Πληρωμές", false)]));
    ui.set_closing_count(view.closing.len() as i32);
}

/// Μία είσπραξη ή πληρωμή για κάθε επιλεγμένο, όλες με την ίδια ημερομηνία και μέσο.
fn close_parties(ui: &AppWindow, shared: &Shared, view: &RefCell<View>) -> Result<usize, String> {
    let view = &mut *view.borrow_mut();
    if marked_dues(ui) != view.closing {
        show_closing(ui, view);
        return Err("Τα υπόλοιπα άλλαξαν στο μεταξύ. Έλεγξε τα νέα ποσά.".into());
    }
    let date = parse_date(&ui.get_closing_date()).ok_or("Δώσε έγκυρη ημερομηνία (ηη/μμ/εεεε).")?;
    let method = payment_means().get(ui.get_closing_method().max(0) as usize).ok_or("Διάλεξε μέσο.")?.0;
    let payments: Vec<_> = view.closing.iter().map(|(vat, due)| ledger::Payment {
        vat: vat.clone(), date, incoming: *due > 0, method: method.into(), amount: due.abs() as f64 / 100.0, ..Default::default()
    }).collect();
    ledger::save_all(&shared.borrow().conn, view.company, &payments)?;
    Ok(payments.len())
}

/// Επιλογές του χρήστη για ένα παραστατικό: πρώτη «ό,τι γράφει».
fn method_choices() -> ModelRc<SharedString> {
    model(std::iter::once("Όπως στο παραστατικό").chain(names::PAYMENT_METHODS.iter().map(|m| m.1)).map(Into::into).collect())
}

fn method_code(i: i32) -> Option<&'static str> {
    usize::try_from(i - 1).ok().and_then(|i| names::PAYMENT_METHODS.get(i)).map(|m| m.0)
}

fn method_index(code: Option<&str>) -> i32 {
    names::PAYMENT_METHODS.iter().position(|m| Some(m.0) == code).map_or(0, |i| i as i32 + 1)
}

/// Μέσα είσπραξης και πληρωμής: οι τρόποι του myDATA χωρίς το «επί πιστώσει».
fn payment_means() -> Vec<(&'static str, &'static str)> {
    let rest = names::PAYMENT_METHODS.iter().filter(|m| !["1", "2", ledger::ON_CREDIT].contains(&m.0)).copied();
    [("1", "Τράπεζα"), ("2", "Τράπεζα αλλοδαπής")].into_iter().chain(rest).chain([("0", "Άλλο (π.χ. συμψηφισμός)")]).collect()
}

/// Με αστερίσκο όταν τον όρισε ο χρήστης.
fn method_text(codes: &[String], chosen: bool) -> String {
    let means = |code: &String| payment_means().iter().find(|m| m.0 == code).map(|m| m.1).or(names::find(names::PAYMENT_METHODS, code)).unwrap_or(code).to_string();
    let text = codes.iter().map(means).collect::<Vec<_>>().join(" + ");
    if text.is_empty() { "Δεν δηλώνεται".into() } else if chosen { format!("{text} *") } else { text }
}

fn ledger_row(e: &ledger::Entry) -> LedgerRow {
    let (what, number, tone) = match &e.source {
        ledger::Source::Document { income, .. } => (type_name(&e.invoice_type), number(&e.series, &e.aa), if *income { 1 } else { 2 }),
        ledger::Source::Payment(p) => {
            let notes = if p.notes.is_empty() { String::new() } else { format!(" · {}", p.notes) };
            (format!("{}{notes}", if p.incoming { "Είσπραξη" } else { "Πληρωμή" }), p.reference.clone(), 9)
        }
    };
    LedgerRow {
        date: e.date.format("%d/%m/%Y").to_string().into(),
        what: what.into(),
        number: number.into(),
        method: method_text(&e.methods, e.chosen).into(),
        debit: cents(e.debit),
        credit: cents(e.credit),
        balance: cents(e.balance),
        tone,
        side: side(e.balance),
    }
}

fn cents(v: i64) -> SharedString {
    money(v as f64 / 100.0).into()
}

/// 1 μας οφείλει, 2 οφείλουμε.
fn side(balance: i64) -> i32 {
    match balance { 0 => 0, 1.. => 1, _ => 2 }
}

/// Οι κινήσεις ενός έτους με σειρά ημερομηνίας, το υπόλοιπο των προηγούμενων ετών, και το υπόλοιπο στο τέλος του έτους.
fn ledger_year(all: &[ledger::Entry], year: Option<i32>) -> (Option<i64>, Vec<ledger::Entry>, i64) {
    let before = all.iter().rfind(|e| year.is_some_and(|y| e.date.year() < y)).map(|e| e.balance);
    let shown: Vec<_> = all.iter().filter(|e| year.is_none_or(|y| e.date.year() == y)).cloned().collect();
    let last = shown.last().map_or(before.unwrap_or(0), |e| e.balance);
    (before, shown, last)
}

/// Καρτέλα συναλλασσομένου.
fn open_party(shared: &Shared, company: i64, vat: &str) -> Result<(), String> {
    let vat = if no_vat(vat) { "" } else { vat };
    let w = {
        let state = &mut *shared.borrow_mut();
        state.forget_closed();
        let key = (company, vat.to_string());
        if raise(&state.parties, &key)? {
            return Ok(());
        }
        let owner = state.companies.iter().find(|c| c.id == company).ok_or("Διάλεξε εταιρεία.")?;
        let mut rows = party_rows(&state.conn, owner, Some(vat))?.concat();
        let w = PartyWindow::new().map_err(|e| e.to_string())?;
        dress(&w);
        wire_calendar(w.global());
        w.set_can_rename(!no_vat(vat));
        let place = vat::of(&vat::places(&state.conn, company)?, vat);
        w.set_can_search(place.searchable());
        w.set_place(place.label().into());
        w.set_place_tone(place_tone(&place));
        w.set_vat(vat.into());
        w.set_company(owner.name.as_str().into());
        w.set_methods(method_choices());
        w.set_payment_methods(model(payment_means().iter().map(|m| m.1.into()).collect()));
        w.set_years(model(vec!["Όλα τα έτη".into()]));
        sort_rows(&mut rows, 0, true);
        // Η διεύθυνση από το νεότερο παραστατικό που τη γράφει· συνήθως το πρώτο ή καμία.
        let address = rows.iter().take(10).find_map(|r| {
            let d = db::document(&state.conn, company, &r.mark).ok()?;
            let p = document::paper(&d.xml, "", vat, |_| String::new()).ok()?;
            [p.issuer, p.receiver].into_iter().find(|p| p.own && !p.address.is_empty()).map(|p| p.address.replace('\n', " · "))
        });
        w.set_address(address.unwrap_or_default().into());
        state.parties.push((key, w.clone_strong()));
        w
    };

    // Ό,τι φαίνεται στον πίνακα· None = η γραμμή «από μεταφορά».
    let shown: Rc<RefCell<Vec<Option<ledger::Entry>>>> = Rc::default();
    let at = |shown: &Rc<RefCell<Vec<Option<ledger::Entry>>>>, w: &PartyWindow| {
        usize::try_from(w.get_selected()).ok().and_then(|i| shown.borrow().get(i).cloned().flatten())
    };
    let fail = |w: &PartyWindow, e: &str| {
        w.set_failed(true);
        w.set_status(e.into());
    };

    let (weak, st, s, own_vat) = (w.as_weak(), Rc::downgrade(shared), shown.clone(), vat.to_string());
    w.on_changed(move || {
        let (w, Some(st)) = (weak.unwrap(), st.upgrade()) else { return };
        let read = (|| {
            let st = st.borrow();
            let owner = st.companies.iter().find(|c| c.id == company).ok_or("Η εταιρεία δεν υπάρχει πια στη βάση.")?;
            let books = party_rows(&st.conn, owner, Some(&own_vat))?;
            let all = ledger::load(&st.conn, company, &own_vat, &books)?;
            w.set_name(if no_vat(&own_vat) { NO_VAT.into() } else { db::party_name(&st.conn, &own_vat).into() });
            Ok::<_, String>((books, all))
        })();
        let (books, all) = match read {
            Ok(read) => read,
            Err(e) => return fail(&w, &e),
        };
        w.set_failed(false);
        w.set_status("".into());
        // Θέση 0: όλα τα έτη. Μια κίνηση μπορεί να έφερε νέο έτος· η επιλογή μένει στο ίδιο.
        let year = w.get_years().row_data(w.get_year().max(0) as usize).and_then(|y| y.parse::<i32>().ok());
        let mut years: Vec<i32> = all.iter().rev().map(|e| e.date.year()).collect();
        years.dedup();
        let place = year.and_then(|y| years.iter().position(|o| *o == y)).map_or(0, |i| i + 1);
        let year = place.checked_sub(1).map(|i| years[i]);
        w.set_years(model(std::iter::once("Όλα τα έτη".into()).chain(years.iter().map(|y| y.to_string().into())).collect()));
        w.set_year(place as i32);
        let sums = |rows: &[BookRow]| {
            let rows: Vec<BookRow> = rows.iter().filter(|r| year.is_none_or(|y| r.date.year() == y)).cloned().collect();
            Totals { label: format!("{} {}", rows.len(), if rows.len() == 1 { "παραστατικό" } else { "παραστατικά" }).into(), ..table(&rows).1 }
        };
        w.set_customer(!books[0].is_empty());
        w.set_supplier(!books[1].is_empty());
        w.set_income(sums(&books[0]));
        w.set_expense(sums(&books[1]));

        let kept = at(&s, &w).map(|e| e.source);
        let (before, rows, balance) = ledger_year(&all, year);
        w.set_debit(cents(rows.iter().map(|e| e.debit).sum()));
        w.set_credit(cents(rows.iter().map(|e| e.credit).sum()));
        w.set_balance(cents(balance));
        w.set_side(side(balance));
        let opening = before.map(|b| LedgerRow { what: "Από μεταφορά".into(), balance: cents(b), side: side(b), ..Default::default() });
        // Νεότερα πρώτα, όπως στα βιβλία· το «από μεταφορά» είναι το παλαιότερο.
        w.set_rows(model(rows.iter().rev().map(ledger_row).chain(opening).collect()));
        let rows: Vec<_> = rows.into_iter().rev().map(Some).chain(before.map(|_| None)).collect();
        let same = |e: &ledger::Entry| match (&e.source, &kept) {
            (ledger::Source::Payment(a), Some(ledger::Source::Payment(b))) => a.id == b.id,
            (a, Some(b)) => a == b,
            _ => false,
        };
        w.set_selected(rows.iter().position(|e| e.as_ref().is_some_and(same)).map_or(-1, |i| i as i32));
        *s.borrow_mut() = rows;
        w.invoke_picked();
    });

    let (weak, st, s) = (w.as_weak(), Rc::downgrade(shared), shown.clone());
    w.on_picked(move || {
        let (w, Some(st)) = (weak.unwrap(), st.upgrade()) else { return };
        w.set_selected_kind(match at(&s, &w).map(|e| e.source) {
            None => 0,
            Some(ledger::Source::Payment(_)) => 2,
            Some(ledger::Source::Document { mark, .. }) => {
                w.set_method(method_index(ledger::chosen(&st.borrow().conn, company, &mark).unwrap_or_default().as_deref()));
                1
            }
        });
    });

    let (weak, st, s) = (w.as_weak(), Rc::downgrade(shared), shown.clone());
    w.on_set_method(move |i| {
        let (w, Some(st)) = (weak.unwrap(), st.upgrade()) else { return };
        let Some(ledger::Source::Document { mark, .. }) = at(&s, &w).map(|e| e.source) else { return };
        let saved = ledger::choose(&st.borrow().conn, company, &mark, method_code(i));
        match saved {
            Ok(()) => reload_all(&st),
            Err(e) => fail(&w, &e),
        }
    });

    let (weak, st, s) = (w.as_weak(), Rc::downgrade(shared), shown.clone());
    w.on_open_document(move || {
        let (w, Some(st)) = (weak.unwrap(), st.upgrade()) else { return };
        let Some(ledger::Source::Document { mark, .. }) = at(&s, &w).map(|e| e.source) else { return };
        if let Err(e) = open_document(&st, company, &mark) {
            fail(&w, &e);
        }
    });

    let (weak, st, own_vat) = (w.as_weak(), Rc::downgrade(shared), vat.to_string());
    w.on_save_name(move |name| {
        let (w, Some(st)) = (weak.unwrap(), st.upgrade()) else { return };
        let saved = db::rename_party(&st.borrow().conn, &own_vat, &name);
        match saved {
            Ok(()) => {
                w.set_rename_open(false);
                reload_all(&st);
            }
            Err(e) => w.set_rename_error(e.into()),
        }
    });

    let (weak, st, own_vat) = (w.as_weak(), Rc::downgrade(shared), vat.to_string());
    w.on_search_name(move || {
        let (w, Some(st)) = (weak.unwrap(), st.upgrade()) else { return };
        let ready = (|| {
            let st = st.borrow();
            let owner = st.companies.iter().find(|c| c.id == company).ok_or("Η εταιρεία δεν υπάρχει πια στη βάση.")?;
            Ok::<_, String>((vat::of(&vat::places(&st.conn, company)?, &own_vat), registry_codes(st.vault.as_ref(), owner)?))
        })();
        let (place, codes) = match ready {
            Ok(ready) => ready,
            Err(e) => return w.set_rename_error(e.into()),
        };
        w.set_rename_error("".into());
        w.set_searching(true);
        let (weak, vat) = (w.as_weak(), own_vat.clone());
        std::thread::spawn(move || {
            let found = vat::lookup(&vat, &place, codes.as_ref());
            let _ = weak.upgrade_in_event_loop(move |w| {
                w.set_searching(false);
                match found {
                    Ok(name) => w.set_new_name(name.into()),
                    Err(e) => w.set_rename_error(e.into()),
                }
            });
        });
    });

    // Η κίνηση της φόρμας, όπως ήταν όταν άνοιξε.
    let editing: Rc<RefCell<ledger::Payment>> = Rc::default();
    let (weak, s, form, own_vat) = (w.as_weak(), shown.clone(), editing.clone(), vat.to_string());
    w.on_edit_payment(move |what| {
        let w = weak.unwrap();
        let row = at(&s, &w);
        let mut document = String::new();
        let p = match row {
            Some(ledger::Entry { source: ledger::Source::Payment(p), .. }) if what == 0 => {
                if let Some(mark) = &p.mark {
                    let find = |e: &&ledger::Entry| matches!(&e.source, ledger::Source::Document { mark: m, .. } if m == mark);
                    // Σε άλλο έτος από αυτό που φαίνεται: μόνο το MARK.
                    document = s.borrow().iter().flatten().find(find).map_or(format!("παραστατικό με MARK {mark}"), document_name);
                }
                p
            }
            _ if what == 0 => return,
            row => {
                let mut p = ledger::Payment { vat: own_vat.clone(), date: Local::now().date_naive(), incoming: what == 1, method: payment_means()[0].0.into(), ..Default::default() };
                // Επιλεγμένο παραστατικό με ανοιχτό ποσό προς την ίδια κατεύθυνση: προτείνεται η εξόφλησή του.
                if let Some(e) = row.filter(|e| e.open > 0 && (e.debit > e.credit) == p.incoming)
                    && let ledger::Source::Document { mark, .. } = &e.source
                {
                    (p.mark, p.amount, document) = (Some(mark.clone()), e.open as f64 / 100.0, document_name(&e));
                }
                p
            }
        };
        w.set_form(PaymentForm {
            id: p.id as i32,
            incoming: p.incoming,
            date: p.date.format("%d/%m/%Y").to_string().into(),
            amount: if p.amount > 0.0 { money(p.amount).into() } else { "".into() },
            method: payment_means().iter().position(|m| m.0 == p.method).unwrap_or(0) as i32,
            document: document.into(),
            linked: p.mark.is_some(),
            reference: p.reference.as_str().into(),
            notes: p.notes.as_str().into(),
        });
        *form.borrow_mut() = p;
        w.set_form_error("".into());
        w.set_form_open(true);
    });

    let (weak, st, form) = (w.as_weak(), Rc::downgrade(shared), editing.clone());
    w.on_save_payment(move || {
        let (w, Some(st)) = (weak.unwrap(), st.upgrade()) else { return };
        let f = w.get_form();
        let saved = (|| {
            let p = form.borrow().clone();
            let amount = typed_amount(&f.amount)?.filter(|v| *v >= 0.005).ok_or("Γράψε το ποσό.")?;
            let p = ledger::Payment {
                date: parse_date(&f.date).ok_or("Δώσε έγκυρη ημερομηνία (ηη/μμ/εεεε).")?,
                incoming: f.incoming,
                method: payment_means().get(f.method.max(0) as usize).ok_or("Διάλεξε μέσο.")?.0.into(),
                amount: (amount * 100.0).round() / 100.0,
                mark: p.mark.clone().filter(|_| f.linked),
                reference: f.reference.trim().into(),
                notes: f.notes.trim().into(),
                ..p
            };
            ledger::save(&st.borrow().conn, company, &p)
        })();
        match saved {
            Ok(()) => {
                w.set_form_open(false);
                reload_all(&st);
            }
            Err(e) => w.set_form_error(e.into()),
        }
    });

    let (weak, st) = (w.as_weak(), Rc::downgrade(shared));
    w.on_delete_payment(move || {
        let (w, Some(st)) = (weak.unwrap(), st.upgrade()) else { return };
        let deleted = ledger::delete(&st.borrow().conn, company, editing.borrow().id);
        match deleted {
            Ok(()) => {
                w.set_form_open(false);
                reload_all(&st);
            }
            Err(e) => w.set_form_error(e.into()),
        }
    });

    let weak = w.as_weak();
    w.on_save(move || {
        let w = weak.unwrap();
        let year = w.get_years().row_data(w.get_year().max(0) as usize).unwrap_or_default();
        let who = if w.get_name().is_empty() { w.get_vat() } else { w.get_name() };
        let doc = pdf::party(&w, &year, &Local::now().format("%d/%m/%Y %H:%M").to_string());
        let weak = w.as_weak();
        save_pdf("Αποθήκευση καρτέλας", format!("Καρτέλα {who} - {year}"), doc, move |text, failed| {
            let _ = weak.upgrade_in_event_loop(move |w| {
                w.set_failed(failed);
                w.set_status(text.into());
            });
        });
    });
    w.invoke_changed();
    w.show().map_err(|e| e.to_string())?;
    fit(&w, Place::Over(anchor(&shared.borrow())));
    Ok(())
}

/// Η καρτέλα με έτοιμη φόρμα είσπραξης ή πληρωμής για όλο το υπόλοιπο.
fn settle(shared: &Shared, company: i64, row: &PartyRow) -> Result<(), String> {
    open_party(shared, company, &row.vat)?;
    let w = shared.borrow().parties.iter().find(|(k, _)| k.0 == company && k.1 == row.vat.as_str()).map(|(_, w)| w.clone_strong());
    // Φόρμα που είναι ήδη ανοιχτή δεν χάνεται.
    let Some(w) = w.filter(|w| !w.get_form_open() && row.due_side != 0) else { return Ok(()) };
    w.set_selected(-1); // όχι για ένα μόνο παραστατικό
    w.invoke_picked();
    w.invoke_edit_payment(row.due_side);
    w.set_form(PaymentForm { amount: row.due.clone(), ..w.get_form() });
    Ok(())
}

fn document_name(e: &ledger::Entry) -> String {
    format!("{} {} της {}", type_name(&e.invoice_type), number(&e.series, &e.aa), e.date.format("%d/%m/%Y"))
}

/// Τα παραστατικά μιας γραμμής του Συνοπτικού βιβλίου, με τα ίδια σύνολα.
fn open_period(ui: &AppWindow, shared: &Shared, view: &View, period: i32, income: bool) -> Result<(), String> {
    let mut state = shared.borrow_mut();
    state.forget_closed();
    let company = state.company(ui).cloned().ok_or("Διάλεξε εταιρεία.")?;
    let kind = if income { Kind::Income } else { Kind::Expense };
    let (year, quarterly) = (view.years[ui.get_book_year().max(0) as usize], ui.get_book_quarterly());
    let (from, to) = reports::vat_bounds(year, quarterly, period as u32 + 1);
    let stock = db::stock_in_yearly(&state.conn)?;
    let docs = db::report_docs(&state.conn, company.id, kind, from, to, false)?;
    let net: std::collections::HashMap<_, _> = docs
        .iter()
        .filter(|d| !d.informational() && reports::counts(kind, &d.status, ui.get_book_unclassified()))
        .map(|d| (d.mark.as_str(), d.book_net(stock)))
        .collect();
    let mut rows = signed(db::book(&state.conn, &company, kind, from, to)?);
    rows.retain_mut(|r| net.get(r.mark.as_str()).map(|v| r.net = *v).is_some());
    sort_rows(&mut rows, 0, true);

    let label = if quarterly { QUARTERS[period as usize] } else { MONTHS[period as usize] };
    let heading = format!("{} {label} {year} · {}", if income { "Έσοδα" } else { "Έξοδα" }, company.name);
    open_list(ui, shared, &mut state, company.id, heading, income, rows, Parts::None)
}

/// Τα παραστατικά ενός κελιού της Συμφωνίας Φ2. `row` −1 = σύνολο στήλης, `col` −1 = καθαρή αξία.
fn open_agreement(ui: &AppWindow, shared: &Shared, view: &View, income: bool, row: i32, col: i32) -> Result<(), String> {
    let mut state = shared.borrow_mut();
    state.forget_closed();
    let company = state.company(ui).cloned().ok_or("Διάλεξε εταιρεία.")?;
    let kind = if income { Kind::Income } else { Kind::Expense };
    let m = view.agreement.get(!income as usize).ok_or("Διάλεξε περίοδο.")?;
    let e3 = usize::try_from(row).ok().and_then(|i| m.rows.get(i)).map(|r| r.0.as_str());
    let col = usize::try_from(col).ok().and_then(|i| m.cols.get(i)).copied();
    let parts = m.parts(e3, col);
    let bases = !m.columns(col).0.is_empty();
    let (year, n) = (view.years[ui.get_vat_year().max(0) as usize], ui.get_vat_period().max(0) as u32 + 1);
    let (from, to) = reports::vat_bounds(year, company.quarterly, n);
    let mut rows = signed(db::book(&state.conn, &company, kind, from, to)?);
    rows.retain_mut(|r| {
        let Some(part) = parts.get(&r.mark) else { return false };
        r.part = *part;
        let whole = (part.1 - r.vat).abs() < 0.015 && (!bases || (part.0 - r.net).abs() < 0.015);
        r.status = if whole { "whole" } else { "partial" }.into();
        true
    });
    sort_rows(&mut rows, 0, true);
    let account = match e3 {
        Some("") => "χωρίς Ε3".to_string(),
        Some(e) => e.to_string(),
        None => "όλοι οι λογαριασμοί".to_string(),
    };
    let what = match col {
        None => "Καθαρή αξία".to_string(),
        Some(c) => [column_code(c), column_name(c)].join(" ").trim().to_string(),
    };
    let period = if company.quarterly { QUARTERS[n as usize - 1] } else { MONTHS[n as usize - 1] };
    let heading = format!("{what} · {account} · {period} {year} · {}", company.name);
    let cell = m.cell(e3, col);
    open_list(ui, shared, &mut state, company.id, heading, income, rows, Parts::Cell(cell.0, cell.1))
}

/// Τα παραστατικά ενός λογαριασμού της Ανάλυσης Ε3.
fn open_account(ui: &AppWindow, shared: &Shared, view: &View, account: i32) -> Result<(), String> {
    let mut state = shared.borrow_mut();
    state.forget_closed();
    let company = state.company(ui).cloned().ok_or("Διάλεξε εταιρεία.")?;
    let a = usize::try_from(account).ok().and_then(|i| view.accounts.get(i)).ok_or("Διάλεξε λογαριασμό.")?;
    let (kind, year) = (if a.income { Kind::Income } else { Kind::Expense }, view.e3.year);
    let docs = year_docs(&state, company.id, kind, year)?;
    let parts: std::collections::HashMap<_, _> =
        docs.iter().filter(|d| reports::counts(kind, &d.status, false)).filter_map(|d| Some((d.mark.as_str(), d.account(&a.kind, &a.category)?))).collect();
    let (from, to) = (reports::vat_bounds(year, false, 1).0, reports::vat_bounds(year, false, 12).1);
    let mut rows = signed(db::book(&state.conn, &company, kind, from, to)?);
    rows.retain_mut(|r| {
        let Some(part) = parts.get(r.mark.as_str()) else { return false };
        r.part.0 = *part;
        // Όλη η καθαρή αξία ή η μικτή, όταν ο ΦΠΑ μπαίνει στο Ε3.
        let whole = (part - r.net).abs() < 0.015 || (part - r.net - r.vat).abs() < 0.015;
        r.status = if whole { "whole" } else { "partial" }.into();
        true
    });
    sort_rows(&mut rows, 0, true);
    let name = names::find(names::CLS_TYPES, &a.kind).unwrap_or("Χωρίς τύπο Ε3");
    let heading = format!("{} · {name} · {} · {year} · {}", if a.kind.is_empty() { "—" } else { &a.kind }, a.category, company.name);
    let (income, amount) = (a.income, a.amount);
    open_list(ui, shared, &mut state, company.id, heading, income, rows, Parts::Account(amount))
}

/// Ανάλυση Ε3 σε PDF, στο αρχείο που διαλέγει ο χρήστης.
fn save_e3(ui: &AppWindow, state: &State, view: &View) -> Result<(), String> {
    let company = state.company(ui).ok_or("Διάλεξε εταιρεία.")?;
    let doc = e3::pdf(&view.e3, company, &Local::now().format("%d/%m/%Y %H:%M").to_string());
    let weak = ui.as_weak();
    save_pdf("Αποθήκευση Ανάλυσης Ε3", format!("Ε3 {} - {}", view.e3.year, company.name), doc, move |text, failed| {
        let _ = weak.upgrade_in_event_loop(move |ui| say(&ui, &text, failed));
    });
    Ok(())
}

/// Το έντυπο Φ2 ή η Συμφωνία Φ2 της περιόδου σε PDF, όποιο φαίνεται.
fn save_f2(ui: &AppWindow, state: &State, view: &View) -> Result<(), String> {
    let company = state.company(ui).ok_or("Διάλεξε εταιρεία.")?;
    let (year, period) = (view.years[ui.get_vat_year().max(0) as usize], ui.get_vat_periods().row_data(ui.get_vat_period().max(0) as usize).unwrap_or_default());
    let (period, now) = (format!("{} {year}", period.trim_end_matches('.')), Local::now().format("%d/%m/%Y %H:%M").to_string());
    let (what, doc) = if ui.get_vat_tab() == 1 {
        ("Συμφωνία Φ2", pdf::agreement(ui, &format!("{} · ΑΦΜ {}", company.name, company.vat), &period, &now))
    } else {
        // Με λάθος ποσό το έντυπο δείχνει την αυτόματη τιμή· να μη βγει έτσι στο χαρτί.
        typed_amount(&ui.get_vat_credit()).and(typed_amount(&ui.get_vat_debit()))?;
        ("Φ2", pdf::f2(ui, &now))
    };
    let weak = ui.as_weak();
    save_pdf("Αποθήκευση σε PDF", format!("{what} {period} - {}", company.name), doc, move |text, failed| {
        let _ = weak.upgrade_in_event_loop(move |ui| say(&ui, &text, failed));
    });
    Ok(())
}

/// Η λίστα πελατών ή προμηθευτών σε PDF, όπως φαίνεται.
fn save_parties(ui: &AppWindow, state: &State) -> Result<(), String> {
    let company = state.company(ui).ok_or("Διάλεξε εταιρεία.")?;
    let doc = pdf::parties(ui, &format!("{} · ΑΦΜ {}", company.name, company.vat), &Local::now().format("%d/%m/%Y %H:%M").to_string());
    let what = if ui.get_page() == 5 { "Πελάτες" } else { "Προμηθευτές" };
    let weak = ui.as_weak();
    save_pdf("Αποθήκευση σε PDF", format!("{what} - {}", company.name), doc, move |text, failed| {
        let _ = weak.upgrade_in_event_loop(move |ui| say(&ui, &text, failed));
    });
    Ok(())
}

/// Ρωτά πού και γράφει το PDF στο παρασκήνιο. `tell`: πού γράφτηκε ή γιατί όχι.
fn save_pdf(title: &'static str, name: String, doc: pdf::Doc, tell: impl Fn(String, bool) + Send + 'static) {
    let name: String = name.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) { '-' } else { c }).collect();
    std::thread::spawn(move || {
        let Some(path) = rfd::FileDialog::new().set_title(title).set_file_name(format!("{name}.pdf")).add_filter("PDF", &["pdf"]).save_file() else { return };
        match doc.finish().and_then(|b| std::fs::write(&path, b).map_err(|e| format!("Το PDF δεν αποθηκεύτηκε: {e}"))) {
            Ok(()) => tell(format!("Αποθηκεύτηκε: {}", path.display()), false),
            Err(e) => tell(e, true),
        }
    });
}

/// Σύνολα των στηλών συμμετοχής μιας λίστας: κελί της Συμφωνίας Φ2 (αξία, ΦΠΑ) ή λογαριασμός Ε3.
enum Parts {
    None,
    Cell(f64, f64),
    Account(f64),
}

/// Παράθυρο με λίστα παραστατικών.
#[allow(clippy::too_many_arguments)]
fn open_list(ui: &AppWindow, shared: &Shared, state: &mut State, company: i64, heading: String, income: bool, rows: Vec<BookRow>, parts: Parts) -> Result<(), String> {
    let w = ListWindow::new().map_err(|e| e.to_string())?;
    dress(&w);
    keep_layout(w.global());
    w.set_heading(heading.into());
    w.set_income(income);
    let (mode, net, vat) = match parts {
        Parts::None => (0, 0.0, 0.0),
        Parts::Cell(net, vat) => (1, net, vat),
        Parts::Account(amount) => (2, amount, 0.0),
    };
    w.set_parts(mode);
    let show = move |w: &ListWindow, rows: &[BookRow]| {
        let (table, mut totals) = table(rows);
        (totals.part, totals.part_vat) = (money(net).into(), money(vat).into());
        w.set_rows(table);
        w.set_totals(totals);
    };
    show(&w, &rows);
    let rows = Rc::new(RefCell::new(rows));
    let (weak, r) = (w.as_weak(), rows.clone());
    w.on_sorted(move || {
        let (w, mut rows) = (weak.unwrap(), r.borrow_mut());
        w.set_selected(-1);
        sort_rows(&mut rows, w.get_sort_column(), w.get_sort_descending());
        show(&w, &rows);
    });
    // Weak: το State κρατά το παράθυρο, όχι και το αντίστροφο.
    let (st, id) = (Rc::downgrade(shared), company);
    let main = ui.as_weak();
    w.on_open_document(move |i| {
        let (Some(st), Some(mark)) = (st.upgrade(), rows.borrow().get(i as usize).map(|r| r.mark.clone())) else { return };
        let opened = open_document(&st, id, &mark);
        if let (Err(e), Some(ui)) = (opened, main.upgrade()) {
            say(&ui, &e, true);
        }
    });
    let (st, main) = (Rc::downgrade(shared), ui.as_weak());
    w.on_open_party(move |vat| {
        let opened = st.upgrade().map_or(Ok(()), |st| open_party(&st, id, &vat));
        if let (Err(e), Some(ui)) = (opened, main.upgrade()) {
            say(&ui, &e, true);
        }
    });
    w.show().map_err(|e| e.to_string())?;
    fit(&w, Place::Over(anchor(&state)));
    state.lists.push(w);
    Ok(())
}

/// Κλειδωμένη βάση: φαίνεται μόνο το παράθυρο εισόδου.
fn locked(state: &State) -> bool {
    state.login.as_ref().is_some_and(|w| w.window().is_visible())
}

/// Μετά από άνοιγμα βάσης ή σωστό κωδικό: ανοίγει τα κύρια παράθυρα, ή ζητά τον κωδικό (σε βάση χωρίς χρήστη, ορίζει
/// τον πρώτο). Το ένα εμφανίζεται πριν κρυφτεί το άλλο: χωρίς κανένα παράθυρο η εφαρμογή κλείνει.
fn enter(shared: &Shared) -> Result<(), String> {
    if shared.borrow().vault.is_none() {
        return ask_password(shared);
    }
    let due = {
        let mut st = shared.borrow_mut();
        reload_companies(&mut st)?;
        std::mem::take(&mut st.fetch_due)
    };
    reload_all(shared);
    reveal(&shared.borrow())?;
    let first = shared.borrow().windows.first().map(|w| w.as_weak());
    if let Some(ui) = first.filter(|_| due).and_then(|w| w.upgrade()) {
        ui.invoke_startup();
    }
    Ok(())
}

fn reveal(state: &State) -> Result<(), String> {
    for w in state.windows.iter().filter(|w| !w.window().is_visible()) {
        if state.placed.get() { w.show() } else { unveil(w) }.map_err(|e| e.to_string())?;
    }
    state.placed.set(true); // από εδώ και πέρα κρύβονται μόνο όσο ζητιέται κωδικός, και μένουν στη θέση τους
    state.login.iter().for_each(|w| drop(w.hide()));
    Ok(())
}

/// Το πρώτο κύριο παράθυρο, εκεί και όσο ήταν όταν έκλεισε η εφαρμογή.
fn unveil(w: &AppWindow) -> Result<(), slint::PlatformError> {
    let Some((place, maximized)) = saved_place(&layout()) else {
        w.show()?;
        fit(w, Place::Here);
        return Ok(());
    };
    // Πριν εμφανιστεί, για να μη φαίνεται να μετακινείται.
    w.window().set_position(slint::PhysicalPosition::new(place.x, place.y));
    w.window().set_size(slint::PhysicalSize::new(place.w as u32, place.h as u32));
    w.window().set_maximized(maximized);
    w.show()?;
    fit(w, Place::Saved);
    Ok(())
}

fn ask_password(shared: &Shared) -> Result<(), String> {
    let rec = db::auth_record(&shared.borrow().conn)?;
    let w = shared.borrow().login.as_ref().map(|w| w.clone_strong());
    let w = w.map_or_else(|| login_window(shared).map_err(|e| e.to_string()), Ok)?;
    let mut st = shared.borrow_mut();
    let path = db::path(&st.conn);
    let part = |p: Option<&std::ffi::OsStr>| SharedString::from(p.unwrap_or_default().to_string_lossy().as_ref());
    w.set_file(part(path.file_name()));
    w.set_folder(part(path.parent().map(|p| p.as_os_str())));
    w.set_create(rec.is_none());
    w.set_user(rec.map(|r| r.user).unwrap_or_default().into());
    w.set_password("".into());
    w.set_remember(false);
    w.set_error("".into());
    if !locked(&st) {
        if let Some(ui) = st.windows.iter().find(|w| w.window().is_visible()) {
            keep_place(ui);
        }
        w.show().map_err(|e| e.to_string())?;
        fit(&w, Place::Over(saved_place(&layout()).map(|(place, _)| place)));
    }
    w.invoke_start();
    st.login = Some(w);
    // Στην εκκίνηση τα κύρια δεν έχουν ανοίξει ακόμα· όσα έκλεισε ο χρήστης δεν ξανανοίγουν.
    if st.windows.iter().any(|w| w.window().is_visible()) {
        st.forget_closed();
        st.windows.iter().for_each(|w| drop(w.hide()));
    }
    Ok(())
}

fn login_window(shared: &Shared) -> Result<LoginWindow, slint::PlatformError> {
    let w = LoginWindow::new()?;
    dress(&w);
    let (weak, st) = (w.as_weak(), Rc::downgrade(shared));
    w.on_login(move || {
        let (w, Some(st)) = (weak.unwrap(), st.upgrade()) else { return };
        let done = login(&mut st.borrow_mut(), w.get_create(), w.get_user().trim(), &w.get_password());
        if let Err(e) = done {
            w.set_error(e.into());
            return w.invoke_start();
        }
        w.set_password("".into());
        let mut problem = None;
        if w.get_remember() {
            let mut st = st.borrow_mut();
            let kept = db::auth_record(&st.conn).and_then(|rec| match (&st.vault, rec) {
                (Some(v), Some(rec)) => v.remember(&rec),
                _ => Err("Η βάση είναι κλειδωμένη.".into()),
            });
            st.remembered = kept.is_ok();
            problem = kept.err();
        }
        if let Err(e) = enter(&st) {
            w.set_error(e.into());
        } else if let (Some(e), Some(ui)) = (problem, st.borrow().windows.first()) {
            say(ui, &e, true);
        }
    });
    // Το άνοιγμα αρχείου το κάνει το κύριο παράθυρο, κρυμμένο.
    let st = Rc::downgrade(shared);
    w.on_choose_database(move || {
        let ui = st.upgrade().and_then(|st| st.borrow().windows.first().map(|w| w.as_weak()));
        if let Some(ui) = ui.and_then(|w| w.upgrade()) {
            ui.invoke_choose_database(false);
        }
    });
    Ok(w)
}

/// Ξεκλείδωμα χωρίς κωδικό, αν ο χρήστης το έχει επιλέξει για αυτή τη βάση.
fn recall(state: &mut State) {
    state.vault = db::auth_record(&state.conn).ok().flatten().and_then(|rec| Vault::recall(&rec));
    state.remembered = state.vault.is_some();
}

fn acceptable(user: &str, password: &str) -> Result<(), String> {
    if user.is_empty() || password.chars().count() < 3 {
        return Err("Δώσε όνομα χρήστη και κωδικό με τουλάχιστον 3 χαρακτήρες.".into());
    }
    Ok(())
}

/// Νέος κωδικός της βάσης. Αν ήταν αποθηκευμένος στον υπολογιστή, μένει. Επιστρέφει τι δεν πήγε καλά μετά την αλλαγή.
fn change_password(state: &mut State, old: &str, user: &str, new: &str, again: &str) -> Result<Option<String>, String> {
    acceptable(user, new)?;
    if new != again {
        return Err("Ο νέος κωδικός δεν είναι ίδιος και στις δύο θέσεις.".into());
    }
    let (vault, before, after) = db::change_auth(&mut state.conn, old, user, new)?;
    let mut problem = None;
    if state.remembered {
        problem = vault.remember(&after).and_then(|()| auth::forget(&before)).err();
        state.remembered = Vault::recall(&after).is_some();
    }
    state.vault = Some(vault);
    state.windows.iter().for_each(|w| w.set_remembered(state.remembered));
    Ok(problem)
}

fn login(state: &mut State, create: bool, user: &str, password: &str) -> Result<(), String> {
    let vault = if create {
        acceptable(user, password)?;
        db::create_auth(&mut state.conn, user, password)?
    } else {
        Vault::unlock(&db::auth_record(&state.conn)?.ok_or("Η βάση δεν έχει χρήστη.")?, user, password)?
    };
    state.vault = Some(vault);
    Ok(())
}

/// Οι κωδικοί Μητρώου για αποθήκευση: χωρίς όνομα σβήνονται, με κενό κωδικό μένει ο αποθηκευμένος.
fn registry_form(vault: &Vault, company: &Company, user: &str, password: &str) -> Result<(String, String), String> {
    let user = user.trim();
    if user.is_empty() {
        return Ok(Default::default());
    }
    let password = if password.is_empty() { company.registry.1.clone() } else { vault.enc(password) };
    if password.is_empty() {
        return Err("Γράψε και τον κωδικό.".into());
    }
    Ok((vault.enc(user), password))
}

/// Έλεγχος και αποθήκευση της φόρμας εταιρείας (id 0 = νέα)· επιστρέφει το id.
fn save_company(state: &State, id: i64, form: &CompanyForm) -> Result<i64, String> {
    let vault = state.vault.as_ref().ok_or("Η βάση είναι κλειδωμένη.")?;
    let old = state.companies.iter().find(|o| o.id == id);
    let key = match form.key.trim() {
        "" => old.map(|o| o.key.clone()).unwrap_or_default(),
        key => vault.enc(key),
    };
    let user_id = form.user_id.trim();
    let c = Company { id, name: form.name.trim().into(), vat: form.vat.trim().into(), user_id: vault.enc(user_id), key, prod: form.prod, quarterly: form.quarterly, ..Default::default() };
    if c.name.is_empty() || user_id.is_empty() || c.key.is_empty() {
        return Err("Συμπλήρωσε επωνυμία, myDATA User ID και Subscription Key.".into());
    }
    if c.vat.len() != 9 || !c.vat.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Το ΑΦΜ πρέπει να έχει 9 ψηφία.".into());
    }
    db::save_company(&state.conn, &c)
}

/// Έτοιμα διαστήματα της φόρμας: για την αρχική λήψη μετρά μόνο το «Από».
fn preset(today: NaiveDate, past: bool, i: i32) -> (NaiveDate, NaiveDate) {
    let months = [1, 3, 6, 12, 12].get(i as usize).copied().unwrap_or(12);
    let month = today.with_day(1).expect("1η του μήνα");
    let start = month - Months::new(month.month0() % months); // αρχή μήνα, τριμήνου, εξαμήνου, έτους
    let start = start - Months::new(if !past { 0 } else if i == 4 { 24 } else { months });
    (start, start + Months::new(months) - chrono::Days::new(1))
}

/// Ό,τι ξέρει η βάση για τις ανακτήσεις της εταιρείας.
fn fill_fetch(w: &FetchWindow, conn: &Connection, company: i64) -> Result<(), String> {
    let greek = |d: NaiveDate| d.format("%d/%m/%Y").to_string();
    let (mut ready, mut any, mut start) = (true, false, None);
    for kind in [Kind::Income, Kind::Expense] {
        let marks = db::marks(conn, company, kind)?;
        let (last, top) = db::last_fetch(conn, company, kind)?;
        let field = |label: &str, value: String| Field { label: label.into(), value: if value.is_empty() { "—".into() } else { value.into() } };
        let fields = model(vec![
            field("Τελευταία λήψη", last),
            field("Βιβλίο από", marks.start.map(greek).unwrap_or_default()),
            field("Έλεγχος ως MARK", if marks.ready() { marks.transmitted.min(marks.received).to_string() } else { String::new() }),
            field("Τελευταίο MARK", top.map(|m| m.to_string()).unwrap_or_default()),
        ]);
        if kind == Kind::Income { w.set_income(fields) } else { w.set_expense(fields) }
        ready &= marks.ready();
        any |= top.is_some();
        start = start.or(marks.start);
    }
    w.set_ready(ready);
    w.set_has_documents(any);
    if let Some(start) = start {
        w.set_since(greek(start).into());
    }
    Ok(())
}

/// Η φόρμα ανάκτησης της εταιρείας του παραθύρου. Όσο τρέχει ανάκτηση, δείχνει εκείνη.
fn open_fetch(ui: &AppWindow, shared: &Shared, state: &mut State, company: &Company) -> Result<(), String> {
    let show = |w: &FetchWindow| w.hide().and_then(|()| w.show()).map_err(|e| e.to_string());
    if let Some((id, w)) = &state.fetching {
        if w.get_busy() || (*id == company.id && w.window().is_visible()) {
            return show(w);
        }
        let _ = w.hide();
    }
    let w = FetchWindow::new().map_err(|e| e.to_string())?;
    dress(&w);
    wire_calendar(w.global());
    let greek = |d: NaiveDate| SharedString::from(d.format("%d/%m/%Y").to_string());
    let today = Local::now().date_naive();
    w.set_company(company.name.as_str().into());
    w.set_today(greek(today));
    w.set_since(greek(preset(today, false, 3).0));
    let (from, to) = preset(today, true, 3);
    w.set_from(greek(from));
    w.set_to(greek(to));
    fill_fetch(&w, &state.conn, company.id)?;

    let weak = w.as_weak();
    w.on_preset(move |i| {
        let w = weak.unwrap();
        let (from, to) = preset(Local::now().date_naive(), w.get_past(), i);
        if w.get_past() {
            w.set_from(greek(from));
            w.set_to(greek(to));
        } else {
            w.set_since(greek(from));
        }
    });

    let (weak, main, st, id) = (w.as_weak(), ui.as_weak(), shared.clone(), company.id);
    w.on_run(move || {
        let w = weak.unwrap();
        if w.get_busy() {
            return;
        }
        let today = Local::now().date_naive();
        let job = if w.get_past() {
            parse_date(&w.get_from()).zip(parse_date(&w.get_to())).filter(|(a, z)| a <= z).map(|(a, z)| Job::Period(a, z)).ok_or(BAD_DATES)
        } else if w.get_ready() {
            Ok(Job::New)
        } else {
            parse_date(&w.get_since()).filter(|d| *d <= today).map(Job::First).ok_or("Δώσε έγκυρη ημερομηνία (ηη/μμ/εεεε), έως και σήμερα.")
        };
        let st = st.borrow();
        let started = job.map_err(String::from).and_then(|job| {
            let company = st.companies.iter().find(|c| c.id == id).ok_or("Η εταιρεία δεν υπάρχει πια στη βάση.")?;
            // Αν έκλεισε το παράθυρο που άνοιξε τη φόρμα, συνεχίζει με όποιο είναι ανοιχτό.
            let ui = main.upgrade().filter(|u| u.window().is_visible()).or_else(|| st.windows.iter().find(|u| u.window().is_visible()).map(|u| u.clone_strong()));
            fetch(&ui.ok_or("Άνοιξε πρώτα το κύριο παράθυρο.")?, Some(&w), &st, std::slice::from_ref(company), job, today)
        });
        if let Err(e) = started {
            w.set_failed(true);
            w.set_status(e.into());
        }
    });
    w.show().map_err(|e| e.to_string())?;
    fit(&w, Place::Over(anchor(&state)));
    state.fetching = Some((company.id, w));
    Ok(())
}

/// Λήψη των νέων στο άνοιγμα, για κάθε εταιρεία που έχει κάνει αρχική λήψη: οι άλλες πρέπει πρώτα να διαλέξουν από πότε.
fn startup(ui: &AppWindow, state: &State) -> Result<(), String> {
    let mut ready = vec![];
    for c in &state.companies {
        if db::marks(&state.conn, c.id, Kind::Income)?.ready() && db::marks(&state.conn, c.id, Kind::Expense)?.ready() {
            ready.push(c.clone());
        }
    }
    if ready.is_empty() {
        if !state.companies.is_empty() {
            say(ui, "Η λήψη στο άνοιγμα χρειάζεται πρώτα μια αρχική λήψη από την «Ανάκτηση παραστατικών».", false);
        }
        return Ok(());
    }
    fetch(ui, None, state, &ready, Job::New, Local::now().date_naive())
}

/// Ανάκτηση στο παρασκήνιο: παραστατικά → βάση → οθόνη, και μετά οι επωνυμίες που λείπουν. Οι εταιρείες με τη σειρά·
/// αν μία αποτύχει, οι άλλες συνεχίζουν.
fn fetch(ui: &AppWindow, form: Option<&FetchWindow>, state: &State, companies: &[Company], job: Job, today: NaiveDate) -> Result<(), String> {
    if ui.get_busy() {
        return Err("Περίμενε να τελειώσει η ανάκτηση και ξαναδοκίμασε.".into());
    }
    let vault = state.vault.as_ref().ok_or("Η βάση είναι κλειδωμένη. Άνοιξε ξανά την ανάκτηση από το μενού.")?;
    let (mut jobs, mut failures) = (vec![], vec![]);
    for company in companies {
        match vault.dec(&company.user_id).and_then(|user| Ok((user, vault.dec(&company.key)?))) {
            Ok((user, key)) if !user.is_empty() && !key.is_empty() && !company.vat.is_empty() => {
                // Χωρίς αυτούς η λήψη συνεχίζει, απλώς ψάχνει επωνυμίες μόνο στο VIES.
                jobs.push((company.clone(), user, key, registry_codes(Some(vault), company).unwrap_or_default()));
            }
            Ok(_) => failures.push(format!("{}: δεν έχει ΑΦΜ ή δικά της κλειδιά myDATA. Συμπλήρωσέ τα στην «Επεξεργασία εταιρείας».", company.name)),
            Err(e) => failures.push(format!("{}: {e}", company.name)),
        }
    }
    if jobs.is_empty() {
        return Err(failures.join(" "));
    }
    state.windows.iter().for_each(|w| w.set_busy(true)); // μία ανάκτηση τη φορά
    say(ui, "Σύνδεση με το myDATA…", false);
    if let Some(form) = form {
        form.set_busy(true);
        form.set_failed(false);
        form.set_status("Σύνδεση με το myDATA…".into());
    }
    let (weak, form, path) = (ui.as_weak(), form.map(|f| f.as_weak()), db::path(&state.conn));
    std::thread::spawn(move || {
        let tell = |message: String, failed: bool, reload: bool, done: bool| {
            let form = form.clone();
            let _ = weak.upgrade_in_event_loop(move |ui| {
                say(&ui, &message, failed); // και εδώ: η φόρμα μπορεί να έκλεισε
                if let Some(form) = form.and_then(|f| f.upgrade()) {
                    form.set_failed(failed);
                    form.set_status(message.into());
                }
                if done {
                    ui.invoke_finished();
                } else if reload {
                    ui.invoke_reload();
                }
            });
        };
        let run = |company: &Company, user_id: &str, key: &str, codes: Option<&vat::Codes>| -> Result<String, String> {
            let client = mydata::Client::new(user_id, key, company.prod);
            let mut pages = 0;
            let get = |endpoint, params: &[(&str, String)]| {
                pages += 1;
                tell(format!("{}: λήψη από το myDATA (σελίδα {pages})…", company.name), false, false, false);
                client.get(endpoint, params)
            };
            let mut conn = db::open(&path)?;
            let done = retrieve::run(&mut conn, company, job, today, get)?;

            let missing = db::nameless(&conn, company)?;
            if !missing.is_empty() {
                tell(format!("Αναζήτηση {} επωνυμιών στο VIES{}…", missing.len(), if codes.is_some() { " και στο Μητρώο ΑΑΔΕ" } else { "" }), false, true, false);
                let (found, problem) = vat::names(&missing, codes);
                db::save_names(&mut conn, &found)?;
                if let Some(problem) = problem {
                    return Ok(format!("{}: {} {problem}", company.name, summary(job, &done)));
                }
            }
            Ok(format!("{}: {}", company.name, summary(job, &done)))
        };
        let mut messages = vec![];
        for (company, user_id, key, codes) in &jobs {
            match run(company, user_id, key, codes.as_ref()) {
                Ok(message) => messages.push(message),
                Err(e) if jobs.len() == 1 => failures.push(e),
                Err(e) => failures.push(format!("{}: {e}", company.name)),
            }
        }
        // Πρώτα οι αποτυχίες: η γραμμή κατάστασης κόβει ό,τι δεν χωρά.
        let failed = !failures.is_empty();
        failures.append(&mut messages);
        tell(failures.join(" "), failed, true, true);
    });
    Ok(())
}

fn summary(job: Job, done: &db::Stored) -> String {
    let (income, expense) = (done.income, done.expense);
    let mut text = match job {
        Job::New if income + expense == 0 => "δεν υπάρχουν νέα παραστατικά.".to_string(),
        Job::New => format!("{income} νέα έσοδα και {expense} νέα έξοδα."),
        Job::First(from) if income + expense == 0 => format!("κανένα παραστατικό από {} ως σήμερα.", from.format("%d/%m/%Y")),
        Job::First(from) => format!("{income} έσοδα και {expense} έξοδα από {} ως σήμερα. Από εδώ και πέρα έρχονται μόνο τα νέα.", from.format("%d/%m/%Y")),
        Job::Period(from, to) => format!("{income} έσοδα και {expense} έξοδα για {} – {}.", from.format("%d/%m/%Y"), to.format("%d/%m/%Y")),
    };
    if done.late > 0 {
        text += &format!(" Εκπρόθεσμα αχαρακτήριστα: {}.", done.late);
    }
    if done.portal_failed {
        text += " Οι χαρακτηρισμοί της πύλης δεν ήρθαν· ξαναπάρε τους με «Παλαιότερη περίοδος».";
    }
    text
}

/// Νέο κύριο παράθυρο. `like`: ξεκινά με την εταιρεία και την οθόνη ενός ανοιχτού.
/// Πλάτη και επιλογή στηλών, ύψος προεπισκόπησης, και η τελευταία βάση, στον φάκελο της εφαρμογής: η ίδια η βάση είναι κοινή με το mydata-classifier.
fn layout() -> serde_json::Value {
    let text = std::fs::read_to_string(db::data_dir().join(LAYOUT)).unwrap_or_default();
    serde_json::from_str(&text).ok().filter(serde_json::Value::is_object).unwrap_or_else(|| serde_json::json!({}))
}

/// Τα αποθηκευμένα πλάτη, αν στέκουν. Η στήλη 1 (τύπος) και η 3 (επωνυμία) έχουν 0 όσο είναι αυτόματες.
fn saved_columns(layout: &serde_json::Value, count: usize) -> Option<Vec<f32>> {
    let widths: Vec<f32> = layout["columns"].as_array()?.iter().map(|v| v.as_f64().map(|v| v as f32)).collect::<Option<_>>()?;
    let fine = |(i, w): (usize, &f32)| (40.0..=3000.0).contains(w) || (*w == 0.0 && (i == 1 || i == 3));
    (widths.len() == count && widths.iter().enumerate().all(fine)).then_some(widths)
}

const LAYOUT: &str = "desktop-layout.json";

/// Τα αποθηκευμένα πάνω στα αρχικά: στήλες που προστέθηκαν μετά την αποθήκευση μένουν όπως είναι.
fn over<T: Clone + 'static>(now: ModelRc<T>, kept: Option<Vec<T>>) -> ModelRc<T> {
    let Some(mut all) = kept.filter(|k| k.len() <= now.row_count()) else { return now };
    all.extend(now.iter().skip(all.len()));
    model(all)
}

fn keep_layout(col: Col) {
    let saved = layout();
    let count = saved["columns"].as_array().map_or(0, Vec::len);
    col.set_w(over(col.get_w(), saved_columns(&saved, count)));
    let shown = |key: &str| saved[key].as_array().and_then(|a| a.iter().map(|v| v.as_bool()).collect());
    col.set_shown(over(col.get_shown(), shown("shown")));
    col.set_party_shown(over(col.get_party_shown(), shown("party-shown")));
    if let Some(h) = saved["preview"].as_f64().filter(|h| (120.0..=3000.0).contains(h)) {
        col.set_preview(h as f32);
    }
    col.on_columns_set(|w| write_layout("columns", w.iter().collect::<Vec<f32>>().into()));
    col.on_party_shown_set(|s| write_layout("party-shown", s.iter().collect::<Vec<bool>>().into()));
    col.on_shown_set(|s| write_layout("shown", s.iter().collect::<Vec<bool>>().into()));
    col.on_preview_set(|h| write_layout("preview", h.into()));
}

/// Το διάστημα των βιβλίων που άφησε ο χρήστης· αλλιώς από την αρχή του έτους έως σήμερα.
fn saved_dates(saved: &serde_json::Value, today: NaiveDate) -> (NaiveDate, NaiveDate) {
    let date = |key: &str| saved[key].as_str().and_then(|s| s.parse().ok());
    let start = today.with_ordinal(1).expect("1η Ιανουαρίου");
    let (from, to) = (date("from").unwrap_or(start), date("to").unwrap_or(today));
    if from <= to { (from, to) } else { (start, today) }
}

/// Αν δεν γραφτεί, απλώς δεν θα το θυμάται: δεν αξίζει μήνυμα σε κάθε σύρσιμο.
fn write_layout(key: &str, value: serde_json::Value) {
    let mut all = layout();
    all[key] = value;
    let _ = std::fs::create_dir_all(db::data_dir());
    let _ = std::fs::write(db::data_dir().join(LAYOUT), all.to_string());
}

/// Η βάση της εκκίνησης: το όρισμα (mydata-desktop.exe <βάση.my>), αλλιώς η τελευταία που άνοιξε, αλλιώς η προεπιλεγμένη.
/// Με MYDATA_DATA_DIR πάντα εκείνου του φακέλου.
fn startup_database() -> PathBuf {
    let last = || layout()["database"].as_str().filter(|_| std::env::var_os("MYDATA_DATA_DIR").is_none()).map(PathBuf::from).map(renamed);
    std::env::args_os().nth(1).map(PathBuf::from).or_else(last).unwrap_or_else(db::default_path)
}

/// Βάση που από .db έγινε .my (από την εφαρμογή ή από τον χρήστη) βρίσκεται με το νέο της όνομα.
fn renamed(path: PathBuf) -> PathBuf {
    let new = path.with_extension(db::EXTENSION);
    if !path.exists() && new.is_file() { new } else { path }
}

/// Διπλό κλικ σε .my ανοίγει την εφαρμογή. Δεν υπάρχει πρόγραμμα εγκατάστασης, άρα δηλώνεται μόνη της, για τον χρήστη μόνο
/// (HKCU), την πρώτη φορά και όποτε αλλάξει θέση το .exe: αν μετά διαλέξεις άλλο πρόγραμμα για τα .my, δεν το ξαναπαίρνει.
#[cfg(windows)]
fn register_extension() {
    use windows_sys::Win32::{System::Registry, UI::Shell};
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.to_string_lossy();
    if layout()["registered"] == *exe {
        return;
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let set = |key: &str, value: &str| {
        let (key, value) = (wide(&format!("Software\\Classes\\{key}")), wide(value));
        // SAFETY: και τα δύο κείμενα τελειώνουν σε 0 και ζουν ως το τέλος της κλήσης· το μέγεθος είναι σε byte.
        unsafe {
            Registry::RegSetKeyValueW(Registry::HKEY_CURRENT_USER, key.as_ptr(), std::ptr::null(), Registry::REG_SZ, value.as_ptr().cast(), (value.len() * 2) as u32) == 0
        }
    };
    let done = set("myDATADesktop.Database", "Βάση myDATA")
        && set("myDATADesktop.Database\\DefaultIcon", &format!("\"{exe}\",0"))
        && set("myDATADesktop.Database\\shell\\open\\command", &format!("\"{exe}\" \"%1\""))
        && set(&format!(".{}", db::EXTENSION), "myDATADesktop.Database");
    if done {
        // SAFETY: το SHCNE_ASSOCCHANGED δεν παίρνει ορίσματα.
        unsafe { Shell::SHChangeNotify(Shell::SHCNE_ASSOCCHANGED as i32, Shell::SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
        write_layout("registered", exe.as_ref().into());
    }
}

fn remember_database(conn: &Connection) {
    write_layout("database", db::path(conn).to_string_lossy().as_ref().into());
}

/// Μεγέθυνση πάνω από την κλίμακα του συστήματος. Η πρώτη επιλογή, 0, είναι η αυτόματη.
const ZOOMS: [f32; 7] = [0.0, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

fn saved_zoom() -> f32 {
    layout()["zoom"].as_f64().map(|v| v as f32).filter(|v| ZOOMS.contains(v)).unwrap_or(0.0)
}

/// `screen`: η οθόνη σε λογικά pixel. Αυτόματα: όσο μεγαλύτερη είναι από 1920×1080, ώστε τα γράμματα να πιάνουν το ίδιο
/// μέρος της. Ποτέ τόσο που το μικρότερο κύριο παράθυρο (800×480 και η μπάρα του) να μη χωρά.
fn zoom(chosen: f32, screen: (f32, f32)) -> f32 {
    let automatic = ((screen.0 / 1920.0).min(screen.1 / 1080.0) * 10.0).round() / 10.0;
    let most = (screen.0 / 800.0).min(screen.1 / 560.0).clamp(1.0, 2.0);
    if chosen > 0.0 { chosen } else { automatic }.clamp(1.0, most)
}

/// Το ύψος της δικής μας γραμμής τίτλου, όπως στο frame.slint.
const BAR: f32 = 40.0;

/// Γραμμή τίτλου: 0 του λειτουργικού, 1 της εφαρμογής.
fn saved_frame(layout: &serde_json::Value) -> i32 {
    i32::from(layout["frame"] == "custom")
}

/// Η γραμμή τίτλου του παραθύρου, πριν εμφανιστεί.
fn dress<W: ComponentHandle + 'static>(w: &W)
where
    for<'a> Frame<'a>: slint::Global<'a, W>,
{
    use slint::winit_030::{WinitWindowAccessor, winit::dpi::LogicalPosition};
    let frame = w.global::<Frame>();
    frame.set_style(saved_frame(&layout()));
    let weak = w.as_weak();
    // Όπως το κουμπί του συστήματος: περνά από το on_close_requested.
    frame.on_close(move || drop(weak.unwrap().window().dispatch_event_with_result(slint::platform::WindowEvent::CloseRequested)));
    // Το root.minimized = true του Slint δεν φτάνει στα Windows: το σβήνει ο συγχρονισμός με το παράθυρο πριν εφαρμοστεί.
    let weak = w.as_weak();
    frame.on_minimize(move || weak.unwrap().window().set_minimized(true));
    let weak = w.as_weak();
    frame.on_menu(move |x, y| {
        let w = weak.unwrap();
        let at = LogicalPosition::new(x, y).to_physical::<i32>(w.window().scale_factor().into());
        w.window().with_winit_window(|native| native.show_window_menu(at));
    });
}

/// Το μικρότερο μέγεθος κάθε παραθύρου: τα min-width και min-height του .slint, χωρίς τη δική μας γραμμή τίτλου.
trait Least: ComponentHandle {
    const LEAST: (f32, f32);
    /// Αν δεν χωρά στην οθόνη, μεγιστοποιείται.
    const MAXIMIZE: bool = false;
}
impl Least for AppWindow {
    const LEAST: (f32, f32) = (800.0, 480.0);
    const MAXIMIZE: bool = true;
}
impl Least for DocWindow {
    const LEAST: (f32, f32) = (640.0, 400.0);
}
impl Least for ListWindow {
    const LEAST: (f32, f32) = (720.0, 320.0);
}
impl Least for PartyWindow {
    const LEAST: (f32, f32) = (760.0, 460.0);
}
impl Least for MarkWindow {
    const LEAST: (f32, f32) = (700.0, 460.0);
}
impl Least for LoginWindow {
    const LEAST: (f32, f32) = (420.0, 470.0);
}
impl Least for FetchWindow {
    const LEAST: (f32, f32) = (680.0, 520.0);
}

/// Παράθυρο σε pixel της επιφάνειας εργασίας.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Rect {
    fn middle(self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }

    fn holds(self, (x, y): (i32, i32)) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }
}

#[derive(Clone, Copy)]
enum Place {
    /// Όπου είναι, ή όπου το έβαλε το σύστημα.
    Here,
    /// Εκεί που το άφησε ο χρήστης, αν υπάρχει ακόμα εκείνη η οθόνη.
    Saved,
    /// Στο κέντρο του κύριου παραθύρου, ή της οθόνης.
    Over(Option<Rect>),
}

fn screen(m: &slint::winit_030::winit::monitor::MonitorHandle) -> Rect {
    Rect { x: m.position().x, y: m.position().y, w: m.size().width as i32, h: m.size().height as i32 }
}

/// Θέση και εσωτερικό μέγεθος του κύριου παραθύρου όταν έκλεισε, και αν ήταν μεγιστοποιημένο.
fn saved_place(layout: &serde_json::Value) -> Option<(Rect, bool)> {
    let saved = &layout["window"];
    let get = |key: &str| saved[key].as_i64().and_then(|v| i32::try_from(v).ok()).filter(|v| v.abs() < 100_000);
    let place = Rect { x: get("x")?, y: get("y")?, w: get("w")?, h: get("h")? };
    (place.w >= 200 && place.h >= 200).then_some((place, saved["maximized"].as_bool().unwrap_or(false)))
}

fn keep_place(ui: &AppWindow) {
    use slint::winit_030::WinitWindowAccessor;
    let now = ui.window().with_winit_window(|native| {
        let (at, size) = (native.outer_position().ok()?, native.inner_size());
        let mut place = Rect { x: at.x, y: at.y, w: size.width as i32, h: size.height as i32 };
        if native.is_minimized() == Some(true) {
            return None;
        }
        if native.is_maximized() {
            // Μένει το μέγεθος που θα έχει όταν πάψει να είναι μεγιστοποιημένο, στην οθόνη όπου είναι τώρα.
            let screen = screen(&native.current_monitor()?);
            place = match saved_place(&layout()) {
                Some((old, _)) if screen.holds(old.middle()) => old,
                _ => Rect { x: screen.x + screen.w / 8, y: screen.y + screen.h / 8, w: screen.w * 3 / 4, h: screen.h * 3 / 4 },
            };
        }
        Some((place, native.is_maximized()))
    });
    if let Some((p, maximized)) = now.flatten() {
        write_layout("window", serde_json::json!({"x": p.x, "y": p.y, "w": p.w, "h": p.h, "maximized": maximized}));
    }
}

/// Το κύριο παράθυρο όπου δουλεύει ο χρήστης, για να ανοίξουν τα άλλα στο κέντρο του.
fn anchor(state: &State) -> Option<Rect> {
    use slint::winit_030::WinitWindowAccessor;
    let place = |w: &AppWindow| {
        w.window().with_winit_window(|native| {
            let (at, size) = (native.outer_position().ok()?, native.outer_size());
            let shown = w.window().is_visible() && native.is_minimized() != Some(true);
            shown.then_some((native.has_focus(), Rect { x: at.x, y: at.y, w: size.width as i32, h: size.height as i32 }))
        })?
    };
    let all: Vec<_> = state.windows.iter().filter_map(place).collect();
    all.iter().find(|(focused, _)| *focused).or(all.first()).map(|(_, rect)| *rect)
}

/// Μέγεθος γραμμάτων και, αν το παράθυρο δεν είναι μεγιστοποιημένο, μέγεθος και θέση ώστε να χωρά ολόκληρο στην οθόνη
/// (π.χ. 1360×768, ή κλίμακα 125%).
fn fit<W: Least + 'static>(w: &W, place: Place)
where
    for<'a> Frame<'a>: slint::Global<'a, W>,
{
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
    // Αλλαγή κλίμακας του συστήματος ή άλλη οθόνη: το Slint ξεχνά τη μεγέθυνση. Το μέγεθος το ορίζει το σύστημα.
    // ponytail: οθόνη με ίδια κλίμακα και άλλη ανάλυση δεν ειδοποιεί· εκεί η μεγέθυνση αλλάζει στο επόμενο άνοιγμα.
    let weak = w.as_weak();
    w.window().on_winit_window_event(move |_, event| {
        if let (WindowEvent::Focused(on), Some(w)) = (event, weak.upgrade()) {
            w.global::<Frame>().set_active(*on);
        }
        if matches!(event, WindowEvent::ScaleFactorChanged { .. }) {
            let weak = weak.clone();
            let _ = slint::spawn_local(async move {
                let Some(w) = weak.upgrade() else { return };
                if let Ok(native) = w.window().winit_window().await {
                    rescale(w.window(), &native, W::LEAST);
                }
            });
        }
        EventResult::Propagate
    });
    let weak = w.as_weak();
    let _ = slint::spawn_local(async move {
        let Some(w) = weak.upgrade() else { return };
        let Ok(native) = w.window().winit_window().await else { return };
        let ratio = rescale(w.window(), &native, W::LEAST);
        if native.is_maximized() {
            return;
        }
        let Some(monitor) = native.current_monitor().or_else(|| native.primary_monitor()) else { return };
        let monitor = match place {
            Place::Over(Some(over)) => native.available_monitors().find(|m| screen(m).holds(over.middle())).unwrap_or(monitor),
            _ => monitor,
        };
        // ponytail: το winit δεν δίνει τον ελεύθερο χώρο· 48px είναι η γραμμή εργασιών των Windows, κάτω.
        let bar = (48.0 * native.scale_factor()) as u32;
        let (room, outer, inner) = (monitor.size(), native.outer_size(), native.inner_size());
        let frame = (outer.width - inner.width, outer.height - inner.height);
        if let (Place::Saved, Ok(at)) = (place, native.outer_position()) {
            let now = Rect { x: at.x, y: at.y, w: outer.width as i32, h: outer.height as i32 };
            // Λίγο μεγαλύτερο επιτρέπεται: στα Windows το πλαίσιο έχει αόρατο περιθώριο.
            if screen(&monitor).holds(now.middle()) && now.w <= room.width as i32 + 32 && now.h <= room.height as i32 + 32 {
                return;
            }
        }
        let wanted = ((inner.width as f32 * ratio).round() as u32 + frame.0, (inner.height as f32 * ratio).round() as u32 + frame.1);
        let (width, height) = fitted(wanted, (room.width, room.height.saturating_sub(bar)));
        if W::MAXIMIZE && (width, height) != wanted {
            return w.window().set_maximized(true);
        }
        if (width, height) != (outer.width, outer.height) {
            w.window().set_size(slint::PhysicalSize::new(width.saturating_sub(frame.0), height.saturating_sub(frame.1)));
        }
        // Να μη βγαίνει έξω δεξιά ή κάτω από εκεί που το έβαλε το σύστημα. Στο Wayland η θέση δεν είναι γνωστή.
        if let Ok(at) = native.outer_position() {
            let (left, top) = (monitor.position().x, monitor.position().y);
            let last = (left + (room.width - width) as i32, top + room.height.saturating_sub(bar + height) as i32);
            let (x, y) = match place {
                Place::Over(Some(over)) => (over.middle().0 - width as i32 / 2, over.middle().1 - height as i32 / 2),
                Place::Over(None) => ((left + last.0) / 2, (top + last.1) / 2),
                _ => (at.x, at.y),
            };
            let (x, y) = (x.min(last.0).max(left), y.min(last.1).max(top));
            if (x, y) != (at.x, at.y) {
                w.window().set_position(slint::PhysicalPosition::new(x, y));
            }
        }
    });
}

/// Η μεγέθυνση στο παράθυρο, χωρίς να αλλάξει το μέγεθός του. Δίνει πόσες φορές μεγάλωσαν τα περιεχόμενα.
fn rescale(window: &slint::Window, native: &slint::winit_030::winit::window::Window, least: (f32, f32)) -> f32 {
    use slint::platform::WindowEvent;
    let Some(monitor) = native.current_monitor().or_else(|| native.primary_monitor()) else { return 1.0 };
    if std::env::var_os("SLINT_SCALE_FACTOR").is_some() {
        return 1.0; // την όρισε ρητά ο χρήστης
    }
    let (system, before, size) = (native.scale_factor() as f32, window.scale_factor(), native.inner_size());
    let screen = (monitor.size().width as f32 / system, monitor.size().height as f32 / system);
    let scale_factor = system * zoom(saved_zoom(), screen);
    let bar = BAR * saved_frame(&layout()) as f32;
    // Το Slint ξαναϋπολογίζει το ελάχιστο μόνο όταν αλλάξει η διάταξη: με την παλιά κλίμακα θα κοβόταν το περιεχόμενο.
    native.set_min_inner_size(Some(slint::winit_030::winit::dpi::PhysicalSize::new(least.0 * scale_factor, (least.1 + bar) * scale_factor)));
    if (scale_factor - before).abs() < 0.001 {
        return 1.0;
    }
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
    if size.width > 0 && size.height > 0 {
        window.dispatch_event(WindowEvent::Resized { size: slint::PhysicalSize::new(size.width, size.height).to_logical(scale_factor) });
    }
    window.request_redraw();
    scale_factor / before
}

fn fitted(size: (u32, u32), room: (u32, u32)) -> (u32, u32) {
    (size.0.min(room.0), size.1.min(room.1))
}

fn open_window(state: &Shared, like: Option<&AppWindow>) -> Result<AppWindow, slint::PlatformError> {
    let ui = AppWindow::new()?;
    dress(&ui);
    ui.set_compact(layout()["compact"].as_bool().unwrap_or(false));
    ui.on_compact_set(|on| write_layout("compact", on.into()));
    keep_layout(ui.global());
    wire_calendar(ui.global());
    let view = Rc::new(RefCell::new(View::default()));
    let today = Local::now().date_naive();
    let (from, to) = saved_dates(&layout(), today);
    ui.set_from(from.format("%d/%m/%Y").to_string().into());
    ui.set_to(to.format("%d/%m/%Y").to_string().into());
    draw_f2(&ui);
    if let Some(like) = like {
        ui.set_from(like.get_from());
        ui.set_to(like.get_to());
        ui.set_page(like.get_page());
        ui.set_busy(like.get_busy());
        let st = state.borrow();
        fill_companies(&ui, &st, st.company(like).map_or(0, |c| c.id));
    }

    let weak = ui.as_weak();
    ui.on_date_edited(move |to| {
        let ui = weak.unwrap();
        // Μισογραμμένη ημερομηνία δεν αποθηκεύεται. «Έως» σήμερα: θα ακολουθεί το σήμερα.
        if let Some(date) = parse_date(&if to { ui.get_to() } else { ui.get_from() }) {
            let today = to && date == Local::now().date_naive();
            write_layout(if to { "to" } else { "from" }, if today { serde_json::Value::Null } else { date.to_string().into() });
        }
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_reload(move || {
        let ui = weak.unwrap();
        if ui.get_no_database() {
            return;
        }
        if let Err(e) = reload(&ui, &st.borrow(), &mut v.borrow_mut()) {
            say(&ui, &e, true);
        }
    });

    let weak = ui.as_weak();
    ui.on_company_changed(move || {
        let ui = weak.unwrap();
        if !ui.get_busy() {
            say(&ui, "", false);
        }
        ui.invoke_reload();
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_finished(move || {
        {
            let st = st.borrow();
            st.windows.iter().for_each(|w| w.set_busy(false));
            if let Some((company, w)) = &st.fetching {
                w.set_busy(false);
                if let Err(e) = fill_fetch(w, &st.conn, *company) {
                    w.set_status(e.into());
                }
            }
        }
        reload_all(&st);
        let _ = weak.upgrade().map(|ui| ui.window().request_redraw());
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_new_window(move || {
        let ui = weak.unwrap();
        st.borrow_mut().forget_closed();
        if let Err(e) = open_window(&st, Some(&ui)) {
            say(&ui, &e.to_string(), true);
        }
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_select(move |i| {
        let (ui, st, v) = (weak.unwrap(), st.borrow(), v.borrow());
        let Some(row) = v.shown.get(i as usize) else { return };
        let own = st.companies.iter().find(|c| c.id == v.company).map(|c| c.vat.as_str()).unwrap_or_default();
        let paper = db::document(&st.conn, v.company, &row.mark).and_then(|d| {
            if d.xml.is_empty() { Err(format!("MARK {} · {NO_XML}", row.mark)) } else { document::paper(&d.xml, &d.cls_json, own, |vat| db::party_name(&st.conn, vat)) }
        });
        let paper = paper.and_then(|mut p| {
            if let Some(code) = ledger::chosen(&st.conn, v.company, &row.mark)? {
                document::choose_method(&mut p, &code);
            }
            Ok(p)
        });
        ui.set_paper_problem(paper.as_ref().err().cloned().unwrap_or_default().into());
        ui.set_paper(paper.unwrap_or_default());
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_open_document(move |i| {
        let (ui, v) = (weak.unwrap(), v.borrow());
        let Some(row) = v.shown.get(i as usize) else { return };
        if let Err(e) = open_document(&st, v.company, &row.mark) {
            say(&ui, &e, true);
        }
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_open_party(move |vat| {
        if let Err(e) = open_party(&st, v.borrow().company, &vat) {
            say(&weak.unwrap(), &e, true);
        }
    });

    // Από τη λίστα: στην καρτέλα του, με τη φόρμα ανοιχτή.
    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_rename_party(move |vat| {
        let company = v.borrow().company;
        if let Err(e) = open_party(&st, company, &vat) {
            return say(&weak.unwrap(), &e, true);
        }
        let st = st.borrow();
        st.parties.iter().filter(|((id, v), _)| *id == company && vat == *v).for_each(|(_, w)| w.invoke_rename());
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_open_mark(move |mark| {
        if let Err(e) = open_mark(&st, v.borrow().company, &mark) {
            say(&weak.unwrap(), &e, true);
        }
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_lookup(move || {
        let ui = weak.unwrap();
        if let Err(e) = lookup(&ui, &mut st.borrow_mut()) {
            say(&ui, &e, true);
        }
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_settle_party(move |row| {
        if let Err(e) = settle(&st, v.borrow().company, &row) {
            say(&weak.unwrap(), &e, true);
        }
    });

    let (weak, v) = (ui.as_weak(), view.clone());
    ui.on_pick_party(move |i, toggle, range| {
        let (ui, v) = (weak.unwrap(), &mut *v.borrow_mut());
        let marks: Vec<bool> = ui.get_party_rows().iter().map(|r| r.marked).collect();
        let Some(at) = usize::try_from(i).ok().filter(|i| *i < marks.len()) else { return };
        let marks = picked(marks, v.anchor, at, toggle, range);
        if !range {
            v.anchor = at;
        }
        // Το Ctrl μπορεί να αφαίρεσε την ίδια τη γραμμή.
        let current = if marks[at] { Some(at) } else { marks.iter().position(|m| *m) };
        ui.set_party_selected(current.map_or(-1, |i| i as i32));
        mark_parties(&ui, &marks);
    });

    let weak = ui.as_weak();
    ui.on_pick_all_parties(move || {
        let ui = weak.unwrap();
        let count = ui.get_party_rows().row_count();
        if count > 0 {
            ui.set_party_selected(ui.get_party_selected().max(0));
            mark_parties(&ui, &vec![true; count]);
        }
    });

    ui.set_payment_methods(model(payment_means().iter().map(|m| m.1.into()).collect()));
    let (weak, v) = (ui.as_weak(), view.clone());
    ui.on_open_closing(move || {
        let ui = weak.unwrap();
        show_closing(&ui, &mut v.borrow_mut());
        ui.set_closing_date(Local::now().format("%d/%m/%Y").to_string().into());
        ui.set_closing_method(0);
        ui.set_form_error("".into());
        ui.set_dialog(CLOSING);
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_close_parties(move || {
        let ui = weak.unwrap();
        match close_parties(&ui, &st, &v) {
            Ok(count) => {
                ui.set_dialog(0);
                reload_all(&st);
                let text = if count == 1 { "Καταχωρίστηκε 1 κίνηση.".into() } else { format!("Καταχωρίστηκαν {count} κινήσεις.") };
                say(&ui, &text, false);
            }
            Err(e) => ui.set_form_error(e.into()),
        }
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_open_agreement(move |income, row, col| {
        let ui = weak.unwrap();
        if let Err(e) = open_agreement(&ui, &st, &v.borrow(), income, row, col) {
            say(&ui, &e, true);
        }
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_open_account(move |account| {
        let ui = weak.unwrap();
        if let Err(e) = open_account(&ui, &st, &v.borrow(), account) {
            say(&ui, &e, true);
        }
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_save_e3(move || {
        let ui = weak.unwrap();
        if let Err(e) = save_e3(&ui, &st.borrow(), &v.borrow()) {
            say(&ui, &e, true);
        }
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view.clone());
    ui.on_save_f2(move || {
        let ui = weak.unwrap();
        if let Err(e) = save_f2(&ui, &st.borrow(), &v.borrow()) {
            say(&ui, &e, true);
        }
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_save_parties(move || {
        let ui = weak.unwrap();
        if let Err(e) = save_parties(&ui, &st.borrow()) {
            say(&ui, &e, true);
        }
    });

    let (weak, st, v) = (ui.as_weak(), state.clone(), view);
    ui.on_open_period(move |period, income| {
        let ui = weak.unwrap();
        if let Err(e) = open_period(&ui, &st, &v.borrow(), period, income) {
            say(&ui, &e, true);
        }
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_fetch(move || {
        let (ui, shared) = (weak.unwrap(), &st);
        let mut st = st.borrow_mut();
        if let Some(company) = st.company(&ui).cloned()
            && let Err(e) = open_fetch(&ui, shared, &mut st, &company)
        {
            say(&ui, &e, true);
        }
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_open_dialog(move |mode| {
        let (ui, st) = (weak.unwrap(), st.borrow());
        if mode == PASSWORD {
            match db::auth_record(&st.conn) {
                Ok(Some(rec)) => {
                    ui.set_login_user(rec.user.into());
                    ui.set_login_password("".into());
                    ui.set_new_password("".into());
                    ui.set_new_password_again("".into());
                    ui.set_form_error("".into());
                    ui.set_dialog(PASSWORD);
                }
                Ok(None) => say(&ui, "Η βάση δεν έχει χρήστη.", true),
                Err(e) => say(&ui, &e, true),
            }
            return;
        }
        if mode == REGISTRY {
            let Some(c) = st.company(&ui) else { return };
            let user = st.vault.as_ref().map_or(Ok(String::new()), |v| v.dec(&c.registry.0));
            ui.set_form_error(user.as_ref().err().cloned().unwrap_or_default().into());
            ui.set_registry_user(user.unwrap_or_default().into());
            ui.set_registry_password("".into());
            ui.set_dialog(REGISTRY);
            return;
        }
        let current = st.company(&ui).filter(|_| mode == EDIT || mode == DELETE).cloned();
        let c = current.unwrap_or(Company { prod: true, ..Default::default() });
        let user_id = st.vault.as_ref().map(|v| v.dec(&c.user_id)).unwrap_or(Ok(String::new()));
        ui.set_form_error(user_id.as_ref().err().cloned().unwrap_or_default().into());
        ui.set_form(CompanyForm {
            name: c.name.into(),
            vat: c.vat.into(),
            user_id: user_id.unwrap_or_default().into(),
            key: "".into(),
            prod: c.prod,
            quarterly: c.quarterly,
        });
        ui.set_delete_confirm("".into());
        ui.set_dialog(mode);
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_save_registry(move || {
        let ui = weak.unwrap();
        let saved = (|| {
            let mut st = st.borrow_mut();
            let c = st.company(&ui).cloned().ok_or("Η εταιρεία δεν υπάρχει πια στη βάση.")?;
            let codes = registry_form(st.vault.as_ref().ok_or("Η βάση είναι κλειδωμένη.")?, &c, &ui.get_registry_user(), &ui.get_registry_password())?;
            db::save_registry(&st.conn, c.id, &codes)?;
            reload_companies(&mut st)
        })();
        match saved {
            Ok(()) => {
                ui.set_registry_password("".into());
                ui.set_dialog(0);
                reload_all(&st);
            }
            Err(e) => ui.set_form_error(e.into()),
        }
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_change_password(move || {
        let ui = weak.unwrap();
        let (old, new, again) = (ui.get_login_password(), ui.get_new_password(), ui.get_new_password_again());
        match change_password(&mut st.borrow_mut(), &old, ui.get_login_user().trim(), &new, &again) {
            Ok(problem) => {
                ui.set_login_password("".into());
                ui.set_new_password("".into());
                ui.set_new_password_again("".into());
                ui.set_dialog(0);
                let done = "Ο κωδικός άλλαξε. Ισχύει και στο mydata-classifier.";
                say(&ui, &problem.as_ref().map_or(done.into(), |e| format!("{done} {e}")), problem.is_some());
            }
            Err(e) => ui.set_form_error(e.into()),
        }
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_forget_password(move || {
        let ui = weak.unwrap();
        let mut st = st.borrow_mut();
        match db::auth_record(&st.conn).and_then(|rec| rec.map_or(Ok(()), |rec| auth::forget(&rec))) {
            Ok(()) => {
                st.remembered = false;
                st.windows.iter().for_each(|w| w.set_remembered(false));
                say(&ui, "Ο κωδικός δεν είναι πια αποθηκευμένος. Θα ζητηθεί στο επόμενο άνοιγμα της εφαρμογής.", false);
            }
            Err(e) => say(&ui, &e, true),
        }
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_save_company(move || {
        let ui = weak.unwrap();
        let saved = (|| {
            let mut st = st.borrow_mut();
            let id = if ui.get_dialog() == EDIT { st.company(&ui).map_or(0, |c| c.id) } else { 0 };
            let id = save_company(&st, id, &ui.get_form())?;
            reload_companies(&mut st)?;
            fill_companies(&ui, &st, id);
            Ok::<_, String>(())
        })();
        match saved {
            Ok(()) => {
                ui.set_form(CompanyForm::default()); // το κλειδί δεν μένει στην οθόνη
                ui.set_dialog(0);
                reload_all(&st);
            }
            Err(e) => ui.set_form_error(e.into()),
        }
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_delete_company(move || {
        let ui = weak.unwrap();
        let deleted = (|| {
            let mut st = st.borrow_mut();
            let form = ui.get_form();
            // Ίδιο όνομα με τη φόρμα: άλλο παράθυρο μπορεί να άλλαξε τη λίστα όσο ήταν ανοιχτή.
            let c = st.company(&ui).filter(|c| c.name == form.name.as_str()).cloned().ok_or("Η εταιρεία δεν υπάρχει πια στη βάση.")?;
            let expected = if c.vat.trim().is_empty() { &c.name } else { &c.vat };
            if ui.get_delete_confirm().trim() != expected.trim() {
                return Err("Δεν ταιριάζει. Η εταιρεία δεν διαγράφηκε.".to_string());
            }
            // Και εδώ: άλλο παράθυρο μπορεί να διέγραψε τις υπόλοιπες όσο ήταν ανοιχτή η φόρμα.
            if st.companies.len() < 2 {
                return Err("Η μοναδική εταιρεία της βάσης δεν διαγράφεται.".to_string());
            }
            db::delete_company(&st.conn, c.id)?;
            let scrubbed = db::scrub(&st.conn);
            st.documents.iter().filter(|((id, _), _)| *id == c.id).for_each(|(_, w)| drop(w.hide()));
            st.parties.iter().filter(|((id, _), _)| *id == c.id).for_each(|(_, w)| drop(w.hide()));
            st.marks.iter().filter(|((id, _), _)| *id == c.id).for_each(|(_, w)| drop(w.hide()));
            st.lists.iter().for_each(|w| drop(w.hide())); // δεν ξέρουν εταιρεία
            if let Some((_, w)) = st.fetching.take_if(|(id, _)| *id == c.id) {
                let _ = w.hide();
            }
            reload_companies(&mut st)?;
            Ok((c.name, scrubbed))
        })();
        match deleted {
            Ok((name, scrubbed)) => {
                ui.set_dialog(0);
                reload_all(&st);
                match scrubbed {
                    Ok(()) => say(&ui, &format!("Η εταιρεία «{name}» και τα δεδομένα της διαγράφηκαν οριστικά."), false),
                    Err(e) => say(&ui, &format!("Η εταιρεία «{name}» διαγράφηκε, αλλά ίχνη της μένουν στο αρχείο ({e}). Πάτησε «Συμπίεση βάσης»."), true),
                }
            }
            Err(e) => ui.set_form_error(e.into()),
        }
    });

    // Το παράθυρο επιλογής αρχείου σε δικό του νήμα: δεν παγώνει την εφαρμογή.
    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_choose_database(move |new| {
        let (weak, current) = (weak.clone(), db::path(&st.borrow().conn));
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_title(if new { "Νέα βάση" } else { "Άνοιγμα βάσης" }).add_filter("Βάση myDATA", if new { &[db::EXTENSION][..] } else { &[db::EXTENSION, "db"] });
            if let Some(dir) = current.parent().filter(|d| d.is_dir()) {
                dialog = dialog.set_directory(dir);
            }
            let picked = if new { dialog.set_file_name(format!("mydata.{}", db::EXTENSION)).save_file() } else { dialog.pick_file() };
            if let Some(path) = picked {
                let _ = weak.upgrade_in_event_loop(move |ui| ui.invoke_open_database(path.to_string_lossy().as_ref().into(), new));
            }
        });
    });

    let weak = ui.as_weak();
    ui.on_open_default(move || weak.unwrap().invoke_open_database(db::default_path().to_string_lossy().as_ref().into(), false));

    ui.set_zooms(model(ZOOMS.iter().map(|z| if *z == 0.0 { "Αυτόματο".into() } else { format!("{:.0}%", z * 100.0).into() }).collect()));
    ui.set_zoom(ZOOMS.iter().position(|z| *z == saved_zoom()).unwrap_or(0) as i32);
    let st = state.clone();
    ui.on_zoomed(move |i| {
        write_layout("zoom", ZOOMS.get(i.max(0) as usize).copied().unwrap_or(0.0).into());
        let st = st.borrow();
        st.windows.iter().for_each(|w| {
            w.set_zoom(i);
            fit(w, Place::Here);
        });
        st.lists.iter().for_each(|w| fit(w, Place::Here));
        st.documents.iter().for_each(|(_, w)| fit(w, Place::Here));
        st.parties.iter().for_each(|(_, w)| fit(w, Place::Here));
        st.marks.iter().for_each(|(_, w)| fit(w, Place::Here));
        st.fetching.iter().for_each(|(_, w)| fit(w, Place::Here));
    });

    let st = state.clone();
    ui.global::<Frame>().on_style_set(move |i| {
        write_layout("frame", if i == 1 { "custom" } else { "system" }.into());
        let st = st.borrow();
        st.windows.iter().for_each(|w| w.global::<Frame>().set_style(i));
        st.lists.iter().for_each(|w| w.global::<Frame>().set_style(i));
        st.documents.iter().for_each(|(_, w)| w.global::<Frame>().set_style(i));
        st.parties.iter().for_each(|(_, w)| w.global::<Frame>().set_style(i));
        st.marks.iter().for_each(|(_, w)| w.global::<Frame>().set_style(i));
        st.fetching.iter().for_each(|(_, w)| w.global::<Frame>().set_style(i));
        st.login.iter().for_each(|w| w.global::<Frame>().set_style(i));
    });

    ui.set_fetch_on_open(layout()["fetch-on-open"].as_bool().unwrap_or(false));
    let st = state.clone();
    ui.on_fetch_on_open_set(move |on| {
        write_layout("fetch-on-open", on.into());
        st.borrow().windows.iter().for_each(|w| w.set_fetch_on_open(on));
    });

    ui.set_version(env!("CARGO_PKG_VERSION").into());
    ui.set_show_preview(layout()["show-preview"].as_bool().unwrap_or(true));
    let st = state.clone();
    ui.on_show_preview_set(move |on| {
        write_layout("show-preview", on.into());
        st.borrow().windows.iter().for_each(|w| w.set_show_preview(on));
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_startup(move || {
        let ui = weak.unwrap();
        if let Err(e) = startup(&ui, &st.borrow()) {
            say(&ui, &e, true);
        }
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_vacuum(move || {
        let ui = weak.unwrap();
        let mb = |bytes: u64| format!("{:.1} MB", bytes as f64 / 1048576.0).replace('.', ",");
        match db::compress(&st.borrow().conn) {
            Ok((before, after)) => say(&ui, &format!("Η βάση συμπιέστηκε: {} → {}.", mb(before), mb(after)), false),
            Err(e) => say(&ui, &format!("Η συμπίεση δεν έγινε ({e}). Δοκίμασε ξανά σε λίγο."), true),
        }
    });

    let (weak, st) = (ui.as_weak(), state.clone());
    ui.on_open_database(move |path, new| {
        let ui = weak.unwrap();
        if ui.get_busy() {
            return say(&ui, "Περίμενε να τελειώσει η ανάκτηση και ξαναδοκίμασε.", true);
        }
        let opened = (|| {
            let mut st = st.borrow_mut();
            let path = Path::new(path.as_str());
            if db::same_file(path, &db::path(&st.conn)) {
                return Err("Αυτή η βάση είναι ήδη ανοιχτή.".to_string());
            }
            st.conn = if new { db::create(path)? } else { db::open_squeezed(path)? };
            remember_database(&st.conn);
            recall(&mut st); // άλλη βάση, άλλος χρήστης
            // Τα παράθυρα παραστατικών έδειχναν την προηγούμενη βάση.
            st.documents.iter().for_each(|(_, w)| drop(w.hide()));
            st.parties.iter().for_each(|(_, w)| drop(w.hide()));
            st.marks.iter().for_each(|(_, w)| drop(w.hide()));
            st.lists.iter().for_each(|w| drop(w.hide()));
            if let Some((_, w)) = st.fetching.take() {
                let _ = w.hide();
            }
            for w in &st.windows {
                w.set_no_database(false);
                w.set_dialog(0); // φόρμα της προηγούμενης βάσης δεν αποθηκεύεται στη νέα
                w.set_selected(-1);
                w.set_company(-1);
                w.set_companies(model(vec![]));
            }
            st.companies.clear();
            st.fetch_due = false; // μόνο στο άνοιγμα της εφαρμογής
            Ok(db::path(&st.conn))
        })();
        let opened = opened.and_then(|path| enter(&st).map(|()| path));
        match opened {
            Ok(path) => say(&ui, &format!("Ανοιχτή βάση: {}", path.display()), false),
            Err(e) => match &st.borrow().login {
                Some(w) if w.window().is_visible() => w.set_error(e.into()),
                _ => say(&ui, &e, true),
            },
        }
    });

    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        weak.upgrade().iter().for_each(keep_place);
        slint::CloseRequestResponse::HideWindow
    });
    state.borrow_mut().windows.push(ui.clone_strong());
    // Το πρώτο το ανοίγει το `enter`, μετά τον κωδικό.
    if like.is_some() {
        ui.show()?;
        fit(&ui, Place::Here);
        ui.invoke_reload();
    }
    Ok(ui)
}

fn main() -> Result<(), slint::PlatformError> {
    // Παράθυρο με δική μας γραμμή τίτλου: τα Windows κρατούν τη σκιά και τις στρογγυλές γωνίες του.
    #[cfg(windows)]
    {
        use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
        slint::BackendSelector::new().with_winit_window_attributes_hook(|a| a.with_undecorated_shadow(true)).select()?;
    }
    #[cfg(windows)]
    if !cfg!(debug_assertions) {
        register_extension(); // όχι από το cargo run
    }
    db::rename_default();
    // Βάση που δεν ανοίγει (π.χ. παλιό σχήμα): η εφαρμογή ανοίγει άδεια, ώστε να μπορείς να ανοίξεις άλλη.
    let (conn, problem) = match db::open_squeezed(&startup_database()) {
        Ok(conn) => {
            remember_database(&conn);
            (conn, None)
        }
        Err(e) => (Connection::open_in_memory().expect("SQLite"), Some(e)),
    };
    let state = Rc::new(RefCell::new(State { conn, companies: vec![], vault: None, remembered: false, fetch_due: false, login: None, placed: Default::default(), windows: vec![], lists: vec![], documents: vec![], parties: vec![], fetching: None, marks: vec![], wanted: None }));
    recall(&mut state.borrow_mut());
    let ui = open_window(&state, None)?;
    state.borrow_mut().fetch_due = ui.get_fetch_on_open();
    let problem = problem.or_else(|| enter(&state).err());
    if let Some(e) = problem {
        ui.set_no_database(true);
        ui.set_page(4);
        say(&ui, &e, true);
        unveil(&ui)?;
        state.borrow().placed.set(true);
    }
    drop(ui);
    let done = slint::run_event_loop(); // έως ότου κλείσει το τελευταίο παράθυρο
    // Τα παράθυρα κρατούν το state, άρα δεν κλείνει μόνο του: το -wal ενσωματώνεται και το αρχείο μένει πλήρες για αντιγραφή.
    state.borrow_mut().conn = Connection::open_in_memory().expect("SQLite");
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_passwords() {
        assert!(acceptable("me", "12").is_err() && acceptable("", "123").is_err() && acceptable("me", "αβγ").is_ok());
    }

    #[test]
    fn calendar() {
        let day = |s: &str| s.parse::<NaiveDate>().unwrap();
        let days = month_days(day("2026-02-10")); // η 1/2/2026 είναι Κυριακή
        assert_eq!((days.len(), days[0].date.as_str(), days[6].date.as_str()), (42, "26/01/2026", "01/02/2026"));
        assert!(!days[5].inside && days[6].inside && days.iter().filter(|d| d.inside).count() == 28);
        assert_eq!(step(day("2024-01-31"), 1, 0), day("2024-02-29"));
        assert_eq!(step(day("2026-03-01"), 0, -1), day("2026-02-28"));
        assert_eq!(step(day("2020-01-05"), 0, -7), day("2020-01-05"));
    }

    #[test]
    fn windows_fit_small_screens() {
        assert_eq!(fitted((1296, 811), (1360, 720)), (1296, 720));
        assert_eq!(fitted((1616, 1016), (1360, 708)), (1360, 708));
        assert_eq!(fitted((1296, 811), (1920, 1032)), (1296, 811));
    }

    #[test]
    fn registry_codes_are_kept_changed_and_cleared() {
        let (vault, _) = Vault::create("α", "123").unwrap();
        let mut c = Company::default();
        assert!(registry_form(&vault, &c, "u", "").is_err() && registry_codes(Some(&vault), &c).unwrap().is_none());
        c.registry = registry_form(&vault, &c, " u ", "p").unwrap();
        assert!(!c.registry.1.contains('p') || c.registry.1.starts_with("enc:"));
        c.registry = registry_form(&vault, &c, "u2", "").unwrap(); // ο κωδικός μένει
        assert_eq!(registry_codes(Some(&vault), &c).unwrap(), Some(("u2".into(), "p".into())));
        assert_eq!(registry_form(&vault, &c, "", "").unwrap(), Default::default());
    }

    #[test]
    fn remembers_the_window() {
        let read = |s: &str| saved_place(&serde_json::from_str(s).unwrap());
        let place = Rect { x: -1500, y: 20, w: 1300, h: 800 };
        assert_eq!(read(r#"{"window":{"x":-1500,"y":20,"w":1300,"h":800,"maximized":true}}"#), Some((place, true)));
        assert_eq!(read(r#"{"window":{"x":-1500,"y":20,"w":0,"h":800}}"#), None);
        assert_eq!(read(r#"{"zoom":1.0}"#), None);
        assert!(Rect { x: -1920, y: 0, w: 1920, h: 1080 }.holds(place.middle()) && !Rect { x: 0, y: 0, w: 1920, h: 1080 }.holds(place.middle()));
    }

    #[test]
    fn letters_follow_the_screen() {
        assert_eq!(zoom(0.0, (1920.0, 1080.0)), 1.0);
        assert_eq!(zoom(0.0, (1360.0, 768.0)), 1.0);
        assert_eq!(zoom(0.0, (2560.0, 1440.0)), 1.3);
        assert_eq!(zoom(0.0, (3440.0, 1440.0)), 1.3);
        assert_eq!(zoom(0.0, (3840.0, 2160.0)), 2.0);
        assert_eq!(zoom(1.0, (3840.0, 2160.0)), 1.0);
        assert_eq!(zoom(1.5, (2560.0, 1440.0)), 1.5);
        // Το κύριο παράθυρο πρέπει να χωρά, αλλιώς η ρύθμιση δεν αλλάζει πίσω.
        assert!(zoom(2.0, (1360.0, 768.0)) * 560.0 <= 768.0 && zoom(2.0, (800.0, 500.0)) == 1.0);
    }

    #[test]
    fn title_bar() {
        let read = |s: &str| saved_frame(&serde_json::from_str(s).unwrap());
        assert_eq!([r#"{"frame":"custom"}"#, r#"{"frame":"system"}"#, r#"{"frame":7}"#, "{}"].map(read), [1, 0, 0, 0]);
    }

    #[test]
    fn layout_file() {
        let read = |s: &str| saved_columns(&serde_json::from_str(s).unwrap(), 4);
        assert_eq!(read(r#"{"columns":[82,0,120.5,0]}"#), Some(vec![82.0, 0.0, 120.5, 0.0]));
        for bad in [r#"{"columns":[82,0,120]}"#, r#"{"columns":[0,0,120,0]}"#, r#"{"columns":[82,-5,120,0]}"#, r#"{"columns":["82",0,120,0]}"#, "{}"] {
            assert_eq!(read(bad), None, "{bad}");
        }
        let over = |kept: Option<Vec<i32>>| over(model(vec![1, 2, 3]), kept).iter().collect::<Vec<_>>();
        assert_eq!([over(Some(vec![7, 8])), over(None), over(Some(vec![0; 4]))], [[7, 8, 3], [1, 2, 3], [1, 2, 3]]);
    }

    #[test]
    fn remembered_dates() {
        let day = |s: &str| s.parse::<NaiveDate>().unwrap();
        let read = |s: &str| saved_dates(&serde_json::from_str(s).unwrap(), day("2027-03-05"));
        let default = (day("2027-01-01"), day("2027-03-05"));
        assert_eq!(read(r#"{"from":"2025-01-01","to":"2025-12-31"}"#), (day("2025-01-01"), day("2025-12-31")));
        assert_eq!(read(r#"{"from":"2026-07-01","to":null}"#), (day("2026-07-01"), day("2027-03-05"))); // ακολουθεί το σήμερα
        for bad in ["{}", r#"{"from":"x","to":5}"#, r#"{"to":"2026-12-31"}"#] {
            assert_eq!(read(bad), default, "{bad}");
        }
    }

    #[test]
    fn presets() {
        let day = |s: &str| s.parse::<NaiveDate>().unwrap();
        let today = day("2026-08-31");
        assert_eq!([0, 1, 2, 3].map(|i| preset(today, false, i).0), ["2026-08-01", "2026-07-01", "2026-07-01", "2026-01-01"].map(day));
        let past = [("2026-07-01", "2026-07-31"), ("2026-04-01", "2026-06-30"), ("2026-01-01", "2026-06-30"), ("2025-01-01", "2025-12-31"), ("2024-01-01", "2024-12-31")];
        assert_eq!([0, 1, 2, 3, 4].map(|i| preset(today, true, i)), past.map(|(a, z)| (day(a), day(z))));
    }

    #[test]
    fn party_card() {
        let conn = db::memory();
        let id = db::save_company(&conn, &Company { name: "Δ".into(), vat: "123456789".into(), ..Default::default() }).unwrap();
        for (mark, kind, code, vat) in [("1", "income", "1.1", "A"), ("2", "expense", "1.1", "A"), ("3", "expense", "5.1", "A"), ("4", "expense", "1.1", "B")] {
            conn.execute(
                "INSERT INTO documents (company_id, mark, kind, invoice_type, counterparty_vat, issue_date, total_net, status) VALUES (?, ?, ?, ?, ?, '2024-05-01', 10, 'confirmed')",
                rusqlite::params![id, mark, kind, code, vat],
            )
            .unwrap();
        }
        let company = db::companies(&conn).unwrap().remove(0);
        let shown = party_rows(&conn, &company, Some("A")).unwrap().map(|b| b.iter().map(|r| (r.mark.clone(), r.net)).collect::<Vec<_>>());
        // Το πιστωτικό αφαιρείται, το ξένο ΑΦΜ μένει έξω.
        assert_eq!(shown, [vec![("1".into(), 10.0)], vec![("2".into(), 10.0), ("3".into(), -10.0)]]);
    }

    /// Η καρτέλα χωρίς οθόνη: αλλαγή τρόπου πληρωμής, έτος με μεταφορά, καταχώριση, PDF.
    #[test]
    fn party_window() {
        struct Headless;
        impl slint::platform::Platform for Headless {
            fn create_window_adapter(&self) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
                Ok(slint::platform::software_renderer::MinimalSoftwareWindow::new(Default::default()))
            }
        }
        slint::platform::set_platform(Box::new(Headless)).unwrap();
        let conn = db::memory();
        let id = db::save_company(&conn, &Company { name: "Δ".into(), vat: "123456789".into(), ..Default::default() }).unwrap();
        for (mark, date) in [("1", "2025-05-01"), ("2", "2026-05-01")] {
            let xml = "<invoice><paymentMethods><paymentMethodDetails><type>5</type><amount>124</amount></paymentMethodDetails></paymentMethods></invoice>";
            conn.execute(
                "INSERT INTO documents (company_id, mark, kind, invoice_type, counterparty_vat, issue_date, total_gross, raw_xml, status) VALUES (?, ?, 'expense', '1.1', 'A', ?, 124, z(?), 'confirmed')",
                rusqlite::params![id, mark, date, xml],
            )
            .unwrap();
        }
        let companies = db::companies(&conn).unwrap();
        let shared: Shared = Rc::new(RefCell::new(State { conn, companies, vault: None, remembered: false, fetch_due: false, login: None, placed: Default::default(), windows: vec![], lists: vec![], documents: vec![], parties: vec![], fetching: None, marks: vec![], wanted: None }));
        open_party(&shared, id, "A").unwrap();
        let w = shared.borrow().parties[0].1.clone_strong();
        let shown = || w.get_rows().iter().map(|r| [r.debit, r.credit, r.balance].map(String::from)).collect::<Vec<_>>();
        let pick = |i| { w.set_selected(i); w.invoke_picked(); };

        // Η δική μας γραμμή τίτλου: διπλό κλικ, κουμπί επαναφοράς, κλείσιμο από το on_close_requested.
        {
            use slint::platform::{PointerEventButton::Left, WindowEvent::{PointerMoved, PointerPressed, PointerReleased}};
            let window = w.window();
            window.set_size(slint::LogicalSize::new(1000.0, 700.0));
            w.global::<Frame>().set_style(1);
            let click = |x: f32| {
                let position = slint::LogicalPosition::new(x, BAR / 2.0);
                for event in [PointerMoved { position }, PointerPressed { position, button: Left }, PointerReleased { position, button: Left }] {
                    window.dispatch_event_with_result(event).unwrap();
                }
            };
            click(250.0);
            assert!(!window.is_maximized());
            click(250.0);
            assert!(window.is_maximized());
            click(250.0);
            click(250.0);
            assert!(!window.is_maximized());
            window.set_maximized(true);
            click(1000.0 - 69.0);
            assert!(!window.is_maximized());
            click(1000.0 - 115.0);
            assert!(window.is_minimized());
            window.set_minimized(false);
            let asked = Rc::new(std::cell::Cell::new(false));
            let seen = asked.clone();
            window.on_close_requested(move || { seen.set(true); slint::CloseRequestResponse::KeepWindowShown });
            click(1000.0 - 23.0);
            assert!(asked.get());
            w.global::<Frame>().set_style(0);
        }
        assert_eq!(shown(), [["0,00", "124,00", "-248,00"], ["0,00", "124,00", "-124,00"]]);

        // Το δεύτερο πληρώθηκε με κάρτα (POS, έβδομος στη λίστα)· η επιλογή μένει στη γραμμή.
        pick(0);
        w.invoke_set_method(7);
        assert_eq!(shown(), [["124,00", "124,00", "-124,00"], ["0,00", "124,00", "-124,00"]]);
        assert_eq!((w.get_selected(), w.get_selected_kind(), w.get_method()), (0, 1, 7));
        assert!(w.get_rows().row_data(0).unwrap().method.ends_with('*'));

        w.set_year(1); // 2026
        w.invoke_changed();
        assert_eq!(shown(), [["124,00", "124,00", "-124,00"], ["", "", "-124,00"]]);
        assert_eq!(w.get_rows().row_data(1).unwrap().what, "Από μεταφορά");

        // Πληρωμή για το επιλεγμένο του 2025: προτείνει το ανοιχτό ποσό.
        w.set_year(0);
        w.invoke_changed();
        pick(1);
        w.invoke_edit_payment(2);
        let form = w.get_form();
        assert_eq!((form.amount.as_str(), form.linked, form.incoming), ("124,00", true, false));
        w.invoke_save_payment();
        assert_eq!((w.get_form_open(), w.get_balance().as_str(), w.get_side()), (false, "0,00", 0));
        pick(2); // πρώτη η σημερινή πληρωμή
        assert_eq!(w.get_selected_kind(), 1);
        w.invoke_edit_payment(2);
        assert_eq!(w.get_form().amount, ""); // καλύφθηκε
        w.invoke_save_payment();
        assert_eq!(w.get_form_error(), "Γράψε το ποσό.");
        // Εξόφληση από τη λίστα: όλο το υπόλοιπο, χωρίς σύνδεση με παραστατικό· ανοιχτή φόρμα δεν αλλάζει.
        let due = |due: &str, due_side| PartyRow { vat: "A".into(), due: due.into(), due_side, ..Default::default() };
        settle(&shared, id, &due("9,00", 1)).unwrap();
        assert_eq!(w.get_form().amount, "");
        w.set_form_open(false);
        w.invoke_set_method(0); // το δεύτερο ξανά επί πιστώσει
        pick(1);
        w.invoke_set_method(0);
        assert_eq!(w.get_balance(), "-124,00");
        settle(&shared, id, &due("124,00", 2)).unwrap();
        let form = w.get_form();
        assert_eq!((form.amount.as_str(), form.linked, form.incoming, w.get_form_open()), ("124,00", false, false, true));
        w.invoke_save_payment();
        assert_eq!(w.get_balance(), "0,00");

        w.invoke_rename();
        w.invoke_save_name(" ".into());
        assert!(w.get_rename_open() && !w.get_rename_error().is_empty());
        w.invoke_save_name("Νέα επωνυμία".into());
        assert_eq!((w.get_name().as_str(), w.get_rename_open()), ("Νέα επωνυμία", false));

        // Πολλοί μαζί από τη λίστα: ο Α είναι εξοφλημένος, στον Β οφείλουμε, ο Γ μας οφείλει.
        for (mark, kind, vat) in [("3", "expense", "B"), ("4", "income", "C")] {
            shared.borrow().conn.execute(
                "INSERT INTO documents (company_id, mark, kind, invoice_type, counterparty_vat, issue_date, total_gross, raw_xml, status) \
                 VALUES (?, ?, ?, '1.1', ?, '2026-06-01', 1234.56, z('<invoice><paymentMethods><paymentMethodDetails><type>5</type></paymentMethodDetails></paymentMethods></invoice>'), 'confirmed')",
                rusqlite::params![id, mark, kind, vat],
            ).unwrap();
        }
        let ui = open_window(&shared, None).unwrap();
        fill_companies(&ui, &shared.borrow(), id);
        ui.set_page(6);
        ui.invoke_reload();
        ui.invoke_pick_all_parties();
        assert_eq!((ui.get_party_marked(), ui.get_party_open()), (2, 1)); // προμηθευτές: Α, Β
        ui.set_page(5);
        ui.set_party_selected(-1);
        ui.invoke_reload();
        assert_eq!((ui.get_party_rows().row_count(), ui.get_party_marked()), (1, 0));
        // Ο Β γίνεται και πελάτης, ώστε να μπουν και οι δύο κατευθύνσεις στην ίδια λίστα.
        shared.borrow().conn.execute("INSERT INTO documents (company_id, mark, kind, invoice_type, counterparty_vat, issue_date, total_gross, status) VALUES (?, '5', 'income', '1.1', 'B', '2026-06-02', 10, 'confirmed')", [id]).unwrap();
        ui.invoke_reload();
        ui.invoke_pick_party(0, false, false);
        ui.invoke_pick_party(1, true, false);
        ui.invoke_open_closing();
        let lines: Vec<_> = ui.get_closing().iter().map(|f| f.value.to_string()).collect();
        assert_eq!(lines, ["1 · 1.234,56 €", "1 · 1.234,56 €"]);
        // Άλλαξε ένα υπόλοιπο όσο ήταν ανοιχτός ο διάλογος: δεν καταχωρίζεται τίποτα.
        ledger::save(&shared.borrow().conn, id, &ledger::Payment { vat: "C".into(), date: "2026-06-03".parse().unwrap(), incoming: true, method: "3".into(), amount: 34.56, ..Default::default() }).unwrap();
        ui.invoke_reload();
        ui.invoke_close_parties();
        assert!(ui.get_form_error().contains("άλλαξαν") && ledger::payments(&shared.borrow().conn, id, Some("B")).unwrap().is_empty());
        ui.set_closing_method(3);
        ui.invoke_close_parties();
        assert_eq!((ui.get_dialog(), ui.get_party_marked(), ui.get_party_open()), (0, 2, 0));
        let of = |vat| ledger::payments(&shared.borrow().conn, id, Some(vat)).unwrap().pop().map(|p| (p.incoming, p.amount, p.method));
        let means = payment_means()[3].0.to_string();
        assert_eq!((of("B"), of("C")), (Some((false, 1234.56, means.clone())), Some((true, 1200.0, means))));
        // Οι δύο εξοφλήθηκαν: το φίλτρο τους κρύβει, και μένει όποιος αποκτήσει υπόλοιπο.
        ui.set_party_open_only(true);
        ui.invoke_reload();
        assert_eq!(ui.get_party_rows().row_count(), 0);
        ledger::save(&shared.borrow().conn, id, &ledger::Payment { vat: "C".into(), date: "2026-06-04".parse().unwrap(), incoming: true, method: "3".into(), amount: 5.0, ..Default::default() }).unwrap();
        ui.invoke_reload();
        assert_eq!(ui.get_party_rows().iter().map(|r| (r.vat.to_string(), r.balance.to_string())).collect::<Vec<_>>(), [("C".into(), "-5,00".into())]);
        let all = pdf::parties(&ui, "Δοκιμαστική", "").texts();
        assert!(["Χρέωση", "-5,00", "Με υπόλοιπο", "Σύνολα (1)"].iter().all(|t| all.iter().any(|x| x == t)), "{all:?}");
        ui.global::<Col>().set_party_shown(model(vec![true, true, true, true, false, true, true, true, false]));
        let some = pdf::parties(&ui, "Δοκιμαστική", "");
        assert!(!some.texts().iter().any(|t| t == "Χρέωση") && some.finish().unwrap().starts_with(b"%PDF"));
        assert!(pdf::party(&w, "Όλα τα έτη", "").finish().unwrap().starts_with(b"%PDF"));
    }

    #[test]
    fn multiple_selection() {
        let on = |marks: Vec<bool>| marks.iter().enumerate().filter(|(_, m)| **m).map(|(i, _)| i).collect::<Vec<_>>();
        let marks = vec![false, true, false, true, false];
        assert_eq!(on(picked(marks.clone(), 1, 2, false, false)), [2]);
        assert_eq!(on(picked(marks.clone(), 1, 2, true, false)), [1, 2, 3]);
        assert_eq!(on(picked(marks.clone(), 1, 1, true, false)), [3]);
        assert_eq!(on(picked(marks.clone(), 4, 2, false, true)), [2, 3, 4]);
        assert_eq!(on(picked(marks, 1, 2, true, true)), [1, 2]);
    }

    #[test]
    fn formats() {
        assert_eq!(money(1234567.5), "1.234.567,50");
        assert_eq!((money(-0.004), money(-999.999)), ("0,00".into(), "-1.000,00".into()));
        assert_eq!(fold("Προμηθευτής ΆΛΦΑ"), "προμηθευτησ αλφα");
        assert_eq!(parse_date("5/1/2026"), NaiveDate::from_ymd_opt(2026, 1, 5));
        assert!(parse_date("05/01/26").is_none() && parse_date("31/02/2026").is_none());
        assert_eq!((number("0", "7"), number("Α", "7")), ("7".into(), "Α / 7".into()));
        assert!(type_name("1.1").contains("Τιμ.Πώλησης") && type_name("99") == "99");
    }

    #[test]
    fn typed_amounts() {
        assert_eq!((typed_amount(" "), typed_amount("1.234,56"), typed_amount("12.5")), (Ok(None), Ok(Some(1234.56)), Ok(Some(12.5))));
        assert!(typed_amount("-1").is_err() && typed_amount("α").is_err());
    }
}

#[cfg(test)]
mod form_tests {
    use super::*;

    /// Κάθε κωδικός που υπολογίζεται έχει κελί στο έντυπο, αλλιώς το ποσό θα χανόταν σιωπηλά.
    #[test]
    fn every_code_has_a_cell() {
        let (codes, _) = reports::f2(std::iter::empty(), std::iter::empty(), 0.0, 0.0);
        for code in codes.keys().filter(|k| k.parse::<u32>().is_ok()) {
            assert!(f2_form::CELLS.iter().any(|(c, _)| c == code), "κωδικός {code}");
        }
        assert_eq!(f2_form::PERIODS.len(), 12 + 4 + 2 + 1);
    }
}
