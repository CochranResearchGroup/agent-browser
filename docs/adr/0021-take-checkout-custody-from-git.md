# Take checkout custody from Git

Agent Browser treated `docs/dev/active-lanes.yaml` as the live discovery and admission record for development checkouts. Agents did not keep that ledger current, and no tool wrote it from Git or GitHub, so admission began freezing on stale catalog claims. Checkout custody now comes from live Git worktrees, dirty state, refs, and pull requests. Work-item intent comes from GitHub Issues. The historical YAML file is not admission authority.

## Considered Options

- Keep the YAML catalog and add a deterministic writer.
- Keep requiring agents to update the catalog by hand.
- Take custody from Git and intent from Issues, and leave any generated projection for later.

## Consequences

Admission reports a stale YAML file or a stale issue join as drift. Duplicate checkouts, shared checkout edits, unexplained dirty work, and overlapping writers still stop. A later helper may project Git and Issues, but admission does not wait for that helper.
