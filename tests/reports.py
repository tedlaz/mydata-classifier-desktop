"""Συνοπτικό βιβλίο, Φ2 και Συμφωνία Φ2: ίδια ποσά με το mydata-classifier, για κάθε εταιρεία, έτος και περίοδο ενός backup.

Δεύτερο πέρασμα με τυχαία (σταθερά) πειραγμένα παραστατικά, για τις περιπτώσεις που το backup δεν έχει: πράξεις λήπτη,
εξαιρέσεις ΦΠΑ, άρθρο 46, απορρίψεις, αποθέματα. Σε προσωρινό φάκελο· το backup δεν αλλάζει. Πρώτα `cargo test --no-run`.
Από τον φάκελο του mydata-classifier:  uv run python ../mydata-classifier-desktop/tests/reports.py <backup.db>
"""
import json, os, random, re, shutil, sqlite3, subprocess, sys, tempfile
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8")
RUST = Path(__file__).resolve().parents[1]
tmp = Path(tempfile.mkdtemp(prefix="mydata-reports-"))
os.environ["MYDATA_DATA_DIR"] = str(tmp)
os.environ.setdefault("FLASK_SECRET", "test")
sys.path.insert(0, os.getcwd())
src = sqlite3.connect(f"file:{Path(sys.argv[1]).resolve().as_posix()}?mode=ro", uri=True)
with sqlite3.connect(tmp / "mydata.db") as c:
    src.backup(c)
c.close()
import app as A, db, vat_return  # noqa: E401,E402

db.init_db()


def scramble():
    rnd = random.Random(1)
    db.set_setting("tax_scales", json.dumps([dict(A._DEFAULT_TAX_SCALES[1], from_year=2025, prepay_sole=52.5)]))
    with db.get_conn() as c:
        c.execute("UPDATE companies SET entity_type = CASE id % 2 WHEN 0 THEN 'sole' ELSE 'legal' END, birth_year = 1996 + id")
        for r in [dict(r) for r in c.execute("SELECT * FROM documents ORDER BY id")]:
            lines, cls = json.loads(r["lines_json"] or "[]"), json.loads(r["cls_json"] or "[]")
            for ln in lines:
                if rnd.random() < .3:
                    ln["vat_category"] = rnd.choice(["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", None])
                if rnd.random() < .2:
                    ln["vat_amount"] = 0.0
            if len(lines) and rnd.random() < .3:  # δεύτερη γραμμή, με ίδιο ή άλλο αριθμό
                lines.append(dict(lines[0], line_number=rnd.choice([1, 2, 2]), net_value=round(rnd.uniform(-50, 500), 2)))
            for e in cls:
                if (e.get("type") or "").startswith("VAT_36"):
                    e["type"] = f"VAT_36{rnd.randint(1, 7)}"
                elif rnd.random() < .2:
                    e["category"] = rnd.choice(["category2_13", "category2_14", "category2_9", "category2_95", "category1_95", "category1_9", "category2_7", "category2_1"])
                elif rnd.random() < .05:
                    e["type"] = "E3_587"
                if rnd.random() < .2:
                    e["line"] = rnd.choice([1, 2, 3, None])
                if rnd.random() < .1:
                    e["amount"] = round(rnd.uniform(0, 300), 2)
            xml = r["raw_xml"] or ""
            if rnd.random() < .5:
                xml = re.sub(r"(<(?:\w+:)?vatExemptionCategory>)\d+", lambda m: m[1] + str(rnd.randint(1, 31)), xml)
                xml = re.sub(r"(<(?:\w+:)?country>)\w+", lambda m: m[1] + rnd.choice(["GR", "DE", "US"]), xml)
            c.execute("UPDATE documents SET lines_json = ?, cls_json = ?, raw_xml = z(?), vat_cash = ?, local_action = ?, invoice_type = ?, status = ?, "
                      "total_withheld = ?, total_fees = ? WHERE id = ?",
                      (json.dumps(lines), json.dumps(cls), xml, int(rnd.random() < .05), rnd.choice(["reject", "cancel"]) if rnd.random() < .05 else r["local_action"],
                       "5.1" if rnd.random() < .1 else r["invoice_type"], rnd.choice([r["status"]] * 5 + ["unclassified", "classified"]),
                       round(rnd.uniform(0, 9), 2), round(rnd.uniform(0, 9), 2), r["id"]))


