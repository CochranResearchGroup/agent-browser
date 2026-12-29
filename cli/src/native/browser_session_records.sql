-- New rows append to the table and the index holds names only, so storing one
-- record seldom moves its neighbours.
CREATE TABLE session_records(
    id INTEGER PRIMARY KEY,
    collection TEXT NOT NULL, owner TEXT NOT NULL, key TEXT NOT NULL, json TEXT NOT NULL,
    -- Retention needs pin identity and expiry, not the URL or provider payload.
    retention_pin TEXT GENERATED ALWAYS AS (CASE collection
        WHEN 'remoteViewTabHandoffs' THEN json_object(
            'link',json_object('id',json_extract(json,'$.id'),
                'sessionId',json_extract(json,'$.sessionId'),'tabId',json_extract(json,'$.tabId'),
                'expiresAtMs',json_extract(json,'$.expiresAtMs'),'retentionTime',json_extract(json,'$.retentionTime')),
            'bytes',length(CAST(json AS BLOB)),
            'hasUrl',json_extract(json,'$.resume.url') IS NOT NULL)
        WHEN 'tabs' THEN json_object('sessionId',json_extract(json,'$.sessionId'),
            'browserId',json_extract(json,'$.browserId')) END) VIRTUAL,
    UNIQUE(collection,owner,key));
CREATE INDEX session_record_targets
    ON session_records(json_extract(json,'$.browserId'),json_extract(json,'$.targetId')) WHERE collection='tabs';
CREATE INDEX session_record_links
    ON session_records(json_extract(json,'$.tabId'),retention_pin) WHERE collection='remoteViewTabHandoffs';
-- The schema and empty collection shapes are independent of record payloads.
-- Authorization consults only live native bindings for this desktop.
CREATE INDEX session_native_bindings ON session_records(
    json_extract(json,'$.nativeObservation.providerTarget.desktopId'))
    WHERE collection='remoteViewTabHandoffs' AND json_extract(json,'$.targetExpired') IS NOT 1;
CREATE TABLE session_metadata(kind TEXT PRIMARY KEY, schema_version TEXT NOT NULL, shape TEXT NOT NULL) WITHOUT ROWID;
-- With a rowid, SQLite can defer the payload lookup for indexed virtual
-- facts. WITHOUT ROWID forces a primary-key seek for every retention entry.
-- The primary key index also counts unchanged prefixes without reading JSON.
CREATE TABLE session_history_rows(
    collection TEXT NOT NULL, owner TEXT NOT NULL, ordinal INTEGER NOT NULL,
    json TEXT NOT NULL,
    -- Only navigation recovery compares the full tab/session/browser identity.
    -- Keep the indexed fields in sync with Kind::time_field and required_navigation.
    facts TEXT GENERATED ALWAYS AS (CASE collection
        WHEN 'sessionHistory' THEN json_object(
            'ordinal',ordinal,'bytes',length(CAST(json AS BLOB)),
            'id',json_extract(json,'$.id'),'endedAtMs',json_extract(json,'$.endedAtMs'))
        WHEN 'tabHistory' THEN json_object(
            'ordinal',ordinal,'bytes',length(CAST(json AS BLOB)),
            'id',json_extract(json,'$.id'),'closedAtMs',json_extract(json,'$.closedAtMs'))
        WHEN 'navigationDailySummaries' THEN json_object(
            'ordinal',ordinal,'bytes',length(CAST(json AS BLOB)),
            'lastVisitedAtMs',json_extract(json,'$.lastVisitedAtMs'))
        WHEN 'navigationHistory' THEN json_object(
            'ordinal',ordinal,'bytes',length(CAST(json AS BLOB)),
            'tabId',json_extract(json,'$.tabId'),'browserId',json_extract(json,'$.browserId'),
            'sessionId',json_extract(json,'$.sessionId'),'visitedAtMs',json_extract(json,'$.visitedAtMs'))
        END) VIRTUAL,
    PRIMARY KEY(collection,owner,ordinal));
-- A covering index lets retention classify dates, pins and sizes without
-- loading URLs, artifact references or terminal record payloads.
CREATE INDEX session_history_retention ON session_history_rows(
    collection,owner,ordinal,facts)
    WHERE collection IN('navigationHistory','navigationDailySummaries','sessionHistory','tabHistory');
