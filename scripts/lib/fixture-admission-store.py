"""Inject or withdraw one private fixture observation at the admission transaction."""
import json
import sqlite3
import sys
from pathlib import Path

operation, database, browser_id = sys.argv[1:]
with sqlite3.connect(Path(database).resolve().as_uri() + '?mode=rw', uri=True) as connection:
    if operation == 'deny_activity_write':
        connection.execute("""CREATE TRIGGER fixture_admission BEFORE INSERT ON state_documents
            WHEN NEW.kind = 'browser_idle_retirement_custody'
            AND EXISTS(SELECT 1 FROM json_each(NEW.json,'$.activities'))
            BEGIN SELECT RAISE(ABORT, 'fixture_activity_write_unavailable'); END""")
    elif operation == 'restore_activity_write':
        connection.execute("DROP TRIGGER fixture_admission")
    elif operation in ('change_generation', 'restore_generation'):
        # Present a different current desktop generation to the actual SQLite
        # admission check, without replacing the process, window, or owner record.
        # selection_live is a view, so wrap it and leave every stored row alone.
        path = '$.browsers.' + json.dumps(browser_id) + '.desktop.generation'
        def generation():
            return connection.execute(
                "SELECT json_extract(json,?) FROM selection_live WHERE kind='browser_session_state'",
                (path,)).fetchone()[0]
        def definition(name):
            return connection.execute("SELECT sql FROM sqlite_master WHERE type='view' AND name=?", (name,)).fetchone()[0]
        if operation == 'change_generation':
            owner = generation()
            assert type(owner) is int and owner > 0
            original = definition('selection_live').replace('VIEW selection_live', 'VIEW fixture_owner_live', 1)
            held = "'" + path.replace("'", "''") + "'"
            connection.executescript(f"""BEGIN IMMEDIATE; DROP VIEW selection_live; {original};
                CREATE VIEW selection_live AS SELECT kind,schema_version,
                    json_set(json,{held},{owner + 1}) AS json FROM fixture_owner_live; COMMIT;""")
            assert generation() == owner + 1
        else:
            original = definition('fixture_owner_live').replace('VIEW fixture_owner_live', 'VIEW selection_live', 1)
            connection.executescript(f"""BEGIN IMMEDIATE; DROP VIEW selection_live; {original};
                DROP VIEW fixture_owner_live; COMMIT;""")
            owner = generation()
        print(json.dumps({'coverage': 'held_generation_observation', 'owner': owner,
                          'observation': generation()}))
    else:
        raise ValueError(f'Unknown fixture action {operation}')
