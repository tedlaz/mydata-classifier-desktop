//! Συναλλασσόμενοι κατά ΑΦΜ: λιανικής, εσωτερικού, ενδοκοινοτικοί ή εξωτερικού, και η επωνυμία τους από το VIES ή,
//! για ελληνικά ΑΦΜ που δεν υπάρχουν εκεί, από το Μητρώο της ΑΑΔΕ (RgWsPublic2) με τους ειδικούς κωδικούς της εταιρείας.

use std::collections::HashMap;

use roxmltree::Document;
use rusqlite::{Connection, params};

use crate::db::{Result, sql};
use crate::mydata::agent;

const EU: [&str; 26] = [
    "AT", "BE", "BG", "CY", "CZ", "DE", "DK", "EE", "ES", "FI", "FR", "HR", "HU", "IE", "IT", "LT", "LU", "LV", "MT", "NL", "PL", "PT", "RO", "SE", "SI", "SK",
];

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// Χωρίς ΑΦΜ, ή 000000000.
    Retail,
    Domestic,
    /// Κωδικός χώρας· κενός αν δεν τον γράφει κανένα παραστατικό.
    Eu(String),
    Abroad(String),
}

impl Place {
    /// Όπως στη λίστα του φίλτρου: 1 λιανικής, 2 εσωτερικού, 3 ενδοκοινοτικός, 4 εξωτερικού.
    pub fn code(&self) -> i32 {
        match self { Place::Retail => 1, Place::Domestic => 2, Place::Eu(_) => 3, Place::Abroad(_) => 4 }
    }

    pub fn label(&self) -> String {
        match self {
            Place::Retail => "Λιανικής".into(),
            Place::Domestic => "Εσωτερικού".into(),
            Place::Eu(c) if c.is_empty() => "Ενδοκοινοτικός".into(),
            Place::Eu(c) => format!("Ενδοκοιν. {c}"),
            Place::Abroad(c) => format!("Εξωτερικού {c}").trim_end().into(),
        }
    }

    /// Χώρα για το VIES.
    fn vies(&self) -> Option<&str> {
        match self { Place::Domestic => Some("EL"), Place::Eu(c) if !c.is_empty() => Some(c), _ => None }
    }

    pub fn searchable(&self) -> bool {
        self.vies().is_some()
    }
}

/// Κενό ή 000000000.
pub fn none(vat: &str) -> bool {
    vat.trim_matches('0').is_empty()
}

/// Ελληνικό ΑΦΜ, με το ψηφίο ελέγχου.
fn greek(vat: &str) -> bool {
    let d: Vec<u32> = vat.chars().filter_map(|c| c.to_digit(10)).collect();
    vat.len() == 9 && d.len() == 9 && (0..8).map(|i| d[i] << (8 - i)).sum::<u32>() % 11 % 10 == d[8]
}

/// `country`: η χώρα του παραστατικού. `kind`: ο τύπος του, για όσα δεν τη γράφουν.
fn place(vat: &str, country: &str, kind: &str) -> Place {
    if none(vat) {
        return Place::Retail;
    }
    let of = |c: &str| match c {
        "GR" | "EL" => Place::Domestic,
        c if EU.contains(&c) => Place::Eu(c.into()),
        c => Place::Abroad(c.into()),
    };
    let country = country.trim().to_uppercase();
    if !country.is_empty() {
        return of(&country);
    }
    let prefix = vat.get(..2).unwrap_or_default().to_uppercase();
    if EU.contains(&prefix.as_str()) || prefix == "EL" {
        return of(&prefix);
    }
    match kind {
        "1.2" | "2.2" | "14.1" | "14.3" => Place::Eu(String::new()),
        "1.3" | "2.3" | "14.2" | "14.4" => Place::Abroad(String::new()),
        _ if vat.len() == 9 && vat.bytes().all(|b| b.is_ascii_digit()) => Place::Domestic,
        _ => Place::Abroad(String::new()),
    }
}

/// Για ΑΦΜ που δεν είναι στο `places` (μόνο πληρωμές, κανένα παραστατικό).
pub fn of(places: &HashMap<String, Place>, vat: &str) -> Place {
    places.get(vat).cloned().unwrap_or_else(|| place(vat, "", ""))
}

