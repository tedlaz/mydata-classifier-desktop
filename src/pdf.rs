//! PDF χωρίς browser: σελίδες από ορθογώνια και κείμενο, με τις γραμματοσειρές του συστήματος ενσωματωμένες (krilla).
//! Μονάδα το pt, αρχή πάνω αριστερά.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Transform};
use krilla::metadata::Metadata;
use krilla::page::PageSettings;
use krilla::paint::Fill;
use krilla::text::{Font, GlyphId, KrillaGlyph};
use skrifa::MetadataProvider;
use slint::{ComponentHandle, Model};

use crate::{Agreement, AppWindow, Col, Mark, PartyRow, PartyWindow, Totals};

const MM: f32 = 72.0 / 25.4;
const INK: u32 = 0x1c2333;
pub const MUTED: u32 = 0x5f6778;
pub const RULE: u32 = 0xdfe2ea;
const HEAD: u32 = 0xeef0f6;
/// Τα χρώματα των Tone.print και Tone.pastel (common.slint).
const TONES: [u32; 11] = [0x566070, 0x386a56, 0x985839, 0x456a93, 0x715c9d, 0x7d5f22, 0x575f9c, 0x81558b, 0xa24b52, 0x366e73, 0x925176];
const PASTELS: [u32; 11] = [0xdfe3ea, 0xcbe2d7, 0xf3d9cc, 0xcfdff0, 0xdfd6f0, 0xf3e6c4, 0xd6daf2, 0xe8d6ec, 0xf4d3d4, 0xcae3e5, 0xf1d6e4];

pub fn tone(t: i32) -> u32 {
    TONES.get(t as usize).copied().unwrap_or(TONES[0])
}

/// Το γέμισμα ενός χρώματος του tone.
fn pastel(c: u32) -> u32 {
    PASTELS[TONES.iter().position(|&t| t == c).unwrap_or(0)]
}

/// Το χρώμα αραιωμένο σε λευκό.
pub fn soft(c: u32) -> u32 {
    let mix = |shift: u32| (((c >> shift & 255) as f32 * 0.1 + 255.0 * 0.9) as u32) << shift;
    mix(16) | mix(8) | mix(0)
}

// Θέσεις στο FILES.
pub const SANS: usize = 0;
pub const BOLD: usize = 1;
const ARIAL: usize = 2;
const COURIER: usize = 6;
/// Κατά προτίμηση, πεζά: Windows, macOS, Linux (οι Liberation έχουν τα μέτρα των Arial και Courier New).
const FILES: [&[&str]; 9] = [
    &["segoeui.ttf", "arial.ttf", "liberationsans-regular.ttf", "dejavusans.ttf", "notosans-regular.ttf"],
    &["segoeuib.ttf", "arial bold.ttf", "arialbd.ttf", "liberationsans-bold.ttf", "dejavusans-bold.ttf", "notosans-bold.ttf"],
    &["arial.ttf", "liberationsans-regular.ttf", "dejavusans.ttf", "notosans-regular.ttf"],
    &["arialbd.ttf", "arial bold.ttf", "liberationsans-bold.ttf", "dejavusans-bold.ttf", "notosans-bold.ttf"],
    &["ariali.ttf", "arial italic.ttf", "liberationsans-italic.ttf", "dejavusans-oblique.ttf", "notosans-italic.ttf"],
    &["arialbi.ttf", "arial bold italic.ttf", "liberationsans-bolditalic.ttf", "dejavusans-boldoblique.ttf", "notosans-bolditalic.ttf"],
    &["cour.ttf", "courier new.ttf", "liberationmono-regular.ttf", "dejavusansmono.ttf", "notosansmono-regular.ttf"],
    &["courbd.ttf", "courier new bold.ttf", "liberationmono-bold.ttf", "dejavusansmono-bold.ttf", "notosansmono-bold.ttf"],
    &["seguisym.ttf", "arial unicode.ttf", "dejavusans.ttf"],
];

/// Όλα τα αρχεία γραμματοσειρών του συστήματος: όνομα με πεζά → θέση.
fn installed() -> HashMap<String, PathBuf> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut dirs: Vec<PathBuf> = if cfg!(windows) {
        vec![env("WINDIR").unwrap_or_else(|| r"C:\Windows".into()).join("Fonts")]
    } else if cfg!(target_os = "macos") {
        vec!["/System/Library/Fonts".into(), "/Library/Fonts".into(), env("HOME").unwrap_or_default().join("Library/Fonts")]
    } else {
        vec!["/usr/share/fonts".into(), "/usr/local/share/fonts".into(), env("HOME").unwrap_or_default().join(".local/share/fonts")]
    };
    let mut files = HashMap::new();
    while let Some(dir) = dirs.pop() {
        for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            // file_type: δεν ακολουθεί συνδέσμους, άρα ούτε κύκλους φακέλων.
            if f.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(f.path());
            } else {
                files.insert(f.file_name().to_string_lossy().to_lowercase(), f.path());
            }
        }
    }
    files
}

/// Όσες λείπουν αντικαθίστανται από την πρώτη που βρέθηκε. Κενό: καμία.
fn fonts() -> &'static [Vec<u8>] {
    static FONTS: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let files = installed();
        let read = |name: &&str| std::fs::read(files.get(*name)?).ok().filter(|b| skrifa::FontRef::new(b).is_ok());
        let found = FILES.map(|names| names.iter().find_map(read));
        let Some(first) = found.iter().flatten().next().cloned() else { return vec![] };
        found.into_iter().map(|f| f.unwrap_or_else(|| first.clone())).collect()
    })
}

