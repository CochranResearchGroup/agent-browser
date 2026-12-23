import assert from 'node:assert/strict';
import { existsSync, renameSync, statSync, unlinkSync } from 'node:fs';
import { connect, createServer } from 'node:net';
import { join } from 'node:path';

// Forward the request to the real fixture runtime and discard its completed
// reply. The application can then independently attest the original effect.
export async function installReplyLossProxy(socketDir) {
  const canonical = join(socketDir, 'runtime-host.sock');
  const original = canonical + '.origin';
  assert(!existsSync(original), 'A fixture proxy already owns this socket');
  const originalInode = statSync(canonical).ino;
  renameSync(canonical, original);
  const sockets = new Set();
  let armedAction = null;
  let requests = 0;
  let drops = 0;
  let lastDroppedSuccess = null;

  const server = createServer(client => {
    const upstream = connect(original);
    for (const socket of [client, upstream]) {
      sockets.add(socket);
      socket.on('close', () => sockets.delete(socket));
    }
    const disconnect = () => {
      client.destroy();
      upstream.destroy();
    };
    client.on('error', disconnect);
    upstream.on('error', disconnect);
    let request = '';
    let response = '';
    let parsed = false;
    let drop = false;
    client.on('data', chunk => {
      if (!parsed) {
        request += chunk.toString();
        if (request.length > 1048576) return disconnect();
        const end = request.indexOf('\n');
        if (end !== -1) {
          parsed = true;
          const command = JSON.parse(request.slice(0, end));
          requests++;
          if (armedAction === command.action) {
            drop = true;
            armedAction = null;
          }
        }
      }
      upstream.write(chunk);
    });
    upstream.on('data', chunk => {
      if (!drop) {
        client.write(chunk);
        return;
      }
      response += chunk.toString();
      if (response.length > 8388608) return disconnect();
      const end = response.indexOf('\n');
      if (end !== -1) {
        lastDroppedSuccess = JSON.parse(response.slice(0, end)).success === true;
        drops++;
        disconnect();
      }
    });
    upstream.on('end', () => client.end());
    client.on('end', () => upstream.end());
  });
  try {
    await new Promise((resolve, reject) => {
      server.once('error', reject);
      server.listen(canonical, resolve);
    });
  } catch (error) {
    if (!existsSync(canonical) && statSync(original).ino === originalInode) {
      renameSync(original, canonical);
    }
    throw error;
  }
  const proxyInode = statSync(canonical).ino;
  return {
    arm(action) {
      assert.equal(armedAction, null);
      armedAction = action;
    },
    get requests() { return requests; },
    get drops() { return drops; },
    get lastDroppedSuccess() { return lastDroppedSuccess; },
    async restore() {
      for (const socket of sockets) socket.destroy();
      await new Promise(resolve => server.close(resolve));
      if (existsSync(canonical)) {
        assert.equal(statSync(canonical).ino, proxyInode);
        unlinkSync(canonical);
      }
      assert.equal(statSync(original).ino, originalInode);
      renameSync(original, canonical);
    },
  };
}
