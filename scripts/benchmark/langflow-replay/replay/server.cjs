#!/usr/bin/env node
// Node.js 22. No third-party modules.
'use strict';
const fs = require('node:fs');
const {join} = require('node:path');
const {createHash} = require('node:crypto');
const {pipeline} = require('node:stream/promises');
const {setTimeout: sleep} = require('node:timers/promises');
const {once} = require('node:events');
const {NGHTTP2_CANCEL} = require('node:http2').constants;
const torch = require('./torch.cjs');
const {rebase, HOSTS, representation, plan, Pool, transfer} = require('./model.cjs');

const [mode, root, port, cert, key] = process.argv.slice(2);
if (!root || !['capture', 'freeze', 'replay'].includes(mode)) {
  throw Error('Expected capture|replay ROOT PORT CERT KEY, or freeze ROOT');
}
const model = Object.freeze({
  latencyMs: 20, bytesPerSecond: 4 * 1024 * 1024, chunk: 65536, width: 16,
});
const pool = new Pool(model.width);
const manifest = join(root, 'manifest.json');
const bodyDir = join(root, 'blobs');
const records = join(root, 'records');
const directory = new Map();
const inflight = new Map();
const small = new Map();
const events = [];
const invalid = [];
let active = 0;

const sha = () => createHash('sha256');
const digest = s => sha().update(s).digest('hex');
const idFor = rep => digest(JSON.stringify(rep));
const log = data => fs.writeSync(1, JSON.stringify(data) + '\n');

async function hashFile(path, options) {
  const check = sha();
  for await (const buf of fs.createReadStream(path, options)) check.update(buf);
  return check.digest('hex');
}

async function load() {
  let entries;
  let fingerprint = null;
  if (mode === 'replay') {
    const data = fs.readFileSync(manifest);
    fingerprint = digest(data);
    if (fingerprint !== process.env.SNAPSHOT_SHA) throw Error('SNAPSHOT_SHA mismatch');
    entries = JSON.parse(data);
  } else {
    if (fs.existsSync(manifest)) throw Error('Snapshot already frozen. Clone before extending.');
    for (const dir of [bodyDir, records]) fs.mkdirSync(dir, {recursive: true});
    entries = fs.readdirSync(records).filter(f => f.endsWith('.json')).sort()
      .map(f => JSON.parse(fs.readFileSync(join(records, f))));
  }
  const checked = new Set();
  for (const entry of entries) {
    const {id, blob, size, rep} = entry;
    if (entry.schema !== 2 || directory.has(id) || idFor(rep) !== id || !/^[0-9a-f]{64}$/.test(blob)) {
      throw Error('Invalid manifest entry');
    }
    directory.set(id, entry);
    const file = join(bodyDir, blob);
    if (fs.statSync(file).size !== size) throw Error('Bad size for ' + blob);
    if (!checked.has(blob)) {
      checked.add(blob);
      let hash;
      if (mode === 'replay' && size <= 256 * 1024) {
        const bytes = fs.readFileSync(file);
        small.set(blob, bytes);
        hash = digest(bytes);
      } else hash = await hashFile(file);
      if (hash !== blob) throw Error('Corrupt blob ' + blob);
    }
  }
  if (mode !== 'capture') {
    await torch.validate(entries, (blob, start, end) =>
      hashFile(join(bodyDir, blob), {start, end: end - 1}));
  }
  if (mode === 'freeze') {
    const bytes = JSON.stringify(entries);
    fs.writeFileSync(manifest, bytes, {flag: 'wx'});
    fingerprint = digest(bytes);
  }
  return fingerprint;
}

