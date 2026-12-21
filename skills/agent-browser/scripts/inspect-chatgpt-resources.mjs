// Resolve only bundled resource observations after synthetic family discovery.
import { readFileSync } from 'node:fs';

const kinds = new Map([
  ['fixture:capabilities/chatgpt-find-custom-gpt', 'custom_gpt'],
  ['fixture:capabilities/chatgpt-find-project', 'project'],
]);
const identities = new Set(['chatgpt.sample-personal', 'chatgpt.sample-team']);
const source = 'templates/chatgpt-resources.synthetic.json';

function readFixtureMatch() {
  try {
    return JSON.parse(readFileSync(0, 'utf8'));
  } catch {
    return null;
  }
}

function inspect(match, identityId, title, confirmedRef) {
  const capabilityRef = match?.capability?.ref;
  const resourceKind = kinds.get(capabilityRef);
  const workspaceRef = `fixture:identities/${identityId}`;
  if (
    !resourceKind ||
    match.status !== 'matched' ||
    match.evidenceScope !== 'synthetic' ||
    match.nextAction !== 'inspect_fixture' ||
    match.application?.id !== 'chatgpt' ||
    !identities.has(identityId) ||
    !Array.isArray(match.identities) ||
    !match.identities.some((identity) => identity?.id === identityId && identity.ref === workspaceRef) ||
    match.methods?.length !== 1 ||
    match.methods[0]?.ref !== 'fixture:methods/chatgpt.browser'
  ) {
    return { outcome: 'fixture_route_required' };
  }

  const { observations } = JSON.parse(readFileSync(new URL(`../${source}`, import.meta.url), 'utf8'));
  const resources = observations
    .filter((record) =>
      record.workspaceRef === workspaceRef && record.kind === resourceKind && record.accessible === true)
    .map(({ kind, title, resourceRef }) => ({ kind, title, resourceRef }));
  const coverage = {
    evidenceScope: 'synthetic',
    capabilityRef,
    workspaceRef,
    methodRef: 'fixture:methods/chatgpt.browser',
    source,
    limitations: ['installed_workspace_listing_unverified', 'fresh_gpt_conversation_unverified'],
  };

  if (title === undefined) return { ...coverage, outcome: 'listed', resources };

  const candidates = resources.filter((record) =>
    record.title === title && (confirmedRef === undefined || record.resourceRef === confirmedRef));
  if (candidates.length === 0) return { ...coverage, outcome: 'resource_missing' };
  if (candidates.length > 1) return { ...coverage, outcome: 'ambiguous_resource', candidates };
  return { ...coverage, outcome: 'resolved', resource: candidates[0] };
}

const [, , identityId, title, confirmedRef, ...extra] = process.argv;
const report = extra.length === 0
  ? inspect(readFixtureMatch(), identityId, title, confirmedRef)
  : { outcome: 'fixture_route_required' };
console.log(JSON.stringify(report));
if (report.outcome === 'fixture_route_required') process.exitCode = 2;
else if (!['listed', 'resolved'].includes(report.outcome)) process.exitCode = 1;