CREATE VIEW selection_live AS SELECT kind,schema_version,
    (SELECT json_group_object(name,json(body)) FROM (
        SELECT collection AS name,json_group_object(key,json(json)) AS body FROM session_records
            WHERE collection NOT IN('field','hostPolicies','taskOperations','remoteViewTabHandoffs') GROUP BY collection
        UNION ALL SELECT 'hostPolicies',json_group_object(name,json(body)) FROM (
            SELECT key AS name,json AS body FROM session_records WHERE collection='hostPolicies' AND owner=''
            UNION ALL SELECT owner,json_group_object(key,json(json)) FILTER (WHERE key<>'') FROM session_records
                WHERE collection='hostPolicies' AND owner<>'' GROUP BY owner) HAVING count(*)>0
        UNION ALL SELECT key,json FROM session_records WHERE collection='field')) AS json
    FROM session_metadata WHERE kind='browser_session_state';
CREATE VIEW selection_links AS SELECT key AS id,json_extract(json,'$.tabId') AS tab_id,json AS record
    FROM session_records WHERE collection='remoteViewTabHandoffs';
-- Which records changed, in order. A long-lived reader applies only these.
-- Rows at the end are never deleted, so a new number is always the largest.
-- A stored record is named by its id, which keeps this log small. A removed
-- record or a document has no row to name it, so its names are kept.
CREATE TABLE session_changes(
    seq INTEGER PRIMARY KEY, record INTEGER, collection TEXT, owner TEXT, key TEXT);
CREATE TRIGGER session_change_insert AFTER INSERT ON session_records
    BEGIN INSERT INTO session_changes(record) VALUES(NEW.id); END;
CREATE TRIGGER session_change_update AFTER UPDATE ON session_records
    BEGIN INSERT INTO session_changes(record) VALUES(NEW.id); END;
CREATE TRIGGER session_change_delete AFTER DELETE ON session_records
    BEGIN INSERT INTO session_changes(collection,owner,key) VALUES(OLD.collection,OLD.owner,OLD.key); END;
CREATE TRIGGER session_change_document_insert AFTER INSERT ON state_documents
    WHEN NEW.kind IN('browser_session_state','browser_profile_catalog')
    BEGIN INSERT INTO session_changes(collection,owner,key) VALUES('document','',NEW.kind); END;
CREATE TRIGGER session_change_document_update AFTER UPDATE ON state_documents
    WHEN NEW.kind IN('browser_session_state','browser_profile_catalog')
    BEGIN INSERT INTO session_changes(collection,owner,key) VALUES('document','',NEW.kind); END;
CREATE TRIGGER session_change_document_delete AFTER DELETE ON state_documents
    WHEN OLD.kind IN('browser_session_state','browser_profile_catalog')
    BEGIN INSERT INTO session_changes(collection,owner,key) VALUES('document','',OLD.kind); END;
CREATE TRIGGER session_change_prune AFTER INSERT ON session_changes WHEN NEW.seq%1024=0
    BEGIN DELETE FROM session_changes WHERE seq<=NEW.seq-4096; END;
-- Unfinished browser retirements, so a small save need not read their ledger.
CREATE TABLE activity_reservations(id TEXT PRIMARY KEY, record TEXT NOT NULL) WITHOUT ROWID;
CREATE INDEX active_reservations ON activity_reservations(json_extract(record,'$.browser.profileId'),id)
    WHERE coalesce(json_extract(record,'$.originalEnded'),0)=0;