async function capture(rep, id) {
  if (mode !== 'capture') throw Error('Missing ' + JSON.stringify(rep));
  const [hostname, path, third, fourth] = rep;
  const exact = torch.hosts.includes(hostname);
  const tmp = join(bodyDir, id + '.tmp');
  const {request} = require('node:https');
  const req = request({hostname, path, method: exact ? third : 'GET',
    headers: exact ? fourth : {
      accept: third, 'accept-encoding': fourth, 'user-agent': 'uv-resolver-benchmark',
    }});
  req.setTimeout(120000, () => req.destroy(Error('Origin timeout')));
  // Keep an error listener after receiving headers too.
  req.on('error', () => {});
  const pending = once(req, 'response');
  req.end();
  const [res] = await pending;
  try {
    if (![200, 301, 302, 303, 307, 308, 404, 410].includes(res.statusCode) &&
        !(exact && [206, 304, 416].includes(res.statusCode))) {
      throw Error('Unexpected origin status ' + res.statusCode);
    }
    const vary = (res.headers.vary ?? '').toLowerCase().split(',').map(s => s.trim());
    // Origin may vary on Origin: reject clients sending it below.
    if (vary.some(k => exact ? !torch.canVary(k) : !['', 'accept', 'accept-encoding', 'range', 'origin'].includes(k)) ||
        res.headers['set-cookie'] || /\b(private|no-store)\b/i.test(res.headers['cache-control'])) {
      throw Error('Unsupported private or varying response: ' + JSON.stringify(vary));
    }
    if (!Number.isFinite(Date.parse(res.headers.date))) throw Error('Expected an origin Date');
    // The pinned uv uses a fixed ten-minute Last-Modified heuristic.
    // Rebasing Date leaves its lifetime and opaque validators intact.
    if (!exact && !res.headers['cache-control'] && !res.headers.expires) {
      throw Error('Need explicit freshness to rebase Date');
    }
    const headers = {};
    for (const k of ['cache-control', 'age', 'date', 'expires', 'content-type', 'content-encoding', 'etag', 'last-modified',
      'location', 'vary', 'x-pypi-last-serial', 'x-pypi-file-project',
      'x-pypi-file-version', 'x-pypi-file-python-version', 'x-pypi-file-package-type']) {
      if (k in res.headers) headers[k] = res.headers[k];
    }
    if (exact) {
      for (const k of ['accept-ranges', 'content-range', 'content-length']) {
        if (k in res.headers) headers[k] = res.headers[k];
      }
    }
    await pipeline(res, fs.createWriteStream(tmp));
    const size = fs.statSync(tmp).size;
    const blob = await hashFile(tmp);
    fs.renameSync(tmp, join(bodyDir, blob));
    const entry = {schema: 2, id, rep, status: res.statusCode, headers, size, blob};
    const record = join(records, id);
    fs.writeFileSync(record + '.tmp', JSON.stringify(entry));
    fs.renameSync(record + '.tmp', record + '.json');
    directory.set(id, entry);
    return entry;
  } finally {
    res.destroy();
    fs.rmSync(tmp, {force: true});
  }
}

function lookup(rep, id) {
  if (directory.has(id)) return directory.get(id);
  if (!inflight.has(id)) {
    inflight.set(id, capture(rep, id).finally(() => inflight.delete(id)));
  }
  return inflight.get(id);
}

