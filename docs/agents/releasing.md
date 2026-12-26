# Releasing

Releases are manual, single-PR affairs. There is no changesets automation. The maintainer controls the changelog voice and format.

Normal project work lands in this project's `origin` repository. Open release or feature PRs against the original upstream repository only when a maintainer explicitly asks for an upstream contribution.

Normal roadmap checkpoint work may update the local installed runtime and may
advance workspace version metadata for validation, but it is not a formal
release. Formal releases require explicit maintainer direction and qualification of
the supported browser workflows, native Remote View handoff, installation,
update and actionable diagnostics. Scope the release gate to promised behavior;
do not inherit a historical many-to-many Guacamole/RDP milestone.

To prepare a release:

1. Create a branch (e.g. `prepare-v0.24.0`)
2. Bump `version` in `package.json`
3. Run `pnpm version:sync` to update `cli/Cargo.toml`, `Cargo.lock`, and `packages/dashboard/package.json`
4. Write the changelog entry in `CHANGELOG.md` at the top, under a new `## <version>` heading, wrapped in `<!-- release:start -->` and `<!-- release:end -->` markers. Remove the `<!-- release:start -->` and `<!-- release:end -->` markers from the previous release entry so only the new release has markers.
5. Add a matching entry to `docs/src/app/changelog/page.mdx` at the top (below the `# Changelog` heading)
6. Validate the user-scoped install/update surface with `agent-browser install doctor` after installing or replacing the release candidate binary
7. Open a PR and merge to `main`

The `Release` workflow is manually dispatched. With `dry_run=true`, it builds
and verifies all 7 platform binaries without creating a GitHub release. With
`dry_run=false`, it creates or updates the GitHub release for the current
`package.json` version using the content between the `<!-- release:start -->`
and `<!-- release:end -->` markers in `CHANGELOG.md`. npm is not an
authoritative release target for this fork.

To validate the release workflow without creating a release, run the `Release` workflow manually from GitHub Actions with `dry_run` set to `true`. This builds the release binaries, verifies all expected artifacts, and skips GitHub release creation.

After installing a built release candidate locally, run `agent-browser install doctor`. Treat any nonzero result as an install drift or browser-build readiness issue before calling the release candidate validated.

## Writing the changelog

Review the git log since the last release and write the entry in `CHANGELOG.md`. Follow the existing format and voice. Group changes under `### New Features`, `### Bug Fixes`, `### Improvements`, etc. Bold the feature/fix name, then describe it concisely. Reference PR numbers in parentheses.

Wrap the release notes (everything between the `## <version>` heading and the previous version) in markers so CI can extract them for the GitHub release. Only the current release should have markers; remove the `<!-- release:start -->` and `<!-- release:end -->` markers from any previous release entry:

```markdown
## 0.24.1

<!-- release:start -->
### Bug Fixes

- Fixed **baz** not working when qux is enabled (#1235)

### Contributors

- @ctate
<!-- release:end -->

## 0.24.0

### New Features

- **Foo command** - Added `foo` command for bar (#1234)
```

Include a `### Contributors` section listing the GitHub usernames (with `@` prefix) of everyone who contributed to the release. Check the git log between the previous tag and HEAD to find them.

Do not prefix entries with commit hashes. Do not use the changesets `### Patch Changes` / `### Minor Changes` headings. Use descriptive section names instead.

## Docs changelog

The docs changelog at `docs/src/app/changelog/page.mdx` mirrors `CHANGELOG.md` but uses a slightly different format. Each entry uses:

- A `v` prefix on the version (e.g. `## v0.24.0`)
- A date line with the full date: `<p className="text-[#888] text-sm">March 30, 2026</p>`
- A `---` separator between entries

Match the existing style in that file.
