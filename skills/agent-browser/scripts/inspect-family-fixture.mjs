// Exercise the Poster Studio playbook against bundled observations only.
import { readFileSync } from 'node:fs';

function readFixtureMatch() {
  try {
    return JSON.parse(readFileSync(0, 'utf8'));
  } catch {
    return null;
  }
}

function inspect(match, title) {
  const workspaceRef = 'fixture:identities/team';
  const methodRef = 'fixture:methods/poster-browser';
  if (
    !title ||
    match?.status !== 'matched' ||
    match.evidenceScope !== 'synthetic' ||
    match.nextAction !== 'inspect_fixture' ||
    match.capability?.ref !== 'fixture:capabilities/read-design-status' ||
    match.identities?.length !== 1 ||
    match.identities[0]?.ref !== workspaceRef ||
    match.methods?.length !== 1 ||
    match.methods[0]?.ref !== methodRef
  ) {
    return { outcome: 'fixture_route_required' };
  }

  const evidence = new URL('../templates/poster-studio-observations.synthetic.json', import.meta.url);
  const fixture = JSON.parse(readFileSync(evidence, 'utf8'));
  const coverage = {
    evidenceScope: 'synthetic',
    capabilityRef: 'fixture:capabilities/read-design-status',
    workspaceRef,
    methodRef,
    source: 'templates/poster-studio-observations.synthetic.json',
    limitations: [
      'installed_workflow_unverified',
      'peer_concurrency_unverified',
      'mutation_and_recovery_unverified',
    ],
  };

  if (fixture.workspaceRef !== workspaceRef) return { ...coverage, outcome: 'workspace_mismatch' };

  // Search is the shared routine. Read details only after resolving one exact result.
  const results = fixture.searchResults.filter((result) => result.title === title);
  if (results.length === 0) return { ...coverage, outcome: 'design_missing' };
  if (results.length !== 1) return { ...coverage, outcome: 'ambiguous_design' };

  const { resourceRef } = results[0];
  const details = fixture.details[resourceRef];
  if (
    details?.resourceRef !== resourceRef ||
    details.workspaceRef !== workspaceRef ||
    details.title !== title ||
    !details.status
  ) {
    return { ...coverage, outcome: 'details_unverified' };
  }

  return {
    ...coverage,
    outcome: 'verified',
    observation: { resourceRef, title, status: details.status },
  };
}

const [, , title, ...extra] = process.argv;
const report = inspect(readFixtureMatch(), extra.length === 0 ? title : undefined);
console.log(JSON.stringify(report));
if (report.outcome === 'fixture_route_required') process.exitCode = 2;
else if (report.outcome !== 'verified') process.exitCode = 1;