CREATE TABLE open_retirements(id TEXT PRIMARY KEY,record TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE retiring_profiles(profile TEXT, id TEXT, PRIMARY KEY(profile,id)) WITHOUT ROWID;
CREATE TRIGGER retirement_profiles_insert AFTER INSERT ON open_retirements BEGIN
    INSERT OR IGNORE INTO retiring_profiles SELECT json_extract(value,'$.browser.profileId'),NEW.id
        FROM json_each(NEW.record,'$.intent.scopes');
END;
CREATE TRIGGER retirement_profiles_delete AFTER DELETE ON open_retirements BEGIN
    DELETE FROM retiring_profiles WHERE id=OLD.id;
END;
CREATE TRIGGER open_retirement_insert AFTER INSERT ON state_documents WHEN NEW.kind='browser_idle_retirement_custody'
    BEGIN INSERT OR IGNORE INTO open_retirements SELECT key,value FROM json_each(NEW.json,'$.records')
        WHERE coalesce(json_extract(value,'$.deferred'),0)=0 AND json_extract(value,'$.completed') IS NULL; END;
CREATE TRIGGER open_retirement_update AFTER UPDATE ON state_documents WHEN NEW.kind='browser_idle_retirement_custody'
    BEGIN DELETE FROM open_retirements;
        INSERT OR IGNORE INTO open_retirements SELECT key,value FROM json_each(NEW.json,'$.records')
        WHERE coalesce(json_extract(value,'$.deferred'),0)=0 AND json_extract(value,'$.completed') IS NULL; END;
CREATE TRIGGER open_retirement_delete AFTER DELETE ON state_documents WHEN OLD.kind='browser_idle_retirement_custody'
    BEGIN DELETE FROM open_retirements; END;

-- Only unresolved lifetime updates live here. Log pruning cannot lose an
-- outcome. Multiple changes before the next sweep still cost one lookup.
CREATE TABLE task_receipt_dirty(task TEXT, request TEXT, ended INTEGER, window_ms INTEGER, PRIMARY KEY(task,request)) WITHOUT ROWID;
CREATE TRIGGER task_receipt_new AFTER INSERT ON session_records
    WHEN NEW.collection='taskOperations' AND NEW.key<>''
    BEGIN INSERT INTO task_receipt_dirty(task,request) VALUES(NEW.owner,NEW.key) ON CONFLICT DO NOTHING; END;
CREATE TRIGGER task_receipt_changed AFTER UPDATE ON session_records
    WHEN NEW.collection='taskOperations' AND NEW.key<>''
    BEGIN INSERT INTO task_receipt_dirty(task,request) VALUES(NEW.owner,NEW.key) ON CONFLICT DO NOTHING; END;
CREATE TRIGGER task_receipt_removed AFTER DELETE ON session_records
    WHEN OLD.collection='taskOperations' AND OLD.key<>''
    BEGIN DELETE FROM task_receipt_dirty WHERE task=OLD.owner AND request=OLD.key; END;

-- Browser control and each dispatch are independent records. The browser key
-- is the existing control file stem so legacy records can be imported exactly.
-- A WITHOUT ROWID lookup can read overflow pages even for a projected column.
-- Keep the audit trail out of the permission check's B-tree.
CREATE TABLE browser_control(browser TEXT PRIMARY KEY, header TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE browser_control_audit(browser TEXT PRIMARY KEY REFERENCES browser_control(browser), audit TEXT NOT NULL);
CREATE TABLE browser_flights(browser TEXT NOT NULL, request TEXT NOT NULL, state TEXT, owner TEXT,
    PRIMARY KEY(browser,request), FOREIGN KEY(browser) REFERENCES browser_control(browser)) WITHOUT ROWID;
CREATE TRIGGER change_session_history_rows_insert AFTER INSERT ON session_history_rows
    BEGIN INSERT INTO session_changes(collection,owner,key)
        VALUES(NEW.collection,NEW.owner,NEW.ordinal); END;
CREATE TRIGGER change_session_history_rows_delete AFTER DELETE ON session_history_rows
    BEGIN INSERT INTO session_changes(collection,owner,key)
        VALUES(OLD.collection,OLD.owner,OLD.ordinal); END;
CREATE TRIGGER change_session_history_rows_update AFTER UPDATE ON session_history_rows
    BEGIN INSERT INTO session_changes(collection,owner,key)
        VALUES(NEW.collection,NEW.owner,NEW.ordinal); END;
CREATE TRIGGER change_session_metadata_insert AFTER INSERT ON session_metadata
    BEGIN INSERT INTO session_changes(collection,owner,key) VALUES('document','','browser_session_state'); END;
CREATE TRIGGER change_session_metadata_delete AFTER DELETE ON session_metadata
    BEGIN INSERT INTO session_changes(collection,owner,key) VALUES('document','','browser_session_state'); END;
CREATE TRIGGER change_session_metadata_update AFTER UPDATE ON session_metadata
    BEGIN INSERT INTO session_changes(collection,owner,key) VALUES('document','','browser_session_state'); END;
