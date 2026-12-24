"""Φτιάχνει το src/f2_form.rs: γραμμές, φόντα και κείμενα του εντύπου Φ2, μετρημένα στη σελίδα του mydata-classifier.

Ο Edge στοιχειοθετεί τη σελίδα «Δήλωση ΦΠΑ» μιας κενής δοκιμαστικής βάσης· κρατιέται η θέση κάθε γραμμής κειμένου.
Από τον φάκελο του mydata-classifier:  uv run python ../mydata-classifier-desktop/tools/f2form.py
"""
import html, json, os, re, subprocess, sys, tempfile
from pathlib import Path

ROOT, tmp = Path(__file__).resolve().parents[1], Path(tempfile.mkdtemp())
os.environ["MYDATA_DATA_DIR"] = str(tmp)
os.environ.setdefault("FLASK_SECRET", "test")
sys.path.insert(0, os.getcwd())
import app as A, db  # noqa: E401,E402

db.init_db()
with db.get_conn() as c:
    c.execute("INSERT INTO companies (id, company_name, aade_vat_number, vat_period) VALUES (1, '@NAME', '@VAT', 'q')")
db.set_active_company_id(1)
with A.app.test_request_context("/reports/vat?period=q3"):
    page = A.reports_vat()
form = page[page.index('<div class="f2-wrap">'):page.index("</main>")] if "</main>" in page else page[page.index('<div class="f2-wrap">'):]
form = form[:form.index("<script")] if "<script" in form else form
JS = r"""
const f=document.querySelector('.f2'),o=f.getBoundingClientRect(),out={w:o.width,h:o.height,boxes:[],texts:[],cells:{},periods:[],notes:null};
const R=(r)=>[r.left-o.left,r.top-o.top,r.width,r.height].map(v=>Math.round(v*100)/100);
for(const e of f.querySelectorAll('*')){const s=getComputedStyle(e),r=e.getBoundingClientRect();
 if(e.closest('.f2-corner'))continue;
 const sides=['Top','Right','Bottom','Left'].map(k=>s['border'+k+'Style']!='none'?parseFloat(s['border'+k+'Width']):0);
 const bg=s.backgroundColor=='rgba(0, 0, 0, 0)'?'':s.backgroundColor;
 if((bg&&bg!='rgb(255, 255, 255)')||sides.some(x=>x))out.boxes.push({r:R(r),bg,sides});
 if(e.matches('td.a')&&e.previousElementSibling&&e.previousElementSibling.matches('.k'))out.cells[e.previousElementSibling.textContent.trim()]=R(r);
 if(e.matches('.f2-per td.n'))out.periods.push(R(r));
 if(e.matches('.f2-notes'))out.notes=R(r);}
const w=document.createTreeWalker(f,NodeFilter.SHOW_TEXT);
while(w.nextNode()){const n=w.currentNode,p=n.parentElement;if(!n.data.trim()||p.closest('.f2-corner,.f2-sign'))continue;
 const s=getComputedStyle(p);let cur=null;
 for(let i=0;i<n.data.length;i++){const g=document.createRange();g.setStart(n,i);g.setEnd(n,i+1);const r=g.getClientRects()[0];if(!r||!r.width)continue;
  if(cur&&Math.abs(cur.y-r.top)<3){cur.t+=n.data[i];cur.r=r.right;}
  else{cur={t:n.data[i],x:r.left,y:r.top,r:r.right,h:r.height};(out.runs??=[]).push(cur);cur.s=s;}}}
for(const c of out.runs){const s=c.s,t=c.t.replace(/\s+/g,' ');if(!t.trim())continue;
 out.texts.push({t:t.trim(),r:[c.x-o.left,c.y-o.top,c.r-c.x,c.h].map(v=>Math.round(v*100)/100),size:parseFloat(s.fontSize),bold:+s.fontWeight>=600,italic:s.fontStyle=='italic',
  mono:s.fontFamily.includes('Courier'),color:s.color,space:parseFloat(s.letterSpacing)||0,al:s.textAlign});}
delete out.runs;
out.signs=[...f.querySelectorAll('.f2-sign')].map(e=>R(e.getBoundingClientRect()));out.corner=R(f.querySelector('.f2-corner').getBoundingClientRect());
document.body.innerHTML='<pre id=o></pre>';document.getElementById('o').textContent='@@'+JSON.stringify(out)+'@@';
"""
css = (Path.cwd() / "static/app.css").as_uri()
head = f'<!doctype html><html lang="el"><meta charset="utf-8"><link rel="stylesheet" href="{css}"><body style="margin:0;display:block;width:960px;background:#fff">'
(tmp / "view.html").write_text(head + form, encoding="utf-8")
(tmp / "f2.html").write_text(head + form + f"<script>onload=()=>{{{JS}}}</script>", encoding="utf-8")
edge = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
flags = [edge, "--headless", "--disable-gpu", "--no-first-run", f"--user-data-dir={tmp / 'edge'}", "--allow-file-access-from-files", "--window-size=1400,1700"]
if len(sys.argv) > 1:  # εικόνα του πρωτοτύπου, για σύγκριση
    subprocess.run([*flags, f"--screenshot={sys.argv[1]}", (tmp / "view.html").as_uri()], capture_output=True, timeout=60)
dom = subprocess.run([*flags, "--dump-dom", (tmp / "f2.html").as_uri()], capture_output=True, timeout=60).stdout.decode("utf-8")
d = json.loads(html.unescape(re.search(r"@@(.*?)@@", dom, re.S)[1]))
if len(sys.argv) > 2:
    Path(sys.argv[2]).write_text(json.dumps(d, ensure_ascii=False, indent=0), encoding="utf-8")