/// Κάθε ΑΦΜ των βιβλίων. XML ανοίγει μόνο για όσα μπορεί να είναι ξένα: ένα παραστατικό το καθένα.
pub fn places(conn: &Connection, company: i64) -> Result<HashMap<String, Place>> {
    let rows: Vec<(String, String, i64)> = conn
        .prepare(
            "SELECT counterparty_vat, CASE WHEN invoice_type IN ('1.2', '1.3', '2.2', '2.3', '14.1', '14.2', '14.3', '14.4') THEN invoice_type ELSE '' END, \
             MAX(id) FROM documents WHERE company_id = ? AND counterparty_vat <> '' GROUP BY 1, 2 ORDER BY 2, 3",
        )
        .and_then(|mut s| s.query_map([company], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
        .map_err(sql)?;
    let mut places = HashMap::new();
    // Οι διασυνοριακοί τύποι είναι τελευταίοι, ώστε να υπερισχύουν.
    for (vat, kind, id) in rows {
        let country = if none(&vat) || (kind.is_empty() && greek(&vat)) {
            String::new()
        } else {
            let xml: String = conn.query_row("SELECT COALESCE(unz(raw_xml), '') FROM documents WHERE id = ?", params![id], |r| r.get(0)).map_err(sql)?;
            country(&xml, &vat)
        };
        let place = place(&vat, &country, &kind);
        places.insert(vat, place);
    }
    Ok(places)
}

/// Η χώρα εκδότη ή λήπτη με αυτό το ΑΦΜ (στις αυτοτιμολογήσεις 14.x ο προμηθευτής είναι ο λήπτης).
fn country(xml: &str, vat: &str) -> String {
    let Ok(doc) = Document::parse(xml) else { return String::new() };
    let child = |n: roxmltree::Node, tag: &str| n.children().find(|c| c.tag_name().name() == tag).and_then(|c| c.text()).unwrap_or_default().trim().to_string();
    doc.descendants()
        .filter(|n| ["issuer", "counterpart"].contains(&n.tag_name().name()))
        .find(|n| child(*n, "vatNumber") == vat)
        .map(|n| child(n, "country"))
        .unwrap_or_default()
}

/// Ειδικοί κωδικοί του Μητρώου ΑΑΔΕ, όχι κρυπτογραφημένοι.
pub type Codes = (String, String);

/// Όπως το γράφει το VIES («επωνυμία||διακριτικός τίτλος»). None: δεν υπάρχει εκεί, ή η χώρα δεν δίνει επωνυμίες.
fn vies(vat: &str, country: &str) -> Result<Option<String>> {
    let number: String = vat.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase();
    let number = number.strip_prefix(country).unwrap_or(&number);
    let url = format!("https://ec.europa.eu/taxation_customs/vies/rest-api/ms/{country}/vat/{number}");
    let failed = |e: String| format!("Το VIES δεν απάντησε ({e}).");
    let mut resp = agent(15).get(&url).header("Accept", "application/json").call().map_err(|e| failed(e.to_string()))?;
    if resp.status().as_u16() != 200 {
        return Err(failed(format!("HTTP {}", resp.status().as_u16())));
    }
    let json: serde_json::Value = resp.body_mut().read_json().map_err(|e| failed(e.to_string()))?;
    let name = json["name"].as_str().unwrap_or_default().trim();
    if name.is_empty() && json["userError"].as_str().is_some_and(|e| !["VALID", "INVALID"].contains(&e)) {
        return Err(failed(json["userError"].as_str().unwrap_or_default().into())); // π.χ. MS_UNAVAILABLE
    }
    Ok(vies_name(name))
}

/// Σκέτος διακριτικός τίτλος («||τίτλος») δεν είναι επωνυμία.
fn vies_name(name: &str) -> Option<String> {
    (!["", "---"].contains(&name.split("||").next().unwrap_or_default().trim())).then(|| name.to_string())
}

/// SOAP 1.2, όπως στο gsis.py του mydata-classifier.
fn envelope(vat: &str, (user, password): &Codes) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<env:Envelope xmlns:env=\"http://www.w3.org/2003/05/soap-envelope\" \
xmlns:ns1=\"http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd\" \
xmlns:ns2=\"http://rgwspublic2/RgWsPublic2Service\" xmlns:ns3=\"http://rgwspublic2/RgWsPublic2\">\
<env:Header><ns1:Security><ns1:UsernameToken><ns1:Username>{}</ns1:Username><ns1:Password>{}</ns1:Password></ns1:UsernameToken></ns1:Security></env:Header>\
<env:Body><ns2:rgWsPublic2AfmMethod><ns2:INPUT_REC><ns3:afm_called_by/><ns3:afm_called_for>{}</ns3:afm_called_for></ns2:INPUT_REC></ns2:rgWsPublic2AfmMethod></env:Body>\
</env:Envelope>",
        esc(user), esc(password), esc(vat.trim_start_matches(|c: char| c.is_ascii_alphabetic())) // «EL094019245»
    )
}

