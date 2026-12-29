"""Read and write a fixture's whole session state in the runtime's row layout.

Live records, handoff links and task actions are rows in `session_records`.
The session document keeps the remaining history. This mirrors
`cli/src/native/browser_session_records.rs`.
"""
import json

DOCUMENT = "browser_session_state"
HISTORY = ("historyCompactionEvents", "navigationDailySummaries", "navigationHistory",
           "sessionHistory", "tabHistory", "taskArtifactReferences")


def _text(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def load_state(db):
    """Return the full state. Open a transaction first if a writer may be active."""
    state = json.loads(db.execute("SELECT json FROM state_documents WHERE kind=?", (DOCUMENT,)).fetchone()[0])
    for collection, owner, key, text in db.execute("SELECT collection,owner,key,json FROM session_records"):
        if collection == "field":
            state[key] = json.loads(text)
        elif owner:
            entries = state.setdefault(collection, {}).setdefault(owner, {})
            if key:
                entries[key] = json.loads(text)
        else:
            state.setdefault(collection, {})[key] = json.loads(text)
    return state


def save_state(db, state):
    """Replace the full state in the caller's transaction."""
    rows = []
    for field, value in state.items():
        if field in HISTORY:
            continue
        if field in ("taskOperations", "hostPolicies"):
            for owner, entries in value.items():
                if isinstance(entries, dict):
                    rows += [(field, owner, key, _text(entry)) for key, entry in entries.items()] or [(field, owner, "", "null")]
                else:
                    rows.append((field, "", owner, _text(entries)))
        elif isinstance(value, dict):
            rows += [(field, "", key, _text(entry)) for key, entry in value.items()]
        else:
            rows.append(("field", "", field, _text(value)))
    db.execute("DELETE FROM session_records")
    db.executemany("INSERT INTO session_records(collection,owner,key,json) VALUES(?,?,?,?)", rows)
    db.execute("UPDATE state_documents SET json=? WHERE kind=?",
               (_text({key: value for key, value in state.items() if key in HISTORY}), DOCUMENT))
