"""Συμπίεση: ίδιο XML → λιγότερα bytes από το mydata-classifier (zstd με λεξικό· και στο zlib όχι περισσότερα), ίδιο λεξικό από ίδιο δείγμα,
και βάση χωρίς λεξικό που συμπιέζει η Rust διαβάζεται από το web. Όλα σε προσωρινό φάκελο· το backup δεν αλλάζει.
Από τον φάκελο του mydata-classifier:  uv run python ../mydata-classifier-desktop/tests/codec.py <backup.db>
"""
import os, shutil, sqlite3, subprocess, sys, tempfile
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8")
RUST = Path(__file__).resolve().parents[1]
tmp = Path(tempfile.mkdtemp(prefix="mydata-codec-"))
os.environ["MYDATA_DATA_DIR"] = str(tmp)
sys.path.insert(0, os.getcwd())
import db  # noqa: E402

live = tmp / "mydata.db"
src = sqlite3.connect(f"file:{Path(sys.argv[1]).resolve().as_posix()}?mode=ro", uri=True)
with sqlite3.connect(live) as c:
    src.backup(c)
c.close()
db.init_db()


def xmls():
    with db.get_conn() as c:
        return {(t, col, r["id"]): r["x"] for t, col in db._XML_COLS for r in c.execute(f"SELECT rowid AS id, {col} AS x FROM {t} WHERE {col} <> ''")}


before = xmls()
texts = list(before.values())
sample = [t.encode() for t in texts[:2000]]
with sqlite3.connect(tmp / "cases.db") as c:
    c.execute("CREATE TABLE cases (xml TEXT, zstd BLOB, zlib BLOB)")
    active, rows = db._ACTIVE, []
    for t in texts + ["", "<a/>", "Ω" * 300_000]:
        z = db._z(t)
        db._ACTIVE = None
        rows.append((t, z, db._z(t)))
        db._ACTIVE = active
    c.executemany("INSERT INTO cases VALUES (?, ?, ?)", rows)
    c.execute("CREATE TABLE dicts (active BLOB, trained BLOB)")
    c.execute("INSERT INTO dicts VALUES (?, ?)", (active.dict_content, db.zstd.train_dict(sample, 112_640).dict_content))
c.close()


def forget_dicts():
    """Η βάση όπως ήταν πριν από λεξικό: όλα zlib."""
    with db.get_conn() as c:
        db._ACTIVE = None
        for t, col in db._XML_COLS:
            c.execute(f"UPDATE {t} SET {col} = z(unz({col})) WHERE typeof({col}) = 'blob'")
        c.execute("DELETE FROM zdicts")
    db._load_dicts()
    db.vacuum()
    return live.stat().st_size


plain = forget_dicts()
exe = max((RUST / "target/debug").rglob("mydata_desktop-*.exe"), key=lambda p: p.stat().st_mtime)
r = subprocess.run([exe, "compat_codec", "--ignored", "--nocapture"], env=os.environ | {"CODEC_CASES": str(tmp / "cases.db")},
                   capture_output=True, text=True, encoding="utf-8")
print("\n".join(x for x in r.stdout.splitlines() if ":" in x and "test" not in x))
failed = r.returncode != 0 or "1 passed" not in r.stdout
if failed:
    print(r.stdout[-1500:], r.stderr[-1500:])
else:
    by_rust = live.stat().st_size
    db._load_dicts()
    same = xmls() == before
    with db.get_conn() as c:
        left = sum(c.execute(f"SELECT COUNT(*) FROM {t} WHERE typeof({col}) = 'blob' AND substr({col}, 1, 4) <> ?", (db._ZSTD_MAGIC,)).fetchone()[0] for t, col in db._XML_COLS)
    assert forget_dicts() == plain
    db.init_db()  # η ίδια μετάπτωση από το web
    print(f"βάση χωρίς λεξικό {plain:,} bytes → Rust {by_rust:,}, web {live.stat().st_size:,}· τα XML {'ίδια' if same else 'ΔΙΑΦΕΡΟΥΝ'}, ασυμπίεστα {left}")
    failed = not same or left > 0
src.close()
shutil.rmtree(tmp, ignore_errors=True)
print("ΔΙΑΦΟΡΕΣ" if failed else "ΙΔΙΑ")
sys.exit(failed)