/// Χαρακτήρες → (γραμματοσειρά, glyph, πλάτος για μέγεθος 1). Ό,τι λείπει από τη γραμματοσειρά το δίνει μια άλλη.
fn glyphs(text: &str, font: usize) -> Vec<(usize, u32, f32)> {
    let all = fonts();
    if all.is_empty() {
        return vec![];
    }
    let open = |i: usize| {
        let f = skrifa::FontRef::new(&all[i]).unwrap();
        let size = skrifa::instance::Size::new(1.0);
        (f.charmap(), f.glyph_metrics(size, skrifa::instance::LocationRef::default()))
    };
    let faces = [font, SANS, FILES.len() - 1].map(|i| (i, open(i)));
    let glyph = |c: char| {
        let hit = faces.iter().find_map(|(i, (map, sizes))| map.map(c).filter(|g| g.to_u32() != 0).map(|g| (*i, g, sizes)));
        let (i, g, sizes) = hit.unwrap_or((font, skrifa::GlyphId::new(0), &faces[0].1.1));
        (i, g.to_u32(), sizes.advance_width(g).unwrap_or(0.0))
    };
    text.chars().map(glyph).collect()
}

fn width(text: &str, font: usize, size: f32) -> f32 {
    glyphs(text, font).iter().map(|g| g.2 * size).sum()
}

/// Κείμενο με μία μορφή, μέσα σε παράγραφο.
#[derive(Clone)]
pub struct Span {
    pub text: String,
    pub font: usize,
    pub size: f32,
    pub color: u32,
    /// Αρχίζει σε νέα γραμμή.
    pub newline: bool,
}

pub fn span(text: impl Into<String>, font: usize, size: f32, color: u32) -> Span {
    Span { text: text.into(), font, size, color, newline: false }
}

pub fn line(text: impl Into<String>, font: usize, size: f32, color: u32) -> Span {
    Span { newline: true, ..span(text, font, size, color) }
}

#[derive(Clone, Default)]
pub struct Cell {
    pub spans: Vec<Span>,
    pub right: bool,
    /// Πόσες στήλες πιάνει· 0 = 1.
    pub cols: usize,
    pub fill: Option<u32>,
}

pub fn cell(spans: Vec<Span>) -> Cell {
    Cell { spans, ..Default::default() }
}

pub fn number(text: impl Into<String>, font: usize, size: f32, color: u32) -> Cell {
    Cell { right: true, ..cell(vec![span(text, font, size, color)]) }
}

#[derive(Clone, Default)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub fill: Option<u32>,
    /// Γραμμή πάνω από τη σειρά: πάχος, χρώμα.
    pub rule: Option<(f32, u32)>,
    pub pad: f32,
    /// Δεν μένει τελευταία στη σελίδα χωρίς την επόμενη.
    pub keep: bool,
}

type TextLine = (f32, f32, Vec<(f32, Span)>); // πλάτος, μέγεθος, κομμάτια

/// Αναδίπλωση στις λέξεις· λέξη πιο φαρδιά από τη στήλη κόβεται όπου χωρά.
fn wrap(spans: &[Span], room: f32) -> Vec<TextLine> {
    let mut lines: Vec<TextLine> = vec![(0.0, 0.0, vec![])];
    let mut put = |piece: &str, s: &Span, fresh: bool| {
        let w = width(piece, s.font, s.size);
        if (fresh && !lines.last().unwrap().2.is_empty()) || (lines.last().unwrap().0 + width(piece.trim_end(), s.font, s.size) > room && lines.last().unwrap().0 > 0.0) {
            lines.push((0.0, 0.0, vec![]));
        }
        let (at, size, parts) = lines.last_mut().unwrap();
        match parts.last_mut() {
            Some((_, p)) if (p.font, p.size, p.color) == (s.font, s.size, s.color) => p.text += piece,
            _ => parts.push((*at, Span { text: piece.into(), ..s.clone() })),
        }
        (*at, *size) = (*at + w, size.max(s.size));
    };
    for s in spans.iter().filter(|s| !s.text.is_empty()) {
        for (i, word) in s.text.split_inclusive(' ').enumerate() {
            let mut fresh = s.newline && i == 0;
            let mut rest = word;
            while width(rest.trim_end(), s.font, s.size) > room {
                let mut used = 0.0;
                let fit = rest.char_indices().zip(glyphs(rest, s.font)).take_while(|(_, g)| {
                    used += g.2 * s.size;
                    used <= room
                });
                let cut = fit.last().map_or(0, |((i, _), _)| i).max(1);
                let cut = (cut..=rest.len()).find(|i| rest.is_char_boundary(*i)).unwrap_or(rest.len());
                put(&rest[..cut], s, fresh);
                (rest, fresh) = (&rest[cut..], false);
            }
            put(rest, s, fresh);
        }
    }
    // Το κενό στο τέλος της γραμμής δεν μετρά στη δεξιά στοίχιση.
    for (w, _, parts) in &mut lines {
        if let Some((at, p)) = parts.last_mut() {
            p.text.truncate(p.text.trim_end().len());
            *w = *at + width(&p.text, p.font, p.size);
        }
    }
    lines
}

