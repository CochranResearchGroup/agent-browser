// Exercise family playbooks against bundled observations only.
import { readFileSync } from 'node:fs';

function readFixtureMatch() {
  try {
    return JSON.parse(readFileSync(0, 'utf8'));
  } catch {
    return null;
  }
}

const fixtureRoutes = new Map([
  ['fixture:capabilities/read-design-status', {
    workspaceRef: 'fixture:identities/team',
    methodRef: 'fixture:methods/poster-browser',
    source: 'templates/poster-studio-observations.synthetic.json',
    requiresStatus: true,
  }],
  ['fixture:capabilities/canva-find-named-design', {
    workspaceRef: 'fixture:identities/canva-studio',
    methodRef: 'fixture:methods/canva-connect',
    source: 'templates/canva-observations.synthetic.json',
    requiresStatus: false,
  }],
]);

function inspect(match, title, confirmedRef) {
  const capabilityRef = match?.capability?.ref;
  const route = fixtureRoutes.get(capabilityRef);
  if (
    !title ||
    match?.status !== 'matched' ||
    match.evidenceScope !== 'synthetic' ||
    match.nextAction !== 'inspect_fixture' ||
    !route ||
    (route.requiresStatus && confirmedRef !== undefined) ||
    match.identities?.length !== 1 ||
    match.identities[0]?.ref !== route.workspaceRef ||
    match.methods?.length !== 1 ||
    match.methods[0]?.ref !== route.methodRef
  ) {
    return { outcome: 'fixture_route_required' };
  }

  const { workspaceRef, methodRef, source, requiresStatus } = route;
  const evidence = new URL(`../${source}`, import.meta.url);
  const fixture = JSON.parse(readFileSync(evidence, 'utf8'));
  const coverage = {
    evidenceScope: 'synthetic',
    capabilityRef,
    workspaceRef,
    methodRef,
    source,
    limitations: [
      'installed_workflow_unverified',
      'peer_concurrency_unverified',
      'mutation_and_recovery_unverified',
    ],
  };

  if (fixture.workspaceRef !== workspaceRef) return { ...coverage, outcome: 'workspace_mismatch' };

  // Search is the shared routine. Read details only after resolving one exact result.
  const results = fixture.searchResults.filter((result) =>
    result.title === title &&
    (result.workspaceRef ?? fixture.workspaceRef) === workspaceRef &&
    (confirmedRef === undefined || result.resourceRef === confirmedRef));
  if (results.length === 0) return { ...coverage, outcome: 'design_missing' };
  if (results.length !== 1) return { ...coverage, outcome: 'ambiguous_design' };

  const { resourceRef } = results[0];
  const details = fixture.details[resourceRef];
  if (
    details?.resourceRef !== resourceRef ||
    details.workspaceRef !== workspaceRef ||
    details.title !== title ||
    (requiresStatus && !details.status)
  ) {
    return { ...coverage, outcome: 'details_unverified' };
  }

  return {
    ...coverage,
    outcome: 'verified',
    observation: { resourceRef, title, ...(requiresStatus && { status: details.status }) },
  };
}

const [, , title, confirmedRef, ...extra] = process.argv;
const report = inspect(readFixtureMatch(), extra.length === 0 ? title : undefined, confirmedRef);
console.log(JSON.stringify(report));
if (report.outcome === 'fixture_route_required') process.exitCode = 2;
else if (report.outcome !== 'verified') process.exitCode = 1;
