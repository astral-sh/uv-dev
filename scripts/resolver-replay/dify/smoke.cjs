// Offline end-to-end replay test. Generates its own fixture and credentials.
'use strict';
const fs = require('node:fs');
const {join} = require('node:path');
const {tmpdir} = require('node:os');
const {spawn, execFileSync} = require('node:child_process');
const {createHash} = require('node:crypto');
const {once} = require('node:events');
const {setTimeout: sleep} = require('node:timers/promises');
const http = require('node:http');
const h2 = require('node:http2');
const tls = require('node:tls');
const assert = require('node:assert/strict');

async function tunnel(port, ca, protocol) {
  const req = http.request({
    hostname: '127.0.0.1', port, method: 'CONNECT', path: 'pypi.org:443',
  });
  const connected = once(req, 'connect');
  req.end();
  const [res, socket, head] = await connected;
  assert.equal(res.statusCode, 200);
  assert.equal(head.length, 0);
  const secure = tls.connect({socket, ca, servername:'pypi.org', ALPNProtocols:[protocol]});
  await once(secure, 'secureConnect');
  assert.equal(secure.alpnProtocol, protocol);
  assert.equal(secure.authorized, true);
  return secure;
}

async function response(session, headers) {
  const req = session.request({':path':'/artifact', ...headers});
  const [h] = await once(req, 'response');
  const parts = [];
  for await (const part of req) parts.push(part);
  return [h[':status'], Buffer.concat(parts)];
}

const sha = b => createHash('sha256').update(b).digest('hex');
async function test() {
  const root = fs.mkdtempSync(join(tmpdir(), 'uv-replay-'));
  let child;
  let session;
  try {
    const host = 'pypi.org';
    const rep = [host, '/artifact', '*/*', 'identity'];
    const size = 4 * 1024 * 1024;
    const bytes = Buffer.alloc(size, Buffer.from([33, 49, 55]));
    const entry = {schema:2, id:sha(JSON.stringify(rep)), rep, status:200, size,
      blob:sha(bytes), headers:{etag:'"e"', 'cache-control':'public, max-age=86400'}};
    fs.mkdirSync(join(root, 'blobs'));
    fs.mkdirSync(join(root, 'records'));
    fs.writeFileSync(join(root, 'blobs', entry.blob), bytes);
    fs.writeFileSync(join(root, 'records', entry.id + '.json'), JSON.stringify(entry));
    const certs = join(root, 'tls');
    execFileSync('sh', [join(__dirname, 'cert.sh'), certs], {stdio:'pipe'});
    const ca = fs.readFileSync(join(certs, 'ca.pem'));
    const cmd = join(__dirname, 'server.cjs');
    const {sha256} = JSON.parse(execFileSync(process.execPath, [cmd, 'freeze', root]));
    const out = join(root, 'events');
    async function launch() {
      const fd = fs.openSync(out, 'w');
      child = spawn(process.execPath,
        [cmd, 'replay', root, '0', join(certs, 'cert'), join(certs, 'key')],
        {env:{...process.env, SNAPSHOT_SHA:sha256}, stdio:['ignore',fd,'inherit']});
      fs.closeSync(fd);
      for (;;) {
        const log = fs.readFileSync(out, 'utf8');
        if (log.includes('\n')) return JSON.parse(log.split('\n')[0]).port;
        if (child.exitCode !== null || child.signalCode !== null) throw Error('Server exited');
        await sleep(10);
      }
    }
    async function stop(expectedCode) {
      const exit = once(child, 'exit');
      child.kill();
      assert.deepEqual(await exit, [expectedCode, null], fs.readFileSync(out, 'utf8'));
      child = null;
      return fs.readFileSync(out, 'utf8').trim().split('\n').map(s => JSON.parse(s)).slice(1);
    }
    async function connect(port) {
      const socket = await tunnel(port, ca, 'h2');
      session = h2.connect('https://' + host, {createConnection:() => socket});
    }
    const port = await launch();
    const socket = await tunnel(port, ca, 'http/1.1');
    socket.write('GET /artifact HTTP/1.1\r\nHost: pypi.org\r\nConnection: close\r\nRange: bytes=0-2\r\n\r\n');
    let raw = '';
    for await (const b of socket) raw += b.toString();
    assert.match(raw, /^HTTP\/1\.1 206 /);
    assert.equal(raw.split('\r\n\r\n')[1], '!17');

    await connect(port);
    const empty = Buffer.alloc(0);
    assert.deepEqual(await response(session, {':method':'HEAD'}), [200, empty]);
    assert.deepEqual(await response(session, {'if-none-match':'"e"'}), [304, empty]);
    assert.deepEqual(await response(session, {range:'bytes=-7'}), [206, bytes.subarray(-7)]);
    const cancel = session.request({':path':'/artifact'});
    await once(cancel, 'data');
    const closed = once(cancel, 'close');
    cancel.close(h2.constants.NGHTTP2_CANCEL);
    await closed;

    const ranges = await Promise.all(Array.from({length:36},
      () => response(session, {range:'bytes=3-262146'})));
    for (const value of ranges) assert.deepEqual(value, [206, bytes.subarray(3, 262147)]);
    session.destroy();
    const [{summary}, ...events] = await stop(0);
    assert.deepEqual(summary, {requests:41, invalid:[]});
    const [cancelled] = events.filter(e => e.cancelled);
    assert.ok(cancelled.queuedBodyBytes > 0 && cancelled.queuedBodyBytes < size);
    for (const e of events) {
      assert.ok(e.headers >= e.admitted + 20);
      if (!e.cancelled) assert.ok(e.finished >= e.admitted + e.modeledServiceMs);
    }
    const actions = events.flatMap(e => [[e.admitted,1],[e.finished,-1]])
      .sort(([a,x],[b,y]) => a - b || x - y);
    let n = 0;
    let peak = 0;
    for (const [,d] of actions) peak = Math.max(peak, n += d);
    assert.equal(n, 0);
    assert.ok(peak > 1 && peak <= 16);

    await connect(await launch());
    // Leave 16 response bodies unread so flow control occupies every slot.
    const blockers = Array.from({length:16}, () => session.request({':path':'/artifact'}));
    await Promise.all(blockers.map(req => once(req, 'response')));
    const head = session.request({':path':'/artifact', ':method':'HEAD'});

    // A lookup miss bypasses the pool. Its reset confirms receipt of
    // the preceding HEADERS on this session before we cancel the HEAD.
    const miss = session.request({':path':'/missing'});
    miss.on('error', () => {});
    miss.resume();
    await new Promise(resolve => miss.on('close', resolve));
    const headClosed = once(head, 'close');
    head.close(h2.constants.NGHTTP2_CANCEL);
    await headClosed;
    await Promise.all(blockers.map(req => {
      const done = once(req, 'end');
      req.resume();
      return done;
    }));
    session.destroy();
    const [failure, ...cancelEvents] = await stop(1);
    assert.equal(failure.summary.invalid.length, 1);
    const cancelledHead = cancelEvents.find(e => e.method === 'HEAD');
    assert.ok(cancelledHead.cancelled);
    assert.equal(typeof cancelledHead.queued, 'number');
    assert.equal(cancelledHead.admitted, undefined);
    assert.equal(cancelledHead.queuedBodyBytes, 0);
    assert.match(failure.summary.invalid.join(), /Missing/);
    console.log({requests:summary.requests, peak, missingFixtureRejected:true});
  } finally {
    session?.destroy();
    child?.kill('SIGKILL');
    fs.rmSync(root, {recursive:true, force:true});
  }
}

test().catch(err => { console.error(err); process.exitCode = 1; });