const LEADING: f32 = 1.33;
const SIDE: f32 = 4.5;

fn height(lines: &[TextLine]) -> f32 {
    lines.iter().map(|l| l.1 * LEADING).sum()
}

enum Op {
    Shape(Vec<(f32, f32)>, u32),
    /// Γραμμή βάσης, αραίωση, γωνία.
    Text(f32, f32, Span, f32, f32),
}

pub struct Doc {
    title: String,
    size: (f32, f32),
    margin: (f32, f32),
    y: f32,
    pages: Vec<Vec<Op>>,
    /// Κάτω αριστερά σε κάθε σελίδα.
    pub foot: String,
}

impl Doc {
    pub fn new(title: impl Into<String>, landscape: bool) -> Self {
        let (short, long) = (210.0 * MM, 297.0 * MM);
        let margin = (12.0 * MM, 13.0 * MM);
        Doc { title: title.into(), size: if landscape { (long, short) } else { (short, long) }, margin, y: margin.1, pages: vec![vec![]], foot: String::new() }
    }

    /// Πλάτος ανάμεσα στα περιθώρια.
    pub fn room(&self) -> f32 {
        self.size.0 - 2.0 * self.margin.0
    }

    fn bottom(&self) -> f32 {
        self.size.1 - 16.0 * MM
    }

    fn op(&mut self, op: Op) {
        self.pages.last_mut().unwrap().push(op);
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        self.op(Op::Shape(vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)], color));
    }

    pub fn gap(&mut self, h: f32) {
        self.y += h;
    }

    fn page(&mut self) {
        self.pages.push(vec![]);
        self.y = self.margin.1;
    }

    fn lines(&mut self, x: f32, mut y: f32, room: f32, right: bool, lines: Vec<TextLine>) {
        for (w, size, parts) in lines {
            let x = if right { x + room - w } else { x };
            for (at, s) in parts {
                self.op(Op::Text(x + at, y + size * 1.06, s, 0.0, 0.0));
            }
            y += size * LEADING;
        }
    }

    fn measure(widths: &[f32], row: &Row) -> (f32, Vec<(f32, f32, Vec<TextLine>)>) {
        let (mut col, mut x) = (0, 0.0);
        let cells: Vec<_> = row.cells.iter().map(|c| {
            let w: f32 = widths[col..col + c.cols.max(1)].iter().sum();
            let at = (x, w, wrap(&c.spans, w - 2.0 * SIDE));
            (col, x) = (col + c.cols.max(1), x + w);
            at
        }).collect();
        (cells.iter().map(|c| height(&c.2)).fold(0.0, f32::max) + 2.0 * row.pad, cells)
    }

    fn row(&mut self, widths: &[f32], row: &Row) {
        let (h, cells) = Self::measure(widths, row);
        let (left, y) = (self.margin.0, self.y);
        if let Some(c) = row.fill {
            self.rect(left, y, widths.iter().sum(), h, c);
        }
        for (c, (x, w, _)) in row.cells.iter().zip(&cells) {
            if let Some(fill) = c.fill {
                self.rect(left + x, y, *w, h, fill);
            }
        }
        if let Some((thick, c)) = row.rule {
            self.rect(left, y, widths.iter().sum(), thick, c);
        }
        for (c, (x, w, lines)) in row.cells.iter().zip(cells) {
            self.lines(left + x + SIDE, y + row.pad, w - 2.0 * SIDE, c.right, lines);
        }
        self.y += h;
    }

    /// Πίνακας· η κεφαλίδα ξαναγράφεται σε κάθε σελίδα.
    pub fn table(&mut self, widths: &[f32], head: &[Row], rows: &[Row]) {
        let tall = |r: &Row| Self::measure(widths, r).0;
        let start: f32 = head.iter().chain(rows.iter().take(1)).map(tall).sum();
        if self.y + start > self.bottom() {
            self.page();
        }
        head.iter().for_each(|h| self.row(widths, h));
        for (i, r) in rows.iter().enumerate() {
            let next = if r.keep { rows.get(i + 1).map_or(0.0, tall) } else { 0.0 };
            if self.y + tall(r) + next > self.bottom() {
                self.page();
                head.iter().for_each(|h| self.row(widths, h));
            }
            self.row(widths, r);
        }
    }

    /// Σειρές που δεν χωρίζονται σε δύο σελίδες.
    pub fn block(&mut self, widths: &[f32], rows: &[Row]) {
        if self.y + rows.iter().map(|r| Self::measure(widths, r).0).sum::<f32>() > self.bottom() {
            self.page();
        }
        rows.iter().for_each(|r| self.row(widths, r));
    }

    pub fn paragraph(&mut self, text: &str) {
        if !text.is_empty() {
            self.block(&[self.room()], &[Row { cells: vec![cell(vec![span(text, SANS, 8.0, MUTED)])], pad: 2.5, ..Default::default() }]);
        }
    }

    /// Τίτλος αριστερά, περίοδος δεξιά, χρωματιστή γραμμή από κάτω.
    pub fn header(&mut self, left: Vec<Span>, right: Vec<Span>, color: u32) {
        let w = self.room();
        self.row(&[w * 0.68, w * 0.32], &Row { cells: vec![cell(left), Cell { right: true, ..cell(right) }], ..Default::default() });
        self.y += 6.0;
        self.rect(self.margin.0, self.y, w, 2.2, color);
        self.y += 11.0;
    }

    #[cfg(test)]
    pub fn texts(&self) -> Vec<String> {
        self.pages.iter().flatten().filter_map(|o| if let Op::Text(_, _, s, ..) = o { Some(s.text.clone()) } else { None }).collect()
    }

    pub fn finish(mut self) -> Result<Vec<u8>, String> {
        if fonts().is_empty() {
            return Err("Δεν βρέθηκε γραμματοσειρά για το PDF (Arial ή Liberation Sans).".into());
        }
        let (count, base) = (self.pages.len(), self.size.1 - 8.0 * MM);
        for page in self.pages.iter_mut().filter(|_| !self.foot.is_empty()) {
            page.push(Op::Text(self.margin.0 + SIDE, base, span(self.foot.as_str(), SANS, 8.0, MUTED), 0.0, 0.0));
        }
        for (i, page) in self.pages.iter_mut().enumerate().filter(|_| count > 1) {
            let s = span(format!("Σελίδα {} / {count}", i + 1), SANS, 8.0, MUTED);
            page.push(Op::Text(self.size.0 - self.margin.0 - SIDE - width(&s.text, SANS, 8.0), base, s, 0.0, 0.0));
        }
        let faces: Vec<Font> = fonts().iter().map(|f| Font::new(f.as_slice().into(), 0).ok_or("Μη έγκυρη γραμματοσειρά.")).collect::<Result<_, _>>()?;
        let mut doc = krilla::Document::new();
        doc.set_metadata(Metadata::new().title(self.title).language("el".into()).creator("myDATA Desktop".into()));
        for ops in &self.pages {
            let mut page = doc.start_page_with(PageSettings::from_wh(self.size.0, self.size.1).ok_or("Μη έγκυρη σελίδα.")?);
            let mut surface = page.surface();
            let paint = |c: u32| Some(Fill { paint: rgb::Color::new((c >> 16) as u8, (c >> 8) as u8, c as u8).into(), ..Default::default() });
            for op in ops {
                match op {
                    Op::Shape(points, color) => {
                        let mut path = PathBuilder::new();
                        path.move_to(points[0].0, points[0].1);
                        points[1..].iter().for_each(|p| path.line_to(p.0, p.1));
                        path.close();
                        surface.set_fill(paint(*color));
                        if let Some(p) = path.finish() {
                            surface.draw_path(&p);
                        }
                    }
                    Op::Text(x, y, s, spacing, angle) => {
                        surface.set_fill(paint(s.color));
                        surface.push_transform(&Transform::from_rotate_at(*angle, *x, *y));
                        let chars: Vec<_> = s.text.char_indices().zip(glyphs(&s.text, s.font)).collect();
                        let mut at = *x;
                        for run in chars.chunk_by(|a, b| a.1.0 == b.1.0) {
                            let from = run[0].0.0;
                            let end = run.last().map_or(from, |((i, c), _)| i + c.len_utf8());
                            let shaped: Vec<_> = run.iter().map(|((i, c), (_, g, w))| {
                                KrillaGlyph::new(GlyphId::new(*g), w + spacing / s.size, 0.0, 0.0, 0.0, i - from..i - from + c.len_utf8(), None)
                            }).collect();
                            surface.draw_glyphs(Point::from_xy(at, *y), &shaped, faces[run[0].1.0].clone(), &s.text[from..end], s.size, false);
                            at += run.iter().map(|(_, g)| g.2 * s.size + spacing).sum::<f32>();
                        }
                        surface.pop();
                    }
                }
            }
            surface.finish();
            page.finish();
        }
        doc.finish().map_err(|e| format!("Το PDF δεν φτιάχτηκε: {e:?}"))
    }
}