def cell(m, e3, col):
    """Τα παραστατικά και τα ποσά ενός κελιού, όπως στο reports_vat_reconcile_docs."""
    pairs = ([p[:2] for p in vat_return.OUTPUT_RATES.values()] + list(vat_return.INPUT_CODES.values()) + [(vat_return.A46, vat_return.A46V)])
    tax_of, base_of = dict(pairs), {t: b for b, t in pairs}
    if col == "net":
        cols = m["base_cols"], [c for c in m["cols"] if c not in m["base_cols"]]
    elif col == vat_return.ND:
        cols = [], [col]
    else:
        cols = ([base_of[col]], [col]) if col in base_of else ([col], [tax_of[col]] if col in tax_of else [])
    docs, amounts = {}, []
    for i, cs in enumerate(cols):
        for (row, c), marks in m["docs"].items():
            if c in cs and e3 in ("*", row):
                for mark, v in marks.items():
                    docs.setdefault(mark, [0.0, 0.0])[i] += v
        vals = m["totals"] if e3 == "*" else next(r["vals"] for r in m["rows"] if r["e3"] == e3)
        amounts.append(round(sum(vals.get(c, 0.0) for c in cs), 2))
    return [{k: [round(x, 2) for x in v] for k, v in docs.items() if max(map(abs, v)) >= .005}, amounts]


def web():
    out = {}
    with db.get_conn() as c:
        companies = [r[0] for r in c.execute("SELECT DISTINCT company_id FROM documents")]
    for cid in companies:
        for y in map(int, db.document_years(cid)):
            for kind in ("income", "expense"):
                for unc, stock in ((False, True), (True, True), (False, False)):
                    t = A._yearly_totals(db.yearly_documents(cid, kind, A._yearly_statuses(kind, unc), str(y)), stock)
                    cols = ("net", *(k for k, _ in A.YEARLY_TABLE_COLS))
                    out[f"book {cid} {y} {kind} {str(unc).lower()} {str(stock).lower()}"] = [[t[m][k] for k in cols] for m in range(1, 13)]
            p = A._pl(*(db.yearly_documents(cid, k, A._yearly_statuses(k, False), str(y)) for k in ("income", "expense")))
            chk = A._stock_check(cid, str(y))
            out[f"profit {cid} {y}"] = [p[k] for k in ("inc_total", "opening_total", "purchases_total", "closing_total", "cogs", "exp_total", "depreciation", "assets_total", "profit")] + [chk["why"] if chk["unsure"] else ""]
            with db.get_conn() as c:  # μόνο ό,τι θέλει ο φόρος· τα κλειδιά μένουν κλειδωμένα
                co = dict(c.execute("SELECT entity_type, birth_year FROM companies WHERE id = ?", [cid]).fetchone())
            A.get_active_company = lambda co=co: co
            docs = {k: db.yearly_documents(cid, k, A._yearly_statuses(k, False), str(y)) for k in ("income", "expense")}
            sums = {k: A._yearly_totals(v, True).values() for k, v in docs.items()}
            t = A._year_tax(cid, y, p["profit"], round(sum(v["withheld"] for v in sums["income"]), 2))
            accounts = []
            for kind in ("income", "expense"):
                whole_year = [d for d in db.financial(db.period_documents(cid, kind, f"{y}-01-01", f"{y}-12-31")) if d["status"] in A._yearly_statuses(kind, False)]
                for g in A._e3_breakdown(docs[kind]):
                    part = {}
                    for d in whole_year:  # όπως στο reports_yearly_e3_docs
                        hits = [e.get("amount") or 0 for e in json.loads(d["cls_json"] or "[]") if not (e.get("type") or "").startswith("VAT_") and ((e.get("type") or ""), (e.get("category") or "")) == (g["type"], g["category"])]
                        if hits:
                            part[d["mark"]] = round((-1 if d["invoice_type"] in A.CREDIT_INVOICE_TYPES else 1) * sum(hits), 2)
                    accounts.append([kind == "income", g["type"], g["category"], g["amount"], g["count"], g["type_label"], g["category_label"], part])
            out[f"e3 {cid} {y}"] = [accounts, [p["nd_vat"][k] for k in ("total", "in_e3", "out_e3")], [round(sum(v["net"] for v in sums[k]), 2) for k in ("income", "expense")],
                                    p["gross"], [t[k] for k in ("profit", "tax", "withheld", "prev_prepay", "prepay", "prepay_rate", "due", "sole", "regime_year")]]
            for per in "mq":
                for n in range(1, 13 if per == "m" else 5):
                    a, b = A._vat_bounds(y, per, n)
                    r = vat_return.compute(*(db.period_documents(cid, k, a, b) for k in ("income", "expense")), *A._vat_auto_carry(cid, y, per, n))
                    out[f"f2 {cid} {y} {str(per == 'q').lower()} {n}"] = [r["codes"], r["invoiced_vat"]]
                    for kind, m in vat_return.reconcile(*(db.period_documents(cid, k, a, b) for k in ("income", "expense"))).items():
                        parts = {f"{e} {c}": cell(m, e, c) for e in [*(r["e3"] for r in m["rows"]), "*"] for c in [*m["cols"], "net"]}
                        rows = [[r["e3"], [r["vals"][c] for c in m["cols"]], r["net"]] for r in m["rows"]]
                        out[f"agree {cid} {y} {str(per == 'q').lower()} {n} {kind}"] = [m["cols"], rows, [m["totals"][c] for c in m["cols"]], m["net"], m["total"], m["ok"], parts]
    return out


