"""Συμβατότητα βάσης: ίδιες απαντήσεις myDATA → ίδιες εγγραφές από το mydata-classifier και από αυτή την εφαρμογή.

Οι απαντήσεις φτιάχνονται από τα XML ενός backup. Όλα σε προσωρινό φάκελο, χωρίς δίκτυο· το backup δεν αλλάζει.
Από τον φάκελο του mydata-classifier:  uv run python ../mydata-classifier-desktop/tests/compat.py <backup.db> [company_id]
"""
import json, os, re, shutil, sqlite3, subprocess, sys, tempfile
import xml.etree.ElementTree as ET
from datetime import date
from pathlib import Path
from types import SimpleNamespace as NS

sys.stdout.reconfigure(encoding="utf-8")
RUST = Path(__file__).resolve().parents[1]
tmp = Path(tempfile.mkdtemp(prefix="mydata-compat-"))
web, rust, pages = tmp / "web", tmp / "rust", tmp / "pages"
for d in (web, rust, pages):
    d.mkdir()
os.environ["MYDATA_DATA_DIR"] = str(web)
os.environ.setdefault("FLASK_SECRET", "test")
sys.path.insert(0, os.getcwd())
import app as A, auth, db, gsis, vies  # noqa: E401,E402
from flask import get_flashed_messages  # noqa: E402
from mydata_client import MyDataClient, archive_records  # noqa: E402

vies.lookup_name = gsis.lookup_name = lambda *a, **k: None
A._classify_zero_docs = lambda *a: 0  # τοπικός χαρακτηρισμός: δουλειά μόνο του mydata-classifier
FROM, TO, START = "2000-01-01", "2099-12-31", "2025-06-01"
src = sqlite3.connect(f"file:{Path(sys.argv[1]).resolve().as_posix()}?mode=ro", uri=True)
src.execute("PRAGMA query_only = 1")


def reset(baseline):
    """Η βάση του web: κενή ή αντίγραφο του backup."""
    for f in web.glob("mydata.db*"):
        f.unlink()
    with sqlite3.connect(web / "mydata.db") as c:
        if baseline:
            src.backup(c)
    c.close()
    db.init_db()


def rows(conn, q, *p):
    return [dict(r) for r in conn.execute(q, p)]


def make_pages(cid, own):
    """Σελίδες RequestDocs / RequestTransmittedDocs / E3 / ΦΠΑ από ό,τι έχει το backup για την εταιρεία."""
    with db.get_conn() as c:
        docs = rows(c, "SELECT * FROM documents WHERE company_id = ? ORDER BY mark", cid)
        arch = rows(c, "SELECT * FROM mydata_archive WHERE company_id = ? ORDER BY mark", cid)
    body = {ep: {k: [] for k in ("invoice", "expenses_cls", "income_cls", "cancel")} for ep in ("RequestDocs", "RequestTransmittedDocs")}
    e3, vat = [], []
    for d in docs:
        ours = d["kind"] == "income" or d["is_self_issued"]
        if d["raw_xml"]:
            body["RequestTransmittedDocs" if ours else "RequestDocs"]["invoice"].append(d["raw_xml"])
        if d["cls_xml"]:
            body["RequestTransmittedDocs"]["income_cls" if "incomeInvoiceClassification" in d["cls_xml"] else "expenses_cls"].append(d["cls_xml"])
        elif d["kind"] == "expense" and d["status"] == "confirmed":
            for e in json.loads(d["cls_json"] or "[]"):
                if (e.get("type") or "").startswith("VAT_36"):
                    vat.append(f"<i><Mark>{d['mark']}</Mark><Vat{e['type'][4:]}>{e.get('amount')}</Vat{e['type'][4:]}><Vat381>1</Vat381></i>")
                elif e.get("category"):
                    e3.append(f"<i><V_Mark>{d['mark']}</V_Mark><V_Class_Category>{e['category']}</V_Class_Category>"
                              f"<V_Class_Type>{e.get('type') or ''}</V_Class_Type><V_Class_Value>{e.get('amount')}</V_Class_Value></i>" * 2)
    for a in arch:
        body[a["endpoint"] or "RequestDocs"][a["kind"]].append(a["xml"])
    wrap = {"invoice": "invoicesDoc", "expenses_cls": "expensesClassificationsDoc", "income_cls": "incomeClassificationsDoc", "cancel": "cancelledInvoicesDoc"}
    for ep, kinds in body.items():
        inner = "".join(f"<{wrap[k]}>{''.join(x)}</{wrap[k]}>" for k, x in kinds.items())
        (pages / f"{ep}.xml").write_text(f'<RequestedDoc xmlns="http://www.aade.gr/myDATA/invoice/v1.0">{inner}</RequestedDoc>', encoding="utf-8")
    (pages / "RequestE3Info.xml").write_text(f"<R>{''.join(e3)}<i><V_Mark>1</V_Mark><V_Class_Category>ΜΗ ΧΑΡΑΚΤΗΡΙΣΜΕΝΑ</V_Class_Category></i></R>", encoding="utf-8")
    (pages / "RequestVatInfo.xml").write_text(f"<R>{''.join(vat)}</R>", encoding="utf-8")
    return len(docs), len(arch)


