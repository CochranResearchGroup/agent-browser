# Worktree closeout

- Before closing a registered worktree, run:

  ```bash
  pnpm run worktree:closeout inspect \
    --worktree <path> \
    --repository-root <path>
  ```

  The command is advisory and returns the exact worktree identity, candidate
  obligations, and supported dispositions without applying an effect.
- Record one explicit `retain`, `archive`, or `discard` disposition for every
  pinned candidate in the inspection request, then use `begin` to create or
  join the repository-scoped durable operation. A second process must join the
  same request instead of copying or removing the checkout independently.
- Run `apply` without `--apply` to inspect consequences. Use `apply --apply`
  only for the reviewed operation. Interrupted archive or removal work resumes
  the same operation with `--recover`; changed dispositions start no effect and
  return a typed conflict.
- Use `lookup-archive --candidate-id <id>` to resolve a completed archive from
  a fresh process. The locator is separate from the preserved candidate bytes
  and is verified before reuse.
- Use the helper only for the reviewed closeout of the named checkout. Keep
  custody of another active lane, an active candidate build, and runtime,
  install, or production authority outside this helper.
  Raw `git worktree remove` remains an explicit bypass and does not create a
  governed closeout receipt.
