CREATE VIEW presentation_source_rows AS
    SELECT 'launch' AS role, r.key AS id, r.value AS record
      FROM state_documents d, json_each(CASE WHEN json_valid(d.json) THEN d.json ELSE '{}' END,'$.records') r
     WHERE d.kind='browser_launch_custody' AND d.schema_version='agent-browser.browser-launch-custody.v1'
       AND CASE WHEN r.type='object' THEN json_extract(r.value,'$.published')=1 ELSE 0 END
    UNION ALL
    SELECT 'release',r.key,r.value FROM state_documents d,json_each(CASE WHEN json_valid(d.json) THEN d.json ELSE '{}' END,'$.release_fences') r
     WHERE d.kind='browser_launch_custody' AND d.schema_version='agent-browser.browser-launch-custody.v1' AND r.type='object'
    UNION ALL
    SELECT 'outcome',r.key,r.value FROM state_documents d,json_each(CASE WHEN json_valid(d.json) THEN d.json ELSE '{}' END,'$.release_outcomes') r
     WHERE d.kind='browser_launch_custody' AND d.schema_version='agent-browser.browser-launch-custody.v1' AND r.type='object';

CREATE TABLE presentation_rows(role TEXT NOT NULL,id TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(role,id));
CREATE INDEX presentation_browser ON presentation_rows(json_extract(record,'$.observedBrowserId'),json_extract(record,'$.observedPid')) WHERE role='launch';
CREATE INDEX presentation_assignment ON presentation_rows(json_extract(record,'$.assignment.assignmentId')) WHERE role='release';
CREATE INDEX presentation_desktop ON presentation_rows(json_extract(record,'$.assignment.desktopId'),json_extract(record,'$.assignment.generation')) WHERE role='release';

CREATE TABLE presentation_pending_release(id TEXT PRIMARY KEY,desktop_id TEXT);
CREATE INDEX presentation_pending_desktop ON presentation_pending_release(desktop_id);
CREATE TRIGGER presentation_pending_insert AFTER INSERT ON presentation_rows WHEN NEW.role='release' BEGIN
    INSERT INTO presentation_pending_release SELECT NEW.id,json_extract(NEW.record,'$.assignment.desktopId')
      WHERE NOT EXISTS (SELECT 1 FROM presentation_rows WHERE role='outcome' AND id=NEW.id);
END;
CREATE TRIGGER presentation_pending_update AFTER UPDATE OF record ON presentation_rows WHEN NEW.role='release' BEGIN
    UPDATE presentation_pending_release SET desktop_id=json_extract(NEW.record,'$.assignment.desktopId') WHERE id=NEW.id;
END;
CREATE TRIGGER presentation_pending_complete AFTER INSERT ON presentation_rows WHEN NEW.role='outcome' BEGIN
    DELETE FROM presentation_pending_release WHERE id=NEW.id;
END;
CREATE TRIGGER presentation_pending_delete AFTER DELETE ON presentation_rows WHEN OLD.role='release' BEGIN
    DELETE FROM presentation_pending_release WHERE id=OLD.id;
END;
CREATE TRIGGER presentation_pending_reopen AFTER DELETE ON presentation_rows WHEN OLD.role='outcome' BEGIN
    INSERT INTO presentation_pending_release SELECT id,json_extract(record,'$.assignment.desktopId')
      FROM presentation_rows WHERE role='release' AND id=OLD.id;
END;
INSERT INTO presentation_rows SELECT * FROM presentation_source_rows;

CREATE TRIGGER presentation_insert AFTER INSERT ON state_documents WHEN NEW.kind='browser_launch_custody' BEGIN
    DELETE FROM presentation_rows;
    INSERT INTO presentation_rows SELECT * FROM presentation_source_rows;
END;
CREATE TRIGGER presentation_update AFTER UPDATE ON state_documents
WHEN (OLD.kind='browser_launch_custody' OR NEW.kind='browser_launch_custody')
 AND (NEW.kind IS NOT OLD.kind OR NEW.schema_version IS NOT OLD.schema_version OR NEW.json IS NOT OLD.json)
BEGIN
    DELETE FROM presentation_rows WHERE (role,id) NOT IN (SELECT role,id FROM presentation_source_rows);
    INSERT INTO presentation_rows SELECT * FROM presentation_source_rows WHERE true
        ON CONFLICT(role,id) DO UPDATE SET record=excluded.record WHERE presentation_rows.record IS NOT excluded.record;
END;
CREATE TRIGGER presentation_delete AFTER DELETE ON state_documents WHEN OLD.kind='browser_launch_custody' BEGIN
    DELETE FROM presentation_rows;
END;