/// Σφάλμα του Μητρώου· `stop`: αφορά τους κωδικούς ή την υπηρεσία, όχι το ΑΦΜ, άρα δεν έχει νόημα και για τα επόμενα.
#[derive(Debug, PartialEq)]
struct Refused {
    message: String,
    stop: bool,
}

fn registry(vat: &str, codes: &Codes) -> std::result::Result<String, Refused> {
    let down = |e: String| Refused { message: format!("Το Μητρώο ΑΑΔΕ δεν απάντησε ({e})."), stop: true };
    let mut resp = agent(15)
        .post("https://www1.gsis.gr/wsaade/RgWsPublic2/RgWsPublic2")
        .header("Content-Type", "application/soap+xml; charset=utf-8")
        .send(envelope(vat, codes))
        .map_err(|e| down(e.to_string()))?;
    if resp.status().as_u16() != 200 {
        return Err(down(format!("HTTP {}", resp.status().as_u16())));
    }
    registry_name(&resp.body_mut().read_to_string().map_err(|e| down(e.to_string()))?)
}

fn registry_name(xml: &str) -> std::result::Result<String, Refused> {
    let doc = Document::parse(xml).map_err(|_| Refused { message: "Μη αναγνώσιμη απάντηση του Μητρώου ΑΑΔΕ.".into(), stop: true })?;
    let get = |tag: &str| doc.descendants().find(|n| n.tag_name().name() == tag).and_then(|n| n.text()).unwrap_or_default().trim().to_string();
    let (code, name) = (get("error_code"), get("onomasia"));
    if !code.is_empty() {
        let descr = get("error_descr");
        let message = format!("Μητρώο ΑΑΔΕ: {} ({code})", if descr.is_empty() { "σφάλμα" } else { &descr });
        return Err(Refused { message, stop: code.contains("USERNAME") || code.contains("TOKEN") });
    }
    if name.is_empty() { Err(Refused { message: "Το Μητρώο ΑΑΔΕ δεν έδωσε επωνυμία.".into(), stop: false }) } else { Ok(name) }
}

/// Η επίσημη επωνυμία ενός ΑΦΜ: πρώτα από το VIES και, μόνο αν δεν τη δώσει, από το Μητρώο.
pub fn lookup(vat: &str, place: &Place, codes: Option<&Codes>) -> Result<String> {
    lookup_in(vat, place, codes, vies, registry)
}

type Vies = fn(&str, &str) -> Result<Option<String>>;
type Registry = fn(&str, &Codes) -> std::result::Result<String, Refused>;

fn lookup_in(vat: &str, place: &Place, codes: Option<&Codes>, vies: Vies, registry: Registry) -> Result<String> {
    let country = place.vies().ok_or("Αναζήτηση γίνεται μόνο για ΑΦΜ χωρών της ΕΕ.")?;
    let found = vies(vat, country);
    if let Ok(Some(name)) = &found {
        return Ok(name.split("||").next().unwrap_or_default().trim().into());
    }
    if *place == Place::Domestic && let Some(codes) = codes {
        return registry(vat, codes).map_err(|e| e.message);
    }
    found?;
    Err(match place {
        Place::Domestic => "Δεν βρέθηκε στο VIES. Για αναζήτηση και στο Μητρώο ΑΑΔΕ βάλε τους ειδικούς κωδικούς στις Ρυθμίσεις.",
        _ => "Το VIES δεν έδωσε επωνυμία. Κάποιες χώρες (π.χ. Γερμανία, Ισπανία) δεν τη δημοσιεύουν.",
    }.into())
}

