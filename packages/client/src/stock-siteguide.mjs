import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

const directory = new URL('../../../config/siteguides/stock/', import.meta.url);

function resource(name, revision) {
  if (!/^[a-z][a-z0-9_]*$/.test(name) || !/^v[1-9][0-9]*$/.test(revision)) {
    throw new Error('invalid guide reference');
  }
  return readFileSync(new URL(name + '-' + revision + '.json', directory));
}

export function start(name, revision) {
  revision ??= JSON.parse(readFileSync(new URL('defaults.json', directory)))[name];
  const digest = createHash('sha256').update(resource(name, revision)).digest('hex');
  return {name, revision, digest};
}

export function decide(pin, state, origin, origins) {
  const raw = resource(pin.name, pin.revision);
  if (createHash('sha256').update(raw).digest('hex') !== pin.digest) {
    throw new Error('pinned guide content changed');
  }
  const guide = JSON.parse(raw);
  if (guide.format !== 1 || guide.name !== pin.name || guide.revision !== pin.revision) {
    throw new Error('unsupported guide identity');
  }
  const transition = Object.hasOwn(guide.states, state) && guide.states[state];
  return transition && origins[transition.origin_role]?.includes(origin)
    ? transition.action : 'operator_handoff';
}
