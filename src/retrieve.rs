//! Ανάκτηση: αρχική λήψη, νέα από το τελευταίο MARK, παλαιότερη περίοδος (μεταφορά των _fetch_new / sync_run του app.py).
//! Αμετάβλητο: το βιβλίο έχει ΟΛΑ τα παραστατικά με έκδοση ≥ «Αρχή» και MARK ≤ W. Αρχή και W είναι κοινά με το mydata-classifier.

use chrono::NaiveDate;
use rusqlite::Connection;

use crate::db::{self, Company, Stored};
use crate::mydata::{self, Endpoint, Kind, Result, Span};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Job {
    /// Από την ημερομηνία έως σήμερα· ορίζει Αρχή και W.
    First(NaiveDate),
    /// Ό,τι ανέβηκε μετά το W, όποια κι αν είναι η ημερομηνία έκδοσης.
    New,
    /// Έκδοση στο διάστημα· δεν αλλάζει Αρχή και W.
    Period(NaiveDate, NaiveDate),
}

pub fn run(
    conn: &mut Connection,
    company: &Company,
    job: Job,
    today: NaiveDate,
    mut get: impl FnMut(Endpoint, &[(&str, String)]) -> Result<String>,
) -> Result<Stored> {
    let span = match job {
        Job::First(start) => Span::Period(start, today, None),
        Job::Period(from, to) => Span::Period(from, to, None),
        Job::New => {
            let (income, expense) = (db::marks(conn, company.id, Kind::Income)?, db::marks(conn, company.id, Kind::Expense)?);
            if !income.ready() || !expense.ready() {
                return Err("Χρειάζεται πρώτα αρχική λήψη.".into());
            }
            // Κοινό ερώτημα για τα δύο βιβλία, από το μικρότερο W: ξανάρχονται μόνο όσα ήδη έχουμε.
            Span::After { transmitted: income.transmitted.min(expense.transmitted), received: expense.received }
        }
    };
    let mut fetched = vec![mydata::fetch(&mut get, &company.vat, span, today)?];
    if job == Job::New {
        // Χαρακτηρισμοί παλιών τοπικών παραστατικών που δεν ήρθαν μαζί: ανάκτηση του διαστήματός τους.
        for kind in [Kind::Income, Kind::Expense] {
            if let Some((from, to)) = db::reclassified(conn, company.id, kind, &fetched[0])? {
                fetched.push(mydata::fetch(&mut get, &company.vat, Span::Period(from, to, Some(kind)), today)?);
            }
        }
    }
    db::store(conn, company.id, job, today, &fetched)
}
