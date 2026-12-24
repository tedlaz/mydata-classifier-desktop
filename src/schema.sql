-- Σχήμα του mydata-classifier (sqlite_master μετά το db.init_db() μιας νέας βάσης). Αυτούσιο: η βάση είναι κοινή.
CREATE TABLE companies (
    id                     INTEGER PRIMARY KEY AUTOINCREMENT,
    company_name           TEXT NOT NULL,
    aade_user_id           TEXT,
    aade_subscription_key  TEXT,
    aade_vat_number        TEXT,
    mydata_env             TEXT DEFAULT 'prod',
    use_accountant         INTEGER DEFAULT 0,
    allow_cancel           INTEGER DEFAULT 0,
    allow_send             INTEGER DEFAULT 0,  -- αποστολές στο myDATA (κλειστές εξ ορισμού)
    allow_classify         INTEGER DEFAULT 0,  -- χαρακτηρισμοί (κλειστοί εξ ορισμού)
    allow_new              INTEGER DEFAULT 0,  -- «Νέα εγγραφή» / μηνιαίες (κλειστές εξ ορισμού)
    locked                 INTEGER DEFAULT 0,  -- από «αρχείο πελάτη»: άδειες μόνιμα κλειστές
    vat_period             TEXT DEFAULT 'm',  -- περίοδος ΦΠΑ: 'm' = μηνιαία, 'q' = τριμηνιαία
    entity_type            TEXT DEFAULT 'legal',  -- 'sole' = ατομική, 'legal' = νομικό πρόσωπο
    birth_year             INTEGER,              -- ατομική: έτος γέννησης (μειωμένοι συντελεστές νέων)
    mark_check_hours       REAL DEFAULT 1        -- «Ανάκτηση παραστατικών» στο «Τι εκκρεμεί» κάθε Ν ώρες (δεκαδικό)
, accountant_required INTEGER DEFAULT 0, gsis_username TEXT, gsis_password TEXT);
CREATE TABLE accountant (
    id                INTEGER PRIMARY KEY CHECK (id = 1),
    user_id           TEXT,
    subscription_key  TEXT,
    env               TEXT DEFAULT 'prod'
);
CREATE TABLE settings (
    key    TEXT PRIMARY KEY,
    value  TEXT
);
CREATE TABLE suppliers (
    vat              TEXT PRIMARY KEY,
    name             TEXT,
    -- Εκδότης εκτός Ελλάδας (π.χ. ενδοκοινοτικές 14.x): η ΑΑΔΕ θέλει χώρα και διεύθυνση.
    country          TEXT,
    street           TEXT,
    postal_code      TEXT,
    city             TEXT
);
CREATE TABLE supplier_rules (
    company_id     INTEGER NOT NULL,
    vat            TEXT NOT NULL,
    vat_category   TEXT NOT NULL,
    rule_category  TEXT,
    rule_type      TEXT,
    rule_vat_type  TEXT,
    rule_post_mode INTEGER DEFAULT 0,  -- 0 = ανά γραμμή, 1 = συγκεντρωτικά· ίδιο σε όλες τις γραμμές του ΑΦΜ
    updated_at     TEXT,
    PRIMARY KEY (company_id, vat, vat_category),
    FOREIGN KEY (company_id) REFERENCES companies(id) ON DELETE CASCADE
);
CREATE TABLE company_suppliers (
    company_id  INTEGER NOT NULL,
    vat         TEXT NOT NULL,
    PRIMARY KEY (company_id, vat),
    FOREIGN KEY (company_id) REFERENCES companies(id) ON DELETE CASCADE
);
CREATE TABLE documents (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    company_id          INTEGER NOT NULL,
    kind                TEXT NOT NULL DEFAULT 'expense',
    mark                TEXT NOT NULL,
    issue_date          TEXT,
    counterparty_vat    TEXT,
    invoice_type        TEXT,
    series              TEXT,
    aa                  TEXT,
    total_net           REAL,
    total_vat           REAL,
    total_gross         REAL,
    is_self_issued      INTEGER DEFAULT 0,
    status              TEXT NOT NULL DEFAULT 'unclassified',
    source              TEXT DEFAULT 'rest',
    classification_mark TEXT,
    lines_json          TEXT,
    cls_json            TEXT,
    local_action        TEXT DEFAULT 'classify',
    draft_json          TEXT,
    sent_at             TEXT,
    confirmed_at        TEXT,
    updated_at          TEXT, cls_post_mode INTEGER DEFAULT 0, total_withheld REAL, total_other_taxes REAL, total_stamp_duty REAL, total_fees REAL, total_deductions REAL, taxes_json TEXT, template_id INTEGER, period TEXT, vat_cash INTEGER DEFAULT 0, raw_xml TEXT, late_since TEXT, prev_state TEXT, cls_xml TEXT, uid TEXT,
    UNIQUE (company_id, mark),
    FOREIGN KEY (company_id) REFERENCES companies(id) ON DELETE CASCADE
);
CREATE TABLE doc_rev (company_id INTEGER PRIMARY KEY, rev INTEGER NOT NULL);
CREATE TABLE classifications (
    id                       INTEGER PRIMARY KEY AUTOINCREMENT,
    document_id              INTEGER NOT NULL,
    line_number              INTEGER,
    classification_type      TEXT,
    classification_category  TEXT,
    vat_type                 TEXT,
    amount                   REAL, vat_category INTEGER, vat_amount REAL,
    FOREIGN KEY (document_id) REFERENCES documents(id) ON DELETE CASCADE
);
CREATE TABLE expense_templates (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    company_id  INTEGER NOT NULL,
    name        TEXT NOT NULL,
    draft_json  TEXT NOT NULL, monthly_day INTEGER, every_months INTEGER NOT NULL DEFAULT 1, start_month INTEGER NOT NULL DEFAULT 1,
    UNIQUE (company_id, name),
    FOREIGN KEY (company_id) REFERENCES companies(id) ON DELETE CASCADE
);
CREATE TABLE classification_combos (
    invoice_type  TEXT NOT NULL,
    category      TEXT NOT NULL,
    e3_type       TEXT NOT NULL,
    PRIMARY KEY (invoice_type, category, e3_type)
);
CREATE TABLE mydata_archive (
    company_id      INTEGER NOT NULL,
    kind            TEXT NOT NULL,   -- invoice | expenses_cls | income_cls | cancel
    mark            TEXT NOT NULL,   -- MARK παραστατικού / classificationMark / cancellationMark
    invoice_mark    TEXT,            -- παραστατικό στο οποίο αναφέρεται (cls/cancel)
    endpoint        TEXT,
    issue_date      TEXT,
    invoice_type    TEXT,
    issuer_vat      TEXT,
    counterpart_vat TEXT,
    xml             TEXT NOT NULL,
    first_seen      TEXT,
    last_seen       TEXT, event_date TEXT, amount REAL, uid TEXT,
    PRIMARY KEY (company_id, kind, mark),
    FOREIGN KEY (company_id) REFERENCES companies(id) ON DELETE CASCADE
);
CREATE TABLE zdicts (id INTEGER PRIMARY KEY, dict BLOB NOT NULL);
CREATE INDEX ix_documents_period ON documents(company_id, kind, issue_date);
CREATE UNIQUE INDEX ux_documents_template_period ON documents(company_id, template_id, period) WHERE template_id IS NOT NULL;
CREATE UNIQUE INDEX ux_documents_uid ON documents(company_id, uid) WHERE uid IS NOT NULL;
CREATE INDEX ix_archive_uid ON mydata_archive(company_id, uid);
CREATE VIEW mydata_all AS SELECT company_id, 'documents' AS src, 'invoice' AS kind, mark, NULL AS invoice_mark, issue_date AS event_date, invoice_type, total_gross AS amount, raw_xml AS xml FROM documents WHERE COALESCE(raw_xml, '') <> '' UNION ALL SELECT company_id, 'documents', CASE WHEN unz(cls_xml) LIKE '%incomeInvoiceClassification%' THEN 'income_cls' ELSE 'expenses_cls' END, classification_mark, mark, NULL, NULL, NULL, cls_xml FROM documents WHERE COALESCE(cls_xml, '') <> '' UNION ALL SELECT company_id, 'archive', kind, mark, invoice_mark, event_date, invoice_type, amount, xml FROM mydata_archive;
CREATE TRIGGER doc_rev_ins AFTER INSERT ON documents BEGIN
    INSERT INTO doc_rev VALUES (NEW.company_id, 1) ON CONFLICT(company_id) DO UPDATE SET rev = rev + 1;
END;
CREATE TRIGGER doc_rev_upd AFTER UPDATE ON documents BEGIN
    INSERT INTO doc_rev VALUES (NEW.company_id, 1) ON CONFLICT(company_id) DO UPDATE SET rev = rev + 1;
END;
CREATE TRIGGER doc_rev_del AFTER DELETE ON documents BEGIN
    INSERT INTO doc_rev VALUES (OLD.company_id, 1) ON CONFLICT(company_id) DO UPDATE SET rev = rev + 1;
END;