def flat(v):
    if isinstance(v, dict):
        return {k: flat(x) for k, x in v.items() if x}
    return [flat(x) for x in v] if isinstance(v, list) else v if isinstance(v, str) else v + 0.0


exe = max((RUST / "target/debug").rglob("mydata_desktop-*.exe"), key=lambda p: p.stat().st_mtime)
failed = False
for name in ("backup", "πειραγμένα"):
    if name != "backup":
        scramble()
        A._VAT_CARRY_CACHE.clear()
    r = subprocess.run([exe, "compat_reports", "--ignored"], env=os.environ | {"COMPAT_OUT": str(tmp / "out.json")}, capture_output=True, text=True, encoding="utf-8")
    if "1 passed" not in r.stdout:
        sys.exit(r.stdout + r.stderr)
    a, b = web(), json.loads((tmp / "out.json").read_text(encoding="utf-8"))
    diff = [k for k in a.keys() | b.keys() if k not in a or k not in b or flat(a[k]) != flat(b[k])]
    used = sorted({c for k, v in a.items() if k.startswith("f2") for c, x in v[0].items() if x})
    cols = sorted({c for k, v in a.items() if k.startswith("agree") for c in v[0]})
    pl = [v for k, v in a.items() if k.startswith("profit")]
    print(f"{name}: κέρδη: {len(pl)}, με αποσβέσεις {sum(bool(v[6]) for v in pl)}, με πάγια {sum(bool(v[7]) for v in pl)}, επισφαλή {sum(bool(v[9]) for v in pl)}")
    e3 = [v for k, v in a.items() if k.startswith("e3 ")]
    print(f"{name}: αναλύσεις Ε3: {len(e3)}, λογαριασμοί {sum(len(v[0]) for v in e3)}, με φόρο {sum(bool(v[4][1]) for v in e3)}, ατομικές {sum(v[4][7] for v in e3)}, με ΦΠΑ μη εκπ. {sum(bool(v[1][0]) for v in e3)}")
    print(f"{name}: στήλες συμφωνίας: {' '.join(cols)}, κελιά: {sum(len(v[6]) for k, v in a.items() if k.startswith('agree'))}")
    print(f"{name}: {len(a)} αναφορές, κωδικοί με ποσά: {' '.join(used)} →", "ΙΔΙΑ" if not diff else f"{len(diff)} ΔΙΑΦΟΡΕΤΙΚΕΣ")
    for k in sorted(diff)[:5]:
        x, y = flat(a.get(k, [])), flat(b.get(k, []))
        print("  ", k, *([{c: (x[0].get(c), y[0].get(c)) for c in x[0].keys() | y[0].keys() if x[0].get(c) != y[0].get(c)}] if k.startswith("f2") and x and y else
                         [[(i, p, q) for i, (p, q) in enumerate(zip(x, y)) if p != q][:2]]))
    failed |= bool(diff)
shutil.rmtree(tmp, ignore_errors=True)
sys.exit(failed)
