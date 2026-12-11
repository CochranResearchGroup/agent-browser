import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { resolve } from 'node:path';
import { chromium } from 'playwright';

const build = resolve(process.argv[2] ?? 'packages/dashboard/out');
async function checkWorkspace(route) {
  const documentName = route === '/' ? 'index' : route.slice(1);
  const html = await readFile(resolve(build, documentName + '.html'), 'utf8');
  const script = [...html.matchAll(/<script[^>]* src="([^"]+\.js)"/g)].at(-1)?.[1];
  assert.ok(script, 'built dashboard references a workspace script');
  let documents = 0;
  let failures = 0;
  let missing = 'once';
  let authenticated = false;
  let pendingDocument;
  let authReads = 0;
  let holdFirstAuth = false;
  let releaseChunk;
  let chunkGate;
  let stalledDocuments = 0;
  const server = createServer(async (request, response) => {
    const path = new URL(request.url, 'http://localhost').pathname;
    if (path === route) {
      documents++;
      response.setHeader('content-type', 'text/html');
      if (missing === 'always' && documents === 2) {
        // The body is visible, but a slow response has delayed DOMContentLoaded.
        response.write(html);
        pendingDocument = response;
        return;
      }
      return response.end(html);
    }
    if (path === script && documents <= stalledDocuments && stalledDocuments > 0) {
      // The request stays pending and never emits a script error.
      return;
    }
    if (path === script && chunkGate) await chunkGate;
    if (path === "/api/dashboard-auth/status") {
      authReads++;
      if (holdFirstAuth && authReads === 1) return;
    }
    if (path === script && (missing === 'always' || (missing === 'once' && documents === 1))) {
      failures++;
      response.writeHead(404);
      return response.end();
    }
    if (authenticated && path === '/api/dashboard-auth/status') {
      response.writeHead(200, { 'content-type': 'application/json' });
      return response.end(JSON.stringify({ authenticated: true, user: {
        username: 'fixture', displayName: 'Fixture', role: 'operator', authenticationSource: 'ingress',
      } }));
    }
    if (path.startsWith('/api/')) {
      response.writeHead(401, { 'content-type': 'application/json' });
      return response.end('{"authenticated":false}');
    }
    try {
      const bytes = await readFile(resolve(build, '.' + path));
      response.setHeader('content-type', path.endsWith('.js') ? 'application/javascript' : path.endsWith('.css') ? 'text/css' : 'application/octet-stream');
      response.end(bytes);
    } catch {
      response.writeHead(404);
      response.end();
    }
  });
  await new Promise(done => server.listen(0, '127.0.0.1', done));
  let browser;
  try {
    browser = await chromium.launch({channel: 'chrome', executablePath: process.env.CHROME_EXECUTABLE_PATH});
    const page = await browser.newPage();
    await page.goto('http://127.0.0.1:' + server.address().port + route, {waitUntil:'commit'});
    await page.getByRole('button', {name:'Retry workspace access'}).waitFor({timeout:7000});
    assert.equal(failures, 1);
    assert.equal(documents, 2);

    documents = 0;
    missing = 'always';
    const persistent = await browser.newPage();
    await persistent.goto(page.url(), {waitUntil:'commit'});
    const retry = persistent.getByRole('button', {name:'Reload dashboard'});
    await retry.waitFor({timeout:7000});
    assert.equal(documents, 2);
    pendingDocument.end();
    missing = 'never';
    await retry.click();
    await persistent.getByRole('button', {name:'Retry workspace access'}).waitFor();
    assert.equal(documents, 3);

    if (route === '/') {
      chunkGate = new Promise(resolve => { releaseChunk = resolve; });
      authReads = 0;
      const delayed = await browser.newPage();
      const authRead = delayed.waitForResponse(response => new URL(response.url()).pathname === '/api/dashboard-auth/status', { timeout: 3000 });
      await delayed.goto(page.url(), {waitUntil:'commit'});
      try { await authRead; } finally { releaseChunk(); chunkGate = null; }
      await delayed.getByRole('button', {name:'Retry workspace access'}).waitFor();
      assert.equal(authReads, 1, 'hydration consumes the initial sign-in read only once');
      await delayed.close();

      const slowAuth = await browser.newPage();
      holdFirstAuth = true;
      authReads = 0;
      try {
        await slowAuth.goto(page.url(), {waitUntil:'commit'});
        await slowAuth.getByRole('button', {name:'Retry workspace access'}).waitFor({timeout:3500});
        assert.equal(authReads, 2, 'a stalled initial auth read yields to one fresh read');
      } finally {
        holdFirstAuth = false;
        await slowAuth.close();
      }

      documents = 0;
      stalledDocuments = 1;
      const stalled = await browser.newPage();
      try {
        await stalled.goto(page.url(), {waitUntil:'commit'});
        await stalled.getByRole('button', {name:'Retry workspace access'}).waitFor({timeout:9000});
        assert.equal(documents, 2, 'one recovery navigation replaces a silent startup request');
      } finally {
        stalledDocuments = 0;
        await stalled.close();
      }

      documents = 0;
      stalledDocuments = 2;
      const stillStalled = await browser.newPage();
      try {
        await stillStalled.goto(page.url(), {waitUntil:'commit'});
        const reload = stillStalled.getByRole('button', {name:'Reload dashboard'});
        await reload.waitFor({timeout:16000});
        assert.equal(documents, 2, 'a second stall leaves recovery under operator control');
        await reload.click();
        await stillStalled.getByRole('button', {name:'Retry workspace access'}).waitFor();
        assert.equal(documents, 3);
      } finally {
        stalledDocuments = 0;
        await stillStalled.close();
      }

      authenticated = true;
      chunkGate = new Promise(resolve => { releaseChunk = resolve; });
      const initialRail = await browser.newPage();
      try {
        const railRead = initialRail.waitForRequest(request =>
          new URL(request.url()).searchParams.get('projection') === 'rail', { timeout: 3000 });
        await initialRail.goto(page.url(), {waitUntil:'commit'});
        await railRead;
      } finally {
        releaseChunk();
        chunkGate = null;
        await initialRail.close();
        authenticated = false;
      }
    }

    documents = 0;
    const healthy = await browser.newPage();
    await healthy.goto(page.url());
    await healthy.getByRole('button', {name:'Retry workspace access'}).waitFor();
    await healthy.evaluate(() => new Promise(resolve => {
      const script = document.createElement('script');
      script.src = '/_next/static/chunks/missing-after-startup.js';
      script.onerror = () => resolve();
      document.head.append(script);
    }));
    assert.equal(documents, 1);
    assert.ok(await healthy.getByRole('button', {name:'Retry workspace access'}).isVisible());
    if (route === '/') {
      documents = 0;
      missing = 'once';
      authenticated = true;
      const workspace = await browser.newPage();
      await workspace.goto(page.url(), {waitUntil:'commit'});
      await workspace.getByPlaceholder('Find browser or tab').waitFor({timeout:7000});
      assert.equal(documents, 2);
    }
  } finally {
    await browser?.close();
    server.closeAllConnections();
    await new Promise(done => server.close(done));
  }
}

for (const route of process.argv[3] ? [process.argv[3]] : ['/', '/activity', '/browsers', '/service']) {
  await checkWorkspace(route);
}
