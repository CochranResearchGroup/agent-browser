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
        if operation == 'change_generation' and connection.execute(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='selection_live'").fetchone() is None:
            print(json.dumps({'coverage': 'installed_schema_predates_selection_projection'}))
            sys.exit(0)
        path = '$.browsers.' + json.dumps(browser_id) + '.desktop.generation'
        def generation(table):
            return connection.execute(
                f"SELECT json_extract(json,?) FROM {table} WHERE kind='browser_session_state'",
                (path,)).fetchone()[0]
        owner = generation('state_documents')
        assert type(owner) is int and owner > 0
        before, after = (owner, owner + 1) if operation == 'change_generation' else (owner + 1, owner)
        if operation == 'change_generation':
            connection.execute('CREATE TABLE fixture_observation(path TEXT PRIMARY KEY, observed INTEGER NOT NULL)')
            connection.execute('INSERT INTO fixture_observation VALUES(?,?)', (path, after))
            connection.execute("""CREATE TRIGGER fixture_hold_generation AFTER UPDATE OF json ON selection_live
                WHEN NEW.kind='browser_session_state'
                AND json_extract(NEW.json,(SELECT path FROM fixture_observation)) != (SELECT observed FROM fixture_observation)
                BEGIN UPDATE selection_live SET json=json_set(json,(SELECT path FROM fixture_observation),
                (SELECT observed FROM fixture_observation)) WHERE kind=NEW.kind; END""")
        else:
            connection.execute('DROP TRIGGER fixture_hold_generation')
            connection.execute('DROP TABLE fixture_observation')
        observed = generation('selection_live')
        if observed != after:
            assert observed == before, 'Unexpected desktop generation in the private fixture'
            changed = connection.execute("""UPDATE selection_live SET json=json_set(json,?,?)
                WHERE kind='browser_session_state' AND json_extract(json,?)=?""",
                (path, after, path, before))
            assert changed.rowcount == 1
        print(json.dumps({'coverage': 'held_generation_observation', 'owner': owner,
                          'observation': generation('selection_live')}))
    else:
        raise ValueError(f'Unknown fixture action {operation}')