rgb = lambda c: "0x" + "".join(f"{int(v):02x}" for v in re.findall(r"\d+", c)[:3])  # noqa: E731
fills, lines = [], set()


def snap(x0, y0, x1, y1):
    """Φόντα και γραμμές στα ίδια ακέραια px, ώστε να εφάπτονται."""
    x0, y0, x1, y1 = (int(v + .5) for v in (x0, y0, x1, y1))
    return x0, y0, x1 - x0, y1 - y0


for b in d["boxes"]:
    x, y, w, h = b["r"]
    if b["bg"]:
        fills.append((*snap(x, y, x + w, y + h), rgb(b["bg"])))
    top, right, bottom, left = b["sides"]
    # Στους πίνακες τα γειτονικά κελιά μοιράζονται τη γραμμή: ίδια θέση, μία εγγραφή.
    x0, y0, x1, y1 = (int(v + .5) for v in (x, y, x + w, y + h))
    if top: lines.add((x0, y0, x1 - x0, 0, top))  # noqa: E701
    if bottom: lines.add((x0, y1, x1 - x0, 0, bottom))  # noqa: E701
    if left: lines.add((x0, y0, 0, y1 - y0, left))  # noqa: E701
    if right: lines.add((x1, y0, 0, y1 - y0, right))  # noqa: E701
def merged(horizontal):
    """Συνεχόμενα τμήματα στην ίδια ευθεία → μία γραμμή."""
    rows = {}
    for x, y, w, h, t in lines:
        if (h == 0) == horizontal:
            rows.setdefault((y if horizontal else x, t), []).append((x, x + w) if horizontal else (y, y + h))
    for (at, t), parts in rows.items():
        start, end = None, None
        for a, b in [*sorted(parts), (1e9, 1e9)]:
            if start is not None and a > end:
                yield (start, at, end - start, 0, t) if horizontal else (at, start, 0, end - start, t)
                start = None
            start, end = (a, b) if start is None else (start, max(end, b))


lines = {*merged(True), *merged(False)}
s = lambda v: json.dumps(v, ensure_ascii=False)  # noqa: E731
f = lambda v: f"{float(v):g}" if "." in f"{float(v):g}" else f"{float(v):g}.0"  # noqa: E731
rect = lambda r: "[" + ", ".join(f(v) for v in r) + "]"  # noqa: E731
out = ["//! Γεωμετρία του εντύπου Φ2 (050), σε px. Παράγεται από το tools/f2form.py — μην το αλλάζεις με το χέρι.", "",
       "/// x, y, πλάτος, ύψος.", "pub type Rect = [f32; 4];", "",
       "pub struct Run {", "    pub at: Rect,", "    pub text: &'static str,", "    pub size: f32,", "    pub bold: bool,", "    pub italic: bool,",
       "    pub mono: bool,", "    pub color: u32,", "    pub spacing: f32,", "    /// 0 αριστερά, 1 κέντρο, 2 δεξιά.", "    pub align: i32,", "}", "",
       f"pub const SIZE: [f32; 2] = [{f(d['w'])}, {f(d['h'])}];", f"pub const NOTES: Rect = {rect(d['notes'])};",
       "pub const FILLS: &[(Rect, u32)] = &["]
out += [f"    ({rect(b[:4])}, {b[4]})," for b in fills] + ["];", "/// Μήκος 0 στον άξονα του πάχους· το τελευταίο είναι το πάχος.", "pub const LINES: &[(Rect, f32)] = &["]
out += [f"    ({rect(b[:4])}, {f(b[4])})," for b in sorted(lines)] + ["];", "/// Κελιά ποσών: κωδικός → θέση.", "pub const CELLS: &[(&str, Rect)] = &["]
out += [f"    ({s(k)}, {rect(r)})," for k, r in sorted(d["cells"].items())] + ["];", "/// Μήνες 1–12, τρίμηνα 1–4, εξάμηνα 1–2, έτος.", "pub const PERIODS: &[Rect] = &["]
out += [f"    {rect(r)}," for r in d["periods"]] + ["];", "/// Κάθετα «ΣΥΝΟΛΟ».", "pub const SIGNS: &[Rect] = &["] + [f"    {rect(r)}," for r in d["signs"]]
out += ["];", "pub const RUNS: &[Run] = &["]
dates = iter(("@FROM", "@TO"))
for t in d["texts"]:
    if re.fullmatch(r"20\d\d", t["t"]):
        t["t"] = "@YEAR"
    elif re.fullmatch(r"\d\d/\d\d/\d\d", t["t"]):
        t["t"] = next(dates)
    if rgb(t["color"]) == "0xbb0000":  # το τρίμηνο που ήταν επιλεγμένο στη μέτρηση
        t["color"] = "rgb(17, 17, 17)"
    al = {"center": 1, "right": 2, "end": 2}.get(t["al"], 0)
    out.append(f"    Run {{ at: {rect(t['r'])}, text: {s(t['t'])}, size: {f(t['size'])}, bold: {str(t['bold']).lower()}, italic: {str(t['italic']).lower()}, "
               f"mono: {str(t['mono']).lower()}, color: {rgb(t['color'])}, spacing: {f(t['space'])}, align: {al} }},")
out += ["];", ""]
(ROOT / "src/f2_form.rs").write_text("\n".join(out), encoding="utf-8", newline="\n")
print(f"{d['w']}x{d['h']}: {len(fills)} φόντα, {len(lines)} γραμμές, {len(d['texts'])} κείμενα, {len(d['cells'])} κελιά, {len(d['periods'])} περίοδοι")