def newer_pages(w):
    """Ό,τι θα έδινε το myDATA για mark=W: μόνο εγγραφές (παραστατικά, χαρακτηρισμοί, ακυρώσεις) με MARK > W."""
    for ep in ("RequestDocs", "RequestTransmittedDocs"):
        root = ET.parse(pages / f"{ep}.xml").getroot()
        for box in root:
            for el in list(box):
                tag = {"invoice": "mark", "cancelledInvoice": "cancellationMark"}.get(el.tag.split("}")[1], "classificationMark")
                own = next((int(c.text) for c in el if c.tag.split("}")[1] == tag and (c.text or "").isdigit()), 0)
                if own <= w:
                    box.remove(el)
        ET.ElementTree(root).write(pages / f"{ep}.new.xml", encoding="utf-8")


def web_fetch(cid, own, job):
    client = MyDataClient("u", "k", "dev", own_vat=own)
    log, calls = [], set()

    def get(url, params=None, **k):
        ep = url.rsplit("/", 1)[-1]
        new = params.get("mark", "0") != "0"
        calls.add(f"{ep} " + " ".join(f"{k}={v}" for k, v in params.items()))
        content = (pages / f"{ep}{'.new' if new else ''}.xml").read_bytes()
        if ep in ("RequestDocs", "RequestTransmittedDocs"):
            log.extend(archive_records(content, ep))
        return NS(status_code=200, content=content)

    client.session.get = get
    A.get_client = lambda *a, **k: client
    db.set_active_company_id(cid)
    df, dt = ("/".join(d.split("-")[::-1]) for d in (FROM, TO))
    if job != "period":  # το ίδιο το κουμπί «Νέα παραστατικά από MARK»
        form = {"scope": "both", "action": "new", "date_from": START, "date_to": date.today().isoformat()}
        with A.app.test_request_context("/sync", method="POST", data=form):
            A.sync_run()
            said = get_flashed_messages(with_categories=True)
            assert all(c != "error" for c, _ in said), said
    else:
        with A.app.test_request_context():
            for kind, run in (("income", A._fetch_income_range), ("expense", A._fetch_expense_range)):
                run(cid, df, dt)
                db.set_setting(A._last_key(kind, cid), json.dumps({"kind": f"Περίοδος {df} – {dt}", "at": "x"}, ensure_ascii=False))
    db.archive_sync(cid, log)
    return calls


def canon(xml):
    def node(e):
        return (e.tag, tuple(sorted(e.attrib.items())), (e.text or "").strip(), tuple(node(c) for c in e))
    return node(ET.fromstring(xml)) if xml else None


def snapshot(folder):
    db.DB_PATH = str(folder / "mydata.db")
    db.init_db()  # το mydata-classifier ανοίγει τη βάση κανονικά (και τη βάση της Rust)
    out = {}
    with db.get_conn() as c:
        assert c.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
        for r in rows(c, "SELECT * FROM documents"):
            for k in ("id", "updated_at"):
                r.pop(k)
            for k in ("lines_json", "cls_json", "taxes_json"):
                assert r[k] is None or json.dumps(json.loads(r[k]), ensure_ascii=False) == r[k] or not r[k], (k, r["mark"], r[k][:200])
                r[k] = json.loads(r[k] or "null")
            for k in ("raw_xml", "cls_xml"):
                r[k] = canon(r[k])
            out["documents", r["company_id"], r["mark"]] = r
        for r in rows(c, "SELECT * FROM mydata_archive"):
            for k in ("first_seen", "last_seen"):
                r.pop(k)
            r["xml"], r["amount"] = canon(r["xml"]), r["amount"] and round(r["amount"], 4)
            out["archive", r["company_id"], r["kind"], r["mark"]] = r
        for r in rows(c, "SELECT * FROM suppliers"):
            out["suppliers", r["vat"]] = r
        for r in rows(c, "SELECT * FROM classifications"):
            out["classifications", r["id"]] = {k: v for k, v in r.items() if k != "document_id"}
        for r in rows(c, "SELECT * FROM settings"):
            out["settings", r["key"]] = re.sub(r'"at": "[^"]*"', "", r["value"] or "")
        for r in rows(c, "SELECT * FROM companies WHERE company_name <> 'ΑΠΟ RUST'"):
            out["companies", r["id"]] = r
        rust_made = rows(c, "SELECT aade_subscription_key AS k FROM companies WHERE company_name = 'ΑΠΟ RUST'")
    return out, rust_made