/// Η καρτέλα συναλλασσομένου σε A4, όπως φαίνεται στο παράθυρό της: ίδιο έτος, ίδια σειρά, ίδια σύνολα.
pub fn party(w: &PartyWindow, year: &str, now: &str) -> Doc {
    let name = if w.get_name().is_empty() { "Χωρίς επωνυμία".into() } else { w.get_name() };
    let mut d = Doc::new(format!("Καρτέλα {name}"), false);
    d.header(
        vec![span(name, BOLD, 15.0, INK), line(format!("ΑΦΜ {}", w.get_vat()), BOLD, 9.0, INK), line(w.get_address(), SANS, 8.0, MUTED)],
        vec![span("Καρτέλα συναλλασσομένου", SANS, 9.0, MUTED), line(year, BOLD, 14.0, tone(6)), line(w.get_company(), SANS, 9.0, MUTED)],
        tone(6),
    );
    let head = |names: &[(&str, bool)]| Row {
        cells: names.iter().map(|(n, right)| Cell { right: *right, ..cell(vec![span(*n, BOLD, 8.5, INK)]) }).collect(),
        fill: Some(HEAD),
        pad: 3.5,
        ..Default::default()
    };
    let sums = |title: &str, c: u32, t: Totals| {
        let mut cells = vec![cell(vec![span(title, BOLD, 10.0, c)]), cell(vec![span(t.label, SANS, 9.0, INK)])];
        cells.extend([t.net, t.vat, t.gross].map(|v| number(v, BOLD, 11.0, INK)));
        Row { cells, fill: Some(soft(c)), rule: Some((0.5, RULE)), pad: 4.0, ..Default::default() }
    };
    let mut totals = vec![head(&[("", false), ("", false), ("Καθαρή αξία", true), ("ΦΠΑ", true), ("Σύνολο", true)])];
    if w.get_customer() {
        totals.push(sums("Έσοδα", tone(1), w.get_income()));
    }
    if w.get_supplier() {
        totals.push(sums("Έξοδα", tone(2), w.get_expense()));
    }
    let r = d.room();
    d.block(&[r * 0.13, r * 0.27, r * 0.2, r * 0.2, r * 0.2], &totals);
    d.gap(11.0);
    let rows: Vec<Row> = w.get_rows().iter().map(|r| {
        let mut cells = vec![cell(vec![span(r.date, SANS, 8.5, INK)]), cell(vec![span(r.what, BOLD, 8.5, tone(r.tone))])];
        cells.extend([r.number, r.method].map(|t| cell(vec![span(t, SANS, 8.5, INK)])));
        cells.extend([r.debit, r.credit].map(|v| number(v, SANS, 8.5, INK)));
        cells.push(number(r.balance, BOLD, 8.5, if r.side == 0 { INK } else { tone(r.side) }));
        Row { cells, rule: Some((0.5, RULE)), pad: 3.0, ..Default::default() }
    }).chain([{
        let mut cells = vec![cell(vec![]), cell(vec![span("Σύνολα", BOLD, 9.0, INK)]), cell(vec![]), cell(vec![])];
        cells.extend([w.get_debit(), w.get_credit(), w.get_balance()].map(|v| number(v, BOLD, 9.0, INK)));
        Row { cells, fill: Some(HEAD), pad: 3.5, ..Default::default() }
    }]).collect();
    let fixed = [54.0, 0.0, 76.0, 96.0, 62.0, 62.0, 66.0];
    let widths = fixed.map(|w| if w == 0.0 { r - fixed.iter().sum::<f32>() } else { w });
    let names = [("Ημ/νία", false), ("Παραστατικό / κίνηση", false), ("Σειρά / Α/Α", false), ("Τρόπος πληρωμής", false), ("Χρέωση", true), ("Πίστωση", true), ("Υπόλοιπο", true)];
    d.table(&widths, &[head(&names)], &rows);
    let changed = if w.get_rows().iter().any(|r| r.method.ends_with('*')) { " * Ορίστηκε στην εφαρμογή." } else { "" };
    d.foot = format!("Εκτυπώθηκε {now} · Ποσά σε €. Υπόλοιπο: θετικό μας οφείλει, αρνητικό οφείλουμε.{changed}");
    d
}

