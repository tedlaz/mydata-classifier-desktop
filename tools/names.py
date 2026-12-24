"""Φτιάχνει το src/names.rs από τις λίστες κωδικών του mydata-classifier.

Από τον φάκελο του mydata-classifier:  uv run python ../mydata-classifier-desktop/tools/names.py
"""
import json, os, sys, tempfile
from pathlib import Path

os.environ["MYDATA_DATA_DIR"] = tempfile.mkdtemp()  # το import του app φτιάχνει βάση: όχι στην πραγματική
os.environ.setdefault("FLASK_SECRET", "test")
sys.path.insert(0, os.getcwd())
import app as A, classifications as C  # noqa: E401,E402
from mydata_client import PAYMENT_METHODS, VAT_CATEGORIES  # noqa: E402

tables = {
    "INVOICE_TYPES": C.INVOICE_TYPE_NAMES,
    "LABELS": A.XML_LABELS,
    "CLS_TYPES": {**C.EXPENSE_TYPES, **C.INCOME_TYPES, **{k: v for k, v in C.VAT_TYPES.items() if k}},
    "CLS_CATEGORIES": {**C.EXPENSE_CATEGORIES, **C.INCOME_CATEGORIES},
    "VAT_CATEGORIES": {**C.VAT_CATEGORY_RATES, **VAT_CATEGORIES},
    "PAYMENT_METHODS": PAYMENT_METHODS,
    "TAX_TYPES": C.TAX_TYPES,
    "WITHHELD": C.TAX_CATEGORIES["1"], "FEES": C.TAX_CATEGORIES["2"],
    "OTHER_TAXES": C.TAX_CATEGORIES["3"], "STAMP_DUTY": C.TAX_CATEGORIES["4"],
    "UNITS": A.XML_EXTRA_CODES["measurementUnit"], "EXEMPTIONS": A.XML_EXTRA_CODES["vatExemptionCategory"],
    "TRANSACTION_MODES": A.XML_EXTRA_CODES["transactionMode"], "MOVE_PURPOSES": A.XML_EXTRA_CODES["movePurpose"],
    "COUNTRIES": A.XML_EXTRA_CODES["country"], "CURRENCIES": A.XML_EXTRA_CODES["currency"],
    "VARIATIONS": A.XML_EXTRA_CODES["invoiceVariationType"],
}
s = lambda v: json.dumps(str(v), ensure_ascii=False)  # noqa: E731
out = ["//! Λίστες κωδικών ΑΑΔΕ. Παράγεται από το tools/names.py — μην το αλλάζεις με το χέρι.", "",
       "pub type Names = &'static [(&'static str, &'static str)];", ""]
for name, table in tables.items():
    out += [f"pub const {name}: Names = &[", *(f"    ({s(k)}, {s(v)})," for k, v in table.items()), "];"]
out += [f"pub const EU: &[&str] = &[{', '.join(s(c) for c in sorted(C.EU_COUNTRIES))}];", """
pub fn find(names: Names, code: &str) -> Option<&'static str> {
    names.iter().find(|(c, _)| *c == code).map(|(_, name)| *name)
}
"""]
(Path(__file__).resolve().parents[1] / "src/names.rs").write_text("\n".join(out), encoding="utf-8", newline="\n")
