"""myDATA λοιπά και Ανάλυση MARK: ίδια με το mydata-classifier, για κάθε εταιρεία, έτος, κατηγορία και MARK ενός backup.

Δεύτερο πέρασμα με συνθετικές εγγραφές σε κάθε κατηγορία. Σε προσωρινό φάκελο· το backup δεν αλλάζει. Πρώτα `cargo test --no-run`.
Από τον φάκελο του mydata-classifier:  uv run python ../mydata-classifier-desktop/tests/archive.py <backup.db> [<αντίγραφο με τις συνθετικές>]
"""
import json, os, shutil, sqlite3, subprocess, sys, tempfile  # noqa: E401
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8")
RUST = Path(__file__).resolve().parents[1]
tmp = Path(tempfile.mkdtemp(prefix="mydata-archive-"))
os.environ["MYDATA_DATA_DIR"] = str(tmp)
os.environ.setdefault("FLASK_SECRET", "test")
sys.path.insert(0, os.getcwd())
src = sqlite3.connect(f"file:{Path(sys.argv[1]).resolve().as_posix()}?mode=ro", uri=True)
with sqlite3.connect(tmp / "mydata.db") as c:
    src.backup(c)
c.close()
import app as A, db  # noqa: E401,E402
from mydata_client import archive_records, cls_record  # noqa: E402

db.init_db()
A.render_template = lambda _name, **ctx: ctx
with db.get_conn() as c:
    OWN = {r[0]: r[1] for r in c.execute("SELECT aade_vat_number, company_name FROM companies")}


def money(v):
    return f"{v:,.2f}".translate(str.maketrans(",.", ".,"))


def dmy(d):
    return "/".join((d or "")[:10].split("-")[::-1])


def kind_of(code):
    return f"{code} {A.INVOICE_TYPE_NAMES[code]}" if code in A.INVOICE_TYPE_NAMES else code or ""


def synthetic():
    """Από μία τουλάχιστον εγγραφή σε κάθε κατηγορία, και τα δύσκολα: διπλά στον κουβά, ακύρωση παραστατικού που λείπει."""
    with db.get_conn() as c:
        cid, own = c.execute("SELECT id, aade_vat_number FROM companies ORDER BY id LIMIT 1").fetchone()
        books = [r[0] for r in c.execute("SELECT mark FROM documents WHERE company_id = ? AND COALESCE(raw_xml, '') <> '' ORDER BY issue_date DESC LIMIT 3", [cid])]
        c.execute("UPDATE documents SET uid = 'U-BOOKS' WHERE company_id = ? AND mark = ?", [cid, books[0]])
        other, third = "900000001", "900000002"

    def inv(mark, kind="1.1", issuer=other, to=own, date="2026-03-10", uid="", extra="", gross=124):
        return (f"<invoice><uid>{uid or 'U' + str(mark)}</uid><mark>{mark}</mark>{extra}<issuer><vatNumber>{issuer}</vatNumber><country>GR</country><branch>0</branch></issuer>"
                f"<counterpart><vatNumber>{to}</vatNumber><country>GR</country><branch>0</branch></counterpart><invoiceHeader><series>Α</series><aa>{mark % 1000}</aa>"
                f"<issueDate>{date}</issueDate><invoiceType>{kind}</invoiceType>{'<correlatedInvoices>' + books[0] + '</correlatedInvoices>' if kind == '5.1' else ''}</invoiceHeader>"
                f"<paymentMethods><paymentMethodDetails><type>3</type><amount>{gross}</amount></paymentMethodDetails></paymentMethods><invoiceSummary>"
                f"<totalNetValue>{gross / 1.24:.2f}</totalNetValue><totalVatAmount>{gross - gross / 1.24:.2f}</totalVatAmount><totalGrossValue>{gross}</totalGrossValue></invoiceSummary></invoice>")

    def cls(mark, of, side="expenses", mode="", amount=100):
        s = side.capitalize()
        code, category = ("E3_102_001", "category2_1") if side == "expenses" else ("E3_561_001", "category1_1")
        details = "" if mode else (f"<invoices{s}ClassificationDetails><lineNumber>1</lineNumber><{side}ClassificationDetailData><classificationType>{code}</classificationType>"
                                   f"<classificationCategory>{category}</classificationCategory><amount>{amount}</amount></{side}ClassificationDetailData></invoices{s}ClassificationDetails>")
        return (f"<{side}InvoiceClassification><invoiceMark>{of}</invoiceMark><classificationMark>{mark}</classificationMark>"
                f"{f'<transactionMode>{mode}</transactionMode>' if mode else ''}{details}</{side}InvoiceClassification>")

    def cancel(mark, of, date):
        return f"<cancelledInvoice><invoiceMark>{of}</invoiceMark><cancellationMark>{mark}</cancellationMark><cancellationDate>{date}</cancellationDate></cancelledInvoice>"

    n = 400009000000000
    invoices = [inv(n + 1, extra=f"<cancelledByMark>{n + 2}</cancelledByMark>"), inv(n + 10, uid="U-BOOKS", gross=130), inv(n + 11, uid="U-TWICE"), inv(n + 12, uid="U-TWICE", gross=99, date="2025-11-02"),
                inv(n + 20, "13.1", own, third), inv(n + 30, "9.3", own, third), inv(n + 31, "9.3", other, own), inv(n + 40, "8.4", own, ""), inv(n + 41, "8.5", own, "", gross=20),
                inv(n + 50, "5.1", date="2025-06-30"), inv(n + 51, "11.1", own, ""), inv(n + 52)]
    submissions = [cls(n + 3, n + 1), cls(n + 4, n + 1, amount=50), cls(n + 60, books[1], mode="1"), cls(n + 61, books[1], mode="2"), cls(n + 62, books[1]), cls(n + 63, books[1], amount=80),
                   cls(n + 70, books[2], "income"), cls(n + 71, books[2], "income", amount=70), cls(n + 80, n + 999), cls(n + 81, n + 999, amount=60), cls(n + 82, n + 999, mode="1"),
                   cls(n + 90, n + 52), cls(n + 91, n + 52, amount=90)]
    cancels = [cancel(n + 2, n + 1, "2026-03-12"), cancel(n + 6, n + 998, "2025-12-30")]
    income = "".join(s for s in submissions if s.startswith("<income"))
    expense = "".join(s for s in submissions if s.startswith("<expenses"))
    page = (f'<RequestedDoc xmlns="http://www.aade.gr/myDATA/invoice/v1.0"><invoicesDoc>{"".join(invoices)}</invoicesDoc><cancelledInvoicesDoc>{"".join(cancels)}</cancelledInvoicesDoc>'
            f"<incomeClassificationsDoc>{income}</incomeClassificationsDoc><expensesClassificationsDoc>{expense}</expensesClassificationsDoc></RequestedDoc>")
    db.archive_sync(cid, archive_records(page.encode(), "RequestDocs"))