/// Πελάτες ή προμηθευτές όπως φαίνονται στη λίστα: ίδια φίλτρα, ίδια σειρά, ίδιες στήλες.
pub fn parties(ui: &AppWindow, company: &str, now: &str) -> Doc {
    let customers = ui.get_page() == 5;
    let (title, one, color) = if customers { ("Πελάτες", "Πελάτης", tone(1)) } else { ("Προμηθευτές", "Προμηθευτής", tone(2)) };
    let shown = ui.global::<Col>().get_party_shown();
    // Αριθμός στήλης (Col.party-shown), τίτλος, πλάτος, δεξιά στοίχιση, τιμή.
    type Column = (usize, &'static str, f32, bool, fn(&PartyRow) -> slint::SharedString);
    let all: [Column; 7] = [
        (1, "ΑΦΜ", 60.0, false, |r| r.vat.clone()),
        (7, "Είδος", 78.0, false, |r| r.place.clone()),
        (2, "Παρ/κά", 44.0, true, |r| r.documents.clone()),
        (8, "Τελευταίο", 56.0, false, |r| r.last.clone()),
        (4, "Χρέωση", 70.0, true, |r| r.debit.clone()),
        (5, "Πίστωση", 70.0, true, |r| r.credit.clone()),
        (6, "Υπόλοιπο", 70.0, true, |r| r.balance.clone()),
    ];
    let columns: Vec<Column> = all.into_iter().filter(|c| shown.row_data(c.0).unwrap_or(true)).collect();
    let fixed: f32 = columns.iter().map(|c| c.2).sum();
    let mut d = Doc::new(title, false);
    if d.room() - fixed < 130.0 {
        d = Doc::new(title, true); // να μένει χώρος για την επωνυμία
    }
    let mut filters = vec![];
    let place = if customers { ui.get_customer_place() } else { ui.get_supplier_place() + i32::from(ui.get_supplier_place() > 0) };
    if place > 0 {
        filters.push(["Λιανικής", "Εσωτερικού", "Ενδοκοινοτικοί", "Εξωτερικού"][place as usize - 1].to_string());
    }
    if ui.get_party_open_only() {
        filters.push("Με υπόλοιπο".into());
    }
    if !ui.get_party_search().trim().is_empty() {
        filters.push(format!("Αναζήτηση: {}", ui.get_party_search().trim()));
    }
    d.header(
        vec![span(title, BOLD, 15.0, INK), line(company, BOLD, 9.0, INK), line(filters.join(" · "), SANS, 8.0, MUTED)],
        vec![],
        color,
    );
    let widths: Vec<f32> = std::iter::once(d.room() - fixed).chain(columns.iter().map(|c| c.2)).collect();
    let mut names = vec![cell(vec![span(one, BOLD, 8.5, INK)])];
    names.extend(columns.iter().map(|c| Cell { right: c.3, ..cell(vec![span(c.1, BOLD, 8.5, INK)]) }));
    let head = Row { cells: names, fill: Some(HEAD), pad: 3.5, ..Default::default() };
    let row = |r: &PartyRow, total: bool| {
        let font = if total { BOLD } else { SANS };
        let mut name = vec![span(if r.name.is_empty() { "(χωρίς επωνυμία)" } else { r.name.as_str() }, font, 8.5, INK)];
        if r.both {
            name.push(span(if customers { "  και προμηθευτής" } else { "  και πελάτης" }, SANS, 7.0, MUTED));
        }
        let mut cells = vec![cell(name)];
        cells.extend(columns.iter().map(|c| {
            // Τα σύνολα δεν έχουν ΑΦΜ, είδος και ημερομηνία.
            let text = if total && !c.3 { Default::default() } else { c.4(r) };
            let (font, ink) = if c.0 == 6 { (BOLD, if r.side == 0 { INK } else { tone(r.side) }) } else { (font, INK) };
            Cell { right: c.3, ..cell(vec![span(text, font, 8.5, ink)]) }
        }));
        Row { cells, fill: total.then_some(HEAD), rule: Some((0.5, RULE)), pad: 3.0, ..Default::default() }
    };
    let mut rows: Vec<Row> = ui.get_party_rows().iter().map(|r| row(&r, false)).collect();
    if let Some(last) = rows.last_mut() {
        last.keep = true;
    }
    rows.push(row(&ui.get_party_total(), true));
    d.table(&widths, &[head], &rows);
    d.foot = format!("Εκτυπώθηκε {now} · Ποσά σε €. Υπόλοιπο: θετικό μας οφείλει, αρνητικό οφείλουμε.");
    d
}

fn hex(c: slint::Color) -> u32 {
    (c.red() as u32) << 16 | (c.green() as u32) << 8 | c.blue() as u32
}

/// Το έντυπο Φ2 σε μία σελίδα A4: η ίδια γεωμετρία με το F2Form της οθόνης.
pub fn f2(ui: &AppWindow, now: &str) -> Doc {
    let mut d = Doc::new("Δήλωση ΦΠΑ (Φ2)", false);
    let size = ui.get_vat_size();
    let z = 273.0 * MM / size.h;
    let (left, top) = ((d.size.0 - size.w * z) / 2.0, 8.0 * MM);
    let rect = |d: &mut Doc, x: f32, y: f32, w: f32, h: f32, c: u32| d.rect(left + x * z, top + y * z, w * z, h * z, c);
    // align: 0 αριστερά, 1 κέντρο, 2 δεξιά ως προς το x.
    let text = |d: &mut Doc, x: f32, y: f32, align: i32, s: Span, spacing: f32, angle: f32| {
        let s = Span { size: s.size * z, ..s };
        let w = width(&s.text, s.font, s.size) + spacing * z * s.text.chars().count() as f32;
        let back = w * align as f32 / 2.0;
        let (sin, cos) = angle.to_radians().sin_cos();
        d.op(Op::Text(left + x * z - back * cos, top + y * z - back * sin, s, spacing * z, angle));
    };
    for a in ui.get_vat_fills().iter() {
        rect(&mut d, a.x, a.y, a.w, a.h, hex(a.color));
    }
    for v in ui.get_vat_values().iter().filter(|v| v.pay) {
        rect(&mut d, v.x, v.y, v.w + 5.0, v.h, 0xfdecea);
    }
    let notes = ui.get_vat_notes_area();
    for y in [9.0, 47.0, 69.0, 91.0, 113.0, 135.0] {
        rect(&mut d, notes.x, notes.y + y, notes.w, 0.8, 0x888888);
    }
    let (mut y, room) = (top + (notes.y + 24.0) * z, (notes.w - 16.0) * z);
    for n in ui.get_vat_notes().iter() {
        let lines = wrap(&[span(n, ARIAL, 10.0 * z, 0x111111)], room);
        let h = height(&lines);
        d.rect(left + (notes.x + 8.0) * z, y, room, h, 0xffffff);
        d.lines(left + (notes.x + 8.0) * z, y, room, false, lines);
        y += h + 4.0 * z;
    }
    for l in ui.get_vat_lines().iter() {
        // Στην οθόνη το πάχος είναι pixel· στο χαρτί το ίδιο νούμερο βγαίνει βαρύ.
        rect(&mut d, l.x, l.y, l.w.max(l.thick * 0.6), l.h.max(l.thick * 0.6), 0x222222);
    }
    // Η γωνία και το κάθετο «ΣΥΝΟΛΟ», όπως στα f2-corner.svg και f2-sum.svg.
    let corner = [(0.0, 0.0), (133.1, 0.0), (41.1, 92.0), (0.0, 92.0)].map(|(x, y)| (left + (x + 2.0) * z, top + (y + 2.0) * z));
    d.op(Op::Shape(corner.to_vec(), 0x2d6fb7));
    text(&mut d, 16.0, 35.0, 0, span("Φ", ARIAL + 1, 30.0, 0xffffff), 0.0, 0.0);
    text(&mut d, 40.0, 40.0, 0, span("2", ARIAL + 1, 16.0, 0xffffff), 0.0, 0.0);
    text(&mut d, 74.5, 50.5, 1, span("TAXIS", ARIAL + 1, 10.0, 0xffffff), 5.0, -45.0);
    for s in ui.get_vat_signs().iter() {
        text(&mut d, s.x + s.w / 2.0 + 3.0, s.y + s.h / 2.0, 1, span("ΣΥΝΟΛΟ", ARIAL + 1, 8.0, 0x111111), 1.0, -90.0);
    }
    for m in ui.get_vat_printed().iter().chain(ui.get_vat_values().iter()) {
        let Mark { x, y, w, h, align, bold, italic, mono, size, .. } = m;
        // Κέντρο της γραμμής → γραμμή βάσης, από τα μέτρα της κάθε γραμματοσειράς.
        let (font, drop) = if mono { (COURIER + bold as usize, 0.267) } else { (ARIAL + bold as usize + 2 * italic as usize, 0.347) };
        text(&mut d, x + w * align as f32 / 2.0, y + h / 2.0 + drop * size, align, span(m.text, font, size, hex(m.color)), m.spacing, 0.0);
    }
    for (x, y, w, h) in [(0.0, 0.0, size.w, 2.0), (0.0, size.h - 2.0, size.w, 2.0), (0.0, 0.0, 2.0, size.h), (size.w - 2.0, 0.0, 2.0, size.h)] {
        rect(&mut d, x, y, w, h, 0x222222);
    }
    let foot = format!("Εκτυπώθηκε {now} · Πληροφοριακό έντυπο από τα δεδομένα myDATA. Δεν αποτελεί υποβολή δήλωσης.");
    text(&mut d, size.w / 2.0, size.h + 16.0, 1, span(foot, ARIAL, 7.5 / z, MUTED), 0.0, 0.0);
    d
}

/// Η Συμφωνία Φ2 σε οριζόντιο A4: οι δύο πίνακες της οθόνης.
pub fn agreement(ui: &AppWindow, company: &str, period: &str, now: &str) -> Doc {
    let mut d = Doc::new("Συμφωνία Φ2", true);
    d.header(
        vec![span("Συμφωνία Φ2", BOLD, 15.0, INK), line(company, BOLD, 9.0, INK), line("Από ποιους λογαριασμούς Ε3 γεμίζει κάθε κωδικός του Φ2 και τι μένει εκτός.", SANS, 8.0, MUTED)],
        vec![span("Φορολογική περίοδος", SANS, 9.0, MUTED), line(period, BOLD, 14.0, tone(3)), line(ui.get_vat_range(), SANS, 9.0, MUTED)],
        tone(3),
    );
    for (title, noun, book, a) in [("Έσοδα → εκροές", "εσόδων", tone(1), ui.get_vat_income()), ("Έξοδα → εισροές", "εξόδων", tone(2), ui.get_vat_expense())] {
        agreement_table(&mut d, title, noun, book, &a);
        d.gap(14.0);
    }
    d.foot = format!("Εκτυπώθηκε {now} · Ποσά σε €. Πληροφοριακή κατάσταση από τα δεδομένα myDATA.");
    d
}

fn agreement_table(d: &mut Doc, title: &str, noun: &str, book: u32, a: &Agreement) {
    let columns: Vec<_> = a.columns.iter().collect();
    let color = |t: i32| if t == 0 { book } else { tone(t) };
    let (n, room) = (columns.len() + 1, d.room());
    let empty = a.rows.row_count() == 0;
    // Πολλοί κωδικοί: στενότερες στήλες και μικρότερα γράμματα, ώστε να χωρούν πάντα στη σελίδα.
    let each = ((room - 170.0) / n as f32).min(82.0);
    let all = a.rows.iter().flat_map(|r| r.cells.iter().chain([r.net]).collect::<Vec<_>>()).chain(a.totals.iter()).chain([a.net.clone()]);
    let widest = all.map(|v| width(&v, BOLD, 1.0)).fold(1.0, f32::max);
    let small = 8.5f32.min((each - 2.0 * SIDE) / widest);
    let widths: Vec<f32> = std::iter::once(room - each * n as f32).chain(std::iter::repeat_n(each, n)).collect();

    let verdict = if empty { String::new() } else if a.ok { "Συμφωνεί".into() } else { format!("Διαφορά {}", a.difference) };
    let half = n.div_ceil(2);
    let band = Row {
        cells: vec![Cell { cols: 1 + n - half, ..cell(vec![span(title, BOLD, 11.0, INK)]) }, Cell { cols: half, ..number(verdict, BOLD, 10.0, INK) }],
        fill: Some(pastel(book)),
        pad: 4.0,
        ..Default::default()
    };
    if empty {
        let none = Row { cells: vec![Cell { cols: n + 1, ..cell(vec![span(format!("Κανένα παραστατικό {noun} στην περίοδο."), SANS, 9.0, MUTED)]) }], pad: 6.0, ..Default::default() };
        return d.block(&widths, &[band, none]);
    }
    let mut names = vec![cell(vec![span("Λογαριασμός Ε3", BOLD, 8.5, INK)])];
    names.extend(columns.iter().map(|c| Cell {
        fill: Some(soft(color(c.tone))),
        ..Cell { right: true, ..cell(vec![span(c.code.as_str(), BOLD, 10.5, color(c.tone)), line(c.name.as_str(), SANS, small.min(7.0), INK)]) }
    }));
    names.push(Cell { fill: Some(soft(book)), ..number("Καθαρή αξία", BOLD, small.min(8.0), INK) });
    let head = [band, Row { cells: names, fill: Some(HEAD), pad: 4.0, ..Default::default() }];

    let amounts = |cells: &slint::ModelRc<slint::SharedString>, net: &str, font: usize| -> Vec<Cell> {
        let of = |(v, c): (slint::SharedString, &crate::AgreementColumn)| Cell {
            // Ό,τι μένει εκτός Φ2 ξεχωρίζει, όπως στην οθόνη.
            fill: (!v.is_empty() && [5, 8].contains(&c.tone)).then(|| soft(color(c.tone))),
            ..number(v, font, small, color(c.tone))
        };
        cells.iter().zip(&columns).map(of).chain([number(net, BOLD, small, book)]).collect()
    };
    let mut rows: Vec<Row> = a.rows.iter().map(|r| {
        let name = if r.code.is_empty() { span(r.name, BOLD, 8.0, tone(5)) } else { line(r.name, SANS, 7.5, INK) };
        let mut cells = vec![cell(vec![span(r.code, BOLD, 8.5, tone(6)), name])];
        cells.extend(amounts(&r.cells, &r.net, SANS));
        Row { cells, rule: Some((0.5, RULE)), pad: 3.0, ..Default::default() }
    }).collect();
    if let Some(last) = rows.last_mut() {
        last.keep = true;
    }
    let mut cells = vec![cell(vec![span("Σύνολο", BOLD, 9.0, INK)])];
    cells.extend(amounts(&a.totals, &a.net, BOLD));
    rows.push(Row { cells, fill: Some(HEAD), rule: Some((1.5, book)), pad: 4.5, ..Default::default() });
    d.table(&widths, &head, &rows);
    let total = number(format!("Καθαρή αξία βιβλίου: {}", a.total), BOLD, 8.5, tone(if a.ok { 1 } else { 8 }));
    d.block(&[room * 0.72, room * 0.28], &[Row { cells: vec![cell(vec![span(a.note.as_str(), SANS, 7.5, MUTED)]), total], pad: 5.0, ..Default::default() }]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_and_breaks() {
        let s = |t: &str| vec![span(t, SANS, 10.0, 0)];
        let text = |l: &TextLine| l.2.iter().map(|p| p.1.text.as_str()).collect::<String>();
        let lines = wrap(&s("Αγορές εμπορευμάτων χονδρικής"), 80.0);
        assert!(lines.len() > 1 && lines.iter().all(|l| l.0 <= 80.0));
        assert_eq!(lines.iter().map(text).collect::<Vec<_>>().join(" "), "Αγορές εμπορευμάτων χονδρικής");
        // Λέξη πιο φαρδιά από τη στήλη: κόβεται, δεν χάνεται γράμμα.
        let lines = wrap(&s("ΤΔΑ-1234567890-1234567890"), 50.0);
        assert!(lines.len() > 1 && lines.iter().all(|l| l.0 <= 50.5));
        assert_eq!(lines.iter().map(text).collect::<String>(), "ΤΔΑ-1234567890-1234567890");
        // Στήλη στενότερη κι από ένα γράμμα: τελειώνει.
        assert_eq!(wrap(&s("ΑΒΓ"), 1.0).iter().map(text).collect::<String>(), "ΑΒΓ");
    }

    #[test]
    fn long_table_flows_over_pages() {
        let row = |t: String| Row { cells: vec![cell(vec![span(t, SANS, 10.0, 0)])], pad: 3.0, ..Default::default() };
        let mut d = Doc::new("δοκιμή", false);
        d.table(&[d.room()], &[row("Κεφαλίδα ⚠ ★".into())], &(0..100).map(|i| row(format!("γραμμή {i}"))).collect::<Vec<_>>());
        let shown = |p: &Vec<Op>| p.iter().filter(|o| matches!(o, Op::Text(..))).count();
        assert!(d.pages.len() == 3 && d.pages.iter().map(shown).sum::<usize>() >= 103);
        assert!(d.finish().unwrap().starts_with(b"%PDF"));
    }

    /// Όσοι κωδικοί κι αν υπάρχουν, κανένα ποσό δεν σπάει σε δύο γραμμές.
    #[test]
    fn many_codes_fit() {
        let cells = || slint::ModelRc::new(slint::VecModel::from(vec![slint::SharedString::from("1.234.567,89"); 16]));
        let column = |i| crate::AgreementColumn { code: format!("{}", 301 + i).into(), name: "Αγορές εσωτερικού".into(), tone: i % 9 };
        let a = Agreement {
            columns: slint::ModelRc::new(slint::VecModel::from((0..16).map(column).collect::<Vec<_>>())),
            rows: slint::ModelRc::new(slint::VecModel::from(vec![crate::AgreementRow { code: "E3_202_001".into(), name: "Αγορές".into(), cells: cells(), net: "1.234.567,89".into() }])),
            totals: cells(),
            net: "1.234.567,89".into(),
            total: "1.234.567,89".into(),
            ..Default::default()
        };
        let mut d = Doc::new("δοκιμή", true);
        agreement_table(&mut d, "Έξοδα", "εξόδων", 0, &a);
        let whole = d.pages[0].iter().filter(|o| matches!(o, Op::Text(_, _, s, ..) if s.text == "1.234.567,89")).count();
        assert_eq!((d.pages.len(), whole), (1, 34));
    }
}
