CREATE TABLE session_records(
    collection TEXT NOT NULL, owner TEXT NOT NULL, key TEXT NOT NULL, json TEXT NOT NULL,
    PRIMARY KEY(collection,owner,key)) WITHOUT ROWID;
CREATE INDEX session_record_targets
    ON session_records(json_extract(json,'$.browserId'),json_extract(json,'$.targetId')) WHERE collection='tabs';
CREATE INDEX session_record_links
    ON session_records(json_extract(json,'$.tabId')) WHERE collection='remoteViewTabHandoffs';
CREATE VIEW selection_live AS SELECT kind,schema_version,
    (SELECT json_group_object(name,json(body)) FROM (
        SELECT collection AS name,json_group_object(key,json(json)) AS body FROM session_records
            WHERE collection NOT IN('field','hostPolicies','taskOperations','remoteViewTabHandoffs') GROUP BY collection
        UNION ALL SELECT 'hostPolicies',json_group_object(name,json(body)) FROM (
            SELECT key AS name,json AS body FROM session_records WHERE collection='hostPolicies' AND owner=''
            UNION ALL SELECT owner,json_group_object(key,json(json)) FILTER (WHERE key<>'') FROM session_records
                WHERE collection='hostPolicies' AND owner<>'' GROUP BY owner) HAVING count(*)>0
        UNION ALL SELECT key,json FROM session_records WHERE collection='field')) AS json
    FROM state_documents WHERE kind='browser_session_state';
CREATE VIEW selection_links AS SELECT key AS id,json_extract(json,'$.tabId') AS tab_id,json AS record
    FROM session_records WHERE collection='remoteViewTabHandoffs';