def tables(cat, year):
    """Οι γραμμές μιας κατηγορίας, όπως τις δείχνει ο πίνακας του _history_docs.html."""
    out, trees, page, pages = [], [], 1, 1
    while page <= pages:
        with A.app.test_request_context(f"/?cat={cat}&page={page}{f'&year={year}' if year else ''}"):
            ctx = A.reports_history_docs()
        pages, page, names = ctx["pages"], page + 1, ctx["names"]
        # Η επωνυμία της ίδιας της εταιρείας: το web δείχνει «—», εμείς το όνομά της.
        party = lambda v: [names.get(v) or OWN.get(v) or "—" if v else "", v or ""]  # noqa: E731
        plain = lambda r: [dmy(r["date"]), r["mark"], kind_of(r["invoice_type"]), *party(r["issuer_vat"]), *party(r["counterpart_vat"]), money(r["amount"]) if r["amount"] is not None else ""]  # noqa: E731
        for r in ctx["rows"]:
            if cat == "cancelled":
                tree = [plain(r["root"]) if r["root"] else ["—", r["mark"], "", "", "", "", "", ""]]
                tree += [[dmy(c["date"]) or "—", c["mark"], "", "", "", "", "", money(c["amount"]) if c["kind"] != "cancel" and c["amount"] is not None else ""] for c in r["children"]]
                trees.append(((r["root"]["date"] if r["root"] else max(c["date"] or "" for c in r["children"])) or "", tree))
            elif ctx["grouped"]:
                out.append([dmy(r["date"]), r["invoice_mark"], kind_of(r["ref_type"]), *party(r["ref_vat"]), "", "", str(r["n"])])
            else:
                out.append(plain(r))
    # Εδώ τα ακυρωμένα πάνε με την ημερομηνία του παραστατικού· στο web με της νεότερης εγγραφής τους.
    out += [line for _, tree in sorted(trees, key=lambda t: t[0], reverse=True) for line in tree]
    return [out, ctx["n"], money(ctx["total"])]


def leaves(tree):
    return [x for n in tree for x in (leaves(n["children"]) if n["children"] else [n])]