/// Επωνυμίες για όσα λείπουν, με την ίδια σειρά (το myDATA δεν δίνει των ελληνικών ΑΦΜ). Βοηθητικό: ό,τι δεν βρεθεί απλώς λείπει, και
/// μόνο πρόβλημα με τους κωδικούς ή την υπηρεσία της ΑΑΔΕ επιστρέφεται ως μήνυμα.
pub fn names(missing: &[(String, Place)], codes: Option<&Codes>) -> (Vec<(String, String)>, Option<String>) {
    names_in(missing, codes, vies, registry)
}

fn names_in(missing: &[(String, Place)], codes: Option<&Codes>, vies: Vies, registry: Registry) -> (Vec<(String, String)>, Option<String>) {
    let find = |(vat, place): &(String, Place)| Some((vat.clone(), vies(vat, place.vies()?).ok()??));
    let mut found: Vec<(String, String)> = std::thread::scope(|s| {
        let workers: Vec<_> = missing
            .chunks(missing.len().div_ceil(8).max(1))
            .map(|chunk| s.spawn(move || chunk.iter().filter_map(find).collect::<Vec<_>>()))
            .collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
    });
    let Some(codes) = codes else { return (found, None) };
    // ponytail: ένα ένα, ώστε λάθος κωδικοί να σταματούν στην πρώτη άρνηση· παράλληλα αν μια αρχική λήψη αργεί.
    let rest = missing.iter().filter(|(vat, place)| *place == Place::Domestic && !found.iter().any(|(v, _)| v == vat)).collect::<Vec<_>>();
    for (vat, _) in rest {
        match registry(vat, codes) {
            Ok(name) => found.push((vat.clone(), name)),
            Err(e) if e.stop => return (found, Some(e.message)),
            Err(_) => {}
        }
    }
    (found, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    #[test]
    fn where_parties_are() {
        assert!(greek("094019245") && !greek("094019246") && !greek("DE1234567"));
        let is = |vat: &str, country: &str, kind: &str| place(vat, country, kind);
        assert_eq!(is("", "", ""), Place::Retail);
        assert_eq!(is("000000000", "GR", "11.1"), Place::Retail);
        assert_eq!(is("094019245", "", ""), Place::Domestic);
        assert_eq!(is("123456789", "DE", "1.2"), Place::Eu("DE".into()));
        assert_eq!(is("EL094019245", "", ""), Place::Domestic);
        assert_eq!(is("IE6388047V", "", ""), Place::Eu("IE".into()));
        assert_eq!(is("123456789", "", "14.1"), Place::Eu("".into()));
        assert_eq!(is("123456789", "US", "14.4"), Place::Abroad("US".into()));
        assert_eq!(is("CHE123", "", ""), Place::Abroad("".into()));
    }

    #[test]
    fn countries_come_from_the_documents() {
        let conn = db::memory();
        let id = db::save_company(&conn, &db::Company { name: "Δ".into(), ..Default::default() }).unwrap();
        let add = |mark: &str, kind: &str, typ: &str, vat: &str, xml: &str| {
            conn.execute(
                "INSERT INTO documents (company_id, mark, kind, invoice_type, counterparty_vat, raw_xml) VALUES (?, ?, ?, ?, ?, z(?))",
                params![id, mark, kind, typ, vat, xml],
            ).unwrap();
        };
        // Αυτοτιμολόγηση: ο προμηθευτής είναι ο λήπτης.
        add("1", "expense", "14.3", "6388047V", "<i><issuer><vatNumber>1</vatNumber><country>GR</country></issuer><counterpart><vatNumber>6388047V</vatNumber><country>IE</country></counterpart></i>");
        add("2", "income", "1.1", "094019245", "<i/>");
        add("3", "income", "11.1", "000000000", "<i/>");
        add("4", "expense", "14.4", "998877", "<i><issuer><vatNumber>998877</vatNumber><country>US</country></issuer></i>");
        let places = places(&conn, id).unwrap();
        let labels: Vec<_> = ["6388047V", "094019245", "000000000", "998877"].iter().map(|v| of(&places, v).label()).collect();
        assert_eq!(labels, ["Ενδοκοιν. IE", "Εσωτερικού", "Λιανικής", "Εξωτερικού US"]);
        // Για αναζήτηση: μόνο εσωτερικού και ενδοκοινοτικοί χωρίς επωνυμία.
        let company = db::Company { id, vat: "1".into(), ..Default::default() };
        let mut missing = db::nameless(&conn, &company).unwrap();
        missing.sort();
        assert_eq!(missing, [("094019245".to_string(), Place::Domestic), ("6388047V".into(), Place::Eu("IE".into()))]);
    }

    #[test]
    fn registry_answers() {
        let wrap = |s: &str| format!("<e:Envelope xmlns:e=\"e\"><e:Body><r xmlns=\"x\">{s}</r></e:Body></e:Envelope>");
        assert_eq!(registry_name(&wrap("<error_rec><error_code/></error_rec><onomasia>Α &amp; Β ΑΕ </onomasia>")).unwrap(), "Α & Β ΑΕ");
        let refused = |code: &str| registry_name(&wrap(&format!("<error_code>{code}</error_code><error_descr>Όχι</error_descr>"))).unwrap_err();
        assert_eq!(refused("RG_WS_PUBLIC_TOKEN_USERNAME_NOT_AUTHENTICATED").message, "Μητρώο ΑΑΔΕ: Όχι (RG_WS_PUBLIC_TOKEN_USERNAME_NOT_AUTHENTICATED)");
        assert!(refused("RG_WS_PUBLIC_TOKEN_USERNAME_NOT_AUTHENTICATED").stop && !refused("RG_WS_PUBLIC_WRONG_AFM").stop);
        let sent = envelope("094019245", &("u&".into(), "<p>".into()));
        let doc = Document::parse(&sent).unwrap();
        let get = |tag: &str| doc.descendants().find(|n| n.tag_name().name() == tag).unwrap().text().unwrap().to_string();
        assert_eq!((get("Username"), get("Password"), get("afm_called_for")), ("u&".into(), "<p>".into(), "094019245".into()));
    }

    #[test]
    fn vies_first_then_registry() {
        // 1: το ξέρει το VIES. 2: δεν το ξέρει. 3: το VIES δεν απαντά. Για το 1 το Μητρώο δεν πρέπει να ερωτηθεί ποτέ.
        let vies: Vies = |vat, _| match vat { "1" => Ok(Some("VIES||Τ".into())), "2" | "IE2" => Ok(None), _ => Err("κάτω".into()) };
        let registry: Registry = |vat, _| if ["2", "3"].contains(&vat) { Ok("ΑΑΔΕ".into()) } else { panic!("Μητρώο για {vat}") };
        let codes = ("u".to_string(), "p".to_string());
        let one = |vat: &str, place: Place, codes| lookup_in(vat, &place, codes, vies, registry);
        assert_eq!(["1", "2", "3"].map(|v| one(v, Place::Domestic, Some(&codes)).unwrap()), ["VIES", "ΑΑΔΕ", "ΑΑΔΕ"]);
        assert!(one("2", Place::Domestic, None).is_err() && one("IE2", Place::Eu("IE".into()), Some(&codes)).is_err());
        let missing = [("1".to_string(), Place::Domestic), ("2".into(), Place::Domestic), ("3".into(), Place::Domestic), ("IE2".into(), Place::Eu("IE".into()))];
        let own = |v: &str, n: &str| (v.to_string(), n.to_string());
        assert_eq!(names_in(&missing, Some(&codes), vies, registry), (vec![own("1", "VIES||Τ"), own("2", "ΑΑΔΕ"), own("3", "ΑΑΔΕ")], None));
        assert_eq!(names_in(&missing, None, vies, registry), (vec![own("1", "VIES||Τ")], None));
        assert!(vies_name("||Τ").is_none() && vies_name("---").is_none() && vies_name("Α||").is_some());
        assert!(envelope("EL094019245", &codes).contains(">094019245<"));
    }

    /// `cargo test vies_live -- --ignored`: δημόσιο ΑΦΜ (ΟΤΕ), χωρίς κωδικούς.
    #[test]
    #[ignore = "δίκτυο"]
    fn vies_live() {
        assert!(!lookup("094019245", &Place::Domestic, None).unwrap().is_empty());
        assert!(names(&[("6388047V".into(), Place::Eu("IE".into()))], None).0[0].1.to_uppercase().contains("GOOGLE"));
    }
}