targets = [t for t in src.execute("SELECT company_id, COUNT(*) FROM documents GROUP BY 1") if len(sys.argv) < 3 or str(t[0]) == sys.argv[2]]
exe = max((RUST / "target/debug").rglob("mydata_desktop-*.exe"), key=lambda p: p.stat().st_mtime)
failed = 0
for cid, _ in targets:
    for start, job in (("κενή", "period"), ("backup", "period"), ("κενή", "first"), ("backup", "new")):
        reset(True)
        own = db.get_conn().execute("SELECT aade_vat_number FROM companies WHERE id = ?", (cid,)).fetchone()[0]
        n_docs, n_arch = make_pages(cid, own)
        with db.get_conn() as c:
            if start == "κενή":
                for t in ("documents", "mydata_archive", "suppliers", "classifications"):
                    c.execute(f"DELETE FROM {t}")
            if job == "first":
                c.execute("DELETE FROM settings WHERE key LIKE 'mark_%'")
            if job == "new":
                # Τα νεότερα MARK λείπουν τοπικά· W διαφορετικό ανά βιβλίο, όπως μετά από χωριστές ανακτήσεις.
                marks = sorted(int(r[0]) for r in c.execute("SELECT mark FROM documents WHERE company_id = ? AND mark GLOB '4*'", (cid,)))
                w = marks[len(marks) * 6 // 10]
                c.execute("DELETE FROM documents WHERE company_id = ? AND CAST(mark AS INTEGER) > ?", (cid, w))
                newer_pages(w)
                for kind, eps in A._MARK_ENDPOINTS.items():
                    for ep in eps:
                        c.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)", (A._wm_key(kind, ep, cid), str(w + (kind == "income"))))
                    c.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)", (A._start_key(kind, cid), START))
            c.execute("UPDATE companies SET aade_user_id = '', aade_subscription_key = '', gsis_username = '', gsis_password = ''")
        auth.lock()
        db.save_auth(auth.create("tester", "κωδικός"))
        with db.get_conn() as c:
            c.execute("UPDATE companies SET aade_subscription_key = ? WHERE id = ?", (auth.enc("secret-key"), cid))
        db.set_active_company_id(cid)
        with db.get_conn() as c, sqlite3.connect(rust / "mydata.db") as dst:
            c.backup(dst)
        dst.close()
        web_calls = web_fetch(cid, own, job)
        env = os.environ | {"MYDATA_DATA_DIR": str(rust), "COMPAT_PAGES": str(pages), "COMPAT_VAT": own, "COMPAT_ID": str(cid), "COMPAT_JOB": job, "COMPAT_FROM": START if job == "first" else FROM, "COMPAT_TO": TO}
        r = subprocess.run([exe, "compat_store", "--ignored", "--nocapture"], env=env, capture_output=True, text=True, encoding="utf-8")
        if r.returncode or "1 passed" not in r.stdout:
            sys.exit(r.stdout + r.stderr)
        print("   ", next((x for x in r.stdout.splitlines() if "Stored" in x), "")[-90:])
        a, _ = snapshot(web)
        b, made = snapshot(rust)
        db.DB_PATH = str(web / "mydata.db")
        assert auth.dec(made[0]["k"]) == "rust-key"
        diff = {}
        # Και οι ίδιες κλήσεις προς την ΑΑΔΕ.
        for call in web_calls ^ set((pages / "calls.txt").read_text(encoding="utf-8").splitlines()):
            diff.setdefault(("κλήσεις", "μόνο web" if call in web_calls else "μόνο rust"), []).append(call)
        for k in a.keys() | b.keys():
            x, y = a.get(k), b.get(k)
            if x != y:
                what = "μόνο web" if y is None else "μόνο rust" if x is None else ",".join(c for c in x if x[c] != y[c]) if isinstance(x, dict) else "τιμή"
                diff.setdefault((k[0], what), []).append(k[-1])
        failed += bool(diff)
        books = {s: sum(k[0] == s for k in b) for s in ("documents", "archive", "suppliers")}
        print(f"εταιρεία {cid}, αρχή: {start}, {job}, κλήσεις {len(web_calls)}: {n_docs} παραστατικά + {n_arch} κουβάς → {books}:", "ΙΔΙΑ" if not diff else "ΔΙΑΦΟΡΕΣ")
        for k, v in diff.items():
            print("   ", k, len(v), "π.χ.", v[:2])
        for f in rust.glob("mydata.db*"):
            f.unlink()
shutil.rmtree(tmp, ignore_errors=True)
sys.exit(1 if failed else 0)