const now = () => performance.now();
async function handle(req, res) {
  active++;
  const ctl = new AbortController();
  const {signal} = ctl;
  const abort = () => ctl.abort();
  req.on('aborted', abort).on('error', abort);
  res.on('close', () => { if (!res.writableFinished) abort(); }).on('error', abort);
  // Node ends the raw writable side on receipt of HEAD. In that case a
  // CANCEL before res.end() need not emit 'aborted' or close the response.
  const stream = req.stream;
  if (stream) {
    const checkReset = () => { if (stream.rstCode === NGHTTP2_CANCEL) abort(); };
    stream.once('close', checkReset);
    checkReset();
  }
  if (req.aborted || res.destroyed) abort();
  const event = {received: now(), method: req.method, http: req.httpVersion,
    range: req.headers.range, queuedBodyBytes: 0};
  events.push(event);
  let slot = false;
  let fd;
  try {
    if ('origin' in req.headers) throw Error('Origin unsupported');
    if (!['GET', 'HEAD'].includes(req.method)) throw Error('Expected GET or HEAD');
    const rep = representation(req.url, req.headers, req.method);
    event.id = idFor(rep);
    const entry = await lookup(rep, event.id);
    const p = plan(req.method, req.headers, entry);
    event.status = p.status;
    event.modeledServiceMs = model.latencyMs + p.length * 1000 / model.bytesPerSecond;
    event.queued = now();
    await pool.take(signal);
    slot = true;
    event.admitted = now();
    await transfer(p, model, {
      now,
      at: async t => {
        if (mode === 'replay') {
          for (let delay; (delay = t - now()) > 0;) await sleep(Math.ceil(delay), null, {signal});
        }
        signal.throwIfAborted();
      },
      headers: () => {
        event.headers = now();
        res.writeHead(p.status, rebase(p.out, Date.now()));
        res.flushHeaders();
      },
      read: async (pos, n) => {
        signal.throwIfAborted();
        if (small.has(entry.blob)) return small.get(entry.blob).subarray(pos, pos + n);
        fd ??= await fs.promises.open(join(bodyDir, entry.blob), 'r');
        const buf = Buffer.allocUnsafe(n);
        for (let off = 0; off < n;) {
          const {bytesRead} = await fd.read(buf, off, n - off, pos + off);
          if (!bytesRead) throw Error('Truncated blob');
          off += bytesRead;
        }
        return buf;
      },
      write: async buf => {
        const ready = res.write(buf);
        event.queuedBodyBytes += buf.length;
        if (!ready) await once(res, 'drain', {signal});
      },
    });
    signal.throwIfAborted();
    await Promise.all([once(res, 'finish', {signal}), Promise.resolve().then(() => res.end())]);
  } catch (err) {
    if (signal.aborted && (err === signal.reason || err.name === 'AbortError')) {
      event.cancelled = true;
    } else {
      invalid.push(event.error = String(err));
    }
    res.destroy();
  } finally {
    event.finished = now();
    if (slot) pool.release();
    try { await fd?.close(); } finally { active--; }
  }
}

async function serve(sha256) {
  const tls = require('node:http2').createSecureServer({
    allowHTTP1: true, cert: fs.readFileSync(cert), key: fs.readFileSync(key),
  }, (req, res) => {
    handle(req, res).catch(err => invalid.push(String(err)));
  });
  tls.on('tlsClientError', err => {
    // A cancelled speculative connection can reset before its TLS handshake completes.
    if (err.code !== 'ECONNRESET') invalid.push(String(err));
  });
  tls.on('sessionError', err => { if (err.code !== 'ECONNRESET') invalid.push(String(err)); });
  tls.listen(0, '127.0.0.1');
  await once(tls, 'listening');

  const proxy = require('node:http').createServer((_req, res) => {
    invalid.push('Expected CONNECT');
    res.writeHead(405).end();
  });
  proxy.on('connect', (req, client, head) => {
    client.on('error', () => {});
    if (!HOSTS.some(h => req.url === h + ':443') || 'proxy-authorization' in req.headers) {
      invalid.push('Rejected CONNECT');
      client.end('HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n');
      return;
    }
    const local = require('node:net').connect(tls.address().port, '127.0.0.1', () => {
      client.write('HTTP/1.1 200 Connection Established\r\n\r\n');
      if (head.length) local.write(head);
      client.pipe(local).pipe(client);
    });
    client.setNoDelay();
    local.setNoDelay();
    client.on('close', () => local.destroy());
    local.on('error', err => {
      if (err.code !== 'ECONNRESET' && err.code !== 'EPIPE') invalid.push(String(err));
      client.destroy();
    });
  });
  proxy.listen(Number(port), '127.0.0.1');
  await once(proxy, 'listening');
  process.once('SIGTERM', async () => {
    proxy.close();
    tls.close();
    // Called after the client has exited.
    do { await sleep(50); } while (active);
    log({summary: {requests: events.length, invalid}});
    for (const event of events) log(event);
    process.exit(invalid.length ? 1 : 0);
  });
  log({ready: mode, sha256, node: process.version, model, port: proxy.address().port});
}

load().then(hash => mode === 'freeze' ? log({sha256: hash}) : serve(hash))
  .catch(err => { console.error(err); process.exit(1); });