def web():
    out = {}
    with db.get_conn() as c:
        companies = [tuple(r) for r in c.execute("SELECT id, aade_vat_number FROM companies")]
        marks = {cid: [r[0] for r in c.execute("SELECT mark FROM mydata_archive WHERE company_id = ?1 UNION SELECT invoice_mark FROM mydata_archive WHERE company_id = ?1 AND invoice_mark IS NOT NULL", [cid])]
                 for cid, _ in companies}
    for cid, vat in companies:
        A.get_active_company = lambda vat=vat: {"AADE_VAT_NUMBER": vat}
        A._active_company_id = lambda cid=cid: cid
        with A.app.test_request_context("/"):
            years = A.reports_history()["years"]
        for year in (0, *years):
            with A.app.test_request_context(f"/?year={year}" if year else "/"):
                ctx = A.reports_history()
            out[f"cards {cid} {year}"] = [ctx["total"], [
                [c["label"], c["desc"], c["n"], c["n_docs"] or 0, money(c["amount"]) + " €" if c["amount"] else "",
                 "" if not c["first"] else dmy(c["first"]) if c["first"] == c["last"] else f"{dmy(c['first'])} – {dmy(c['last'])}"] for c in ctx["cats"]]]
            for i, cat in enumerate(A.HISTORY_CATEGORIES):
                out[f"table {cid} {year} {i}"] = tables(cat, year)
        for mark in marks[cid]:
            recs = db.mark_records(cid, mark)
            if not recs:
                out[f"mark {cid} {mark}"] = "missing"
                continue
            a = A._mark_analysis(cid, mark, recs)
            nodes = []
            for n in a["nodes"]:
                kind, f = A._HISTORY_KIND_LABELS[n["kind"]], n["facts"]
                nodes.append([n["mark"], kind if kind.startswith(n["rel"]) else f"{n['rel']} · {kind}", f"{kind_of(f['invoice_type'])} · {f['series'] or '—'} / {f['aa'] or '—'}" if f else "", n["status"]["label"], n["here"]])
            valid, differ = None, None
            if a["kind"] == "invoice" and recs[0]["src"] != "documents":
                item = db.archive_item(cid, "invoice", mark)
                if valid := db.uid_current(cid, item.get("uid"), mark):
                    mine, theirs = A._xml_tree(item["xml"]), A._xml_tree(valid["xml"])
                    A._xml_diff(theirs, mine)
                    A._xml_diff(mine, theirs)
                    valid, differ = str(valid["mark"]), [sorted(n["label"] for n in leaves(t) if n["diff"]) for t in (theirs, mine)]
            count = len(cls_record(recs[0]["xml"])["entries"]) if a["cls"] and recs[0]["xml"] else None
            out[f"mark {cid} {mark}"] = [A._HISTORY_KIND_LABELS[a["kind"]], a["status"]["label"], a["status"]["why"], a["inv_mark"], bool(a["doc"]), a["inv_missing"], nodes, valid, differ, count]
    return out


exe = max((RUST / "target/debug").rglob("mydata_desktop-*.exe"), key=lambda p: p.stat().st_mtime)
failed = False
for name in ("backup", "συνθετικές"):
    if name != "backup":
        synthetic()
        if len(sys.argv) > 2:
            with db.get_conn() as c, sqlite3.connect(sys.argv[2]) as to:
                c.backup(to)
    r = subprocess.run([exe, "compat_archive", "--ignored"], env=os.environ | {"COMPAT_OUT": str(tmp / "out.json")}, capture_output=True, text=True, encoding="utf-8")
    if "1 passed" not in r.stdout:
        sys.exit(r.stdout + r.stderr)
    ours, theirs = json.loads((tmp / "out.json").read_text("utf-8")), json.loads(json.dumps(web()))
    for v in ours.values():  # άλλη σειρά: εμείς μαζεύουμε στην αρχή όσα είναι έξω από ομάδα
        if len(v) == 10 and v[8]:
            v[8] = [sorted(x) for x in v[8]]
    bad = [k for k in sorted(ours.keys() | theirs.keys()) if ours.get(k) != theirs.get(k)]
    for k in bad[:5]:
        print(f"{k}\n  desktop: {json.dumps(ours.get(k), ensure_ascii=False)[:1500]}\n  web:     {json.dumps(theirs.get(k), ensure_ascii=False)[:1500]}")
    full = sorted({k.split()[-1] for k, v in theirs.items() if k.startswith("table ") and v[0]}, key=int)
    print(f"{name}: {len(theirs)} συγκρίσεις ({sum(k.startswith('mark') for k in theirs)} MARK, κατηγορίες με εγγραφές: {' '.join(full)}), {len(bad)} διαφορές")
    failed |= bool(bad)
shutil.rmtree(tmp, ignore_errors=True)
sys.exit(failed)
