// Pure HTTP and timing model for the resolver benchmark.
'use strict';

const torch = require('./torch.cjs');
const HOSTS = ['pypi.org', 'files.pythonhosted.org', ...torch.hosts];

function representation(path, h, method) {
  const authority = h[':authority'] ?? h.host ?? '';
  const host = authority.replace(/:443$/, '');
  if (torch.hosts.includes(host)) return torch.representation(host, path, method, h);
  if (!HOSTS.includes(host) || !/^\/(?!\/)/.test(path) ||
      'authorization' in h || 'cookie' in h || 'proxy-authorization' in h) {
    throw Error('Expected anonymous PyPI request in origin form');
  }
  for (const key of Object.keys(h)) {
    if (key.startsWith('if-') && !['if-range', 'if-none-match', 'if-modified-since'].includes(key)) {
      throw Error('Unsupported precondition');
    }
  }
  return [host, path, h.accept ?? '*/*', h['accept-encoding'] ?? 'identity'];
}

function notModified(h, headers) {
  if (h['if-none-match'] !== undefined) {
    if (h['if-none-match'].trim() === '*') return true;
    if (!headers.etag) return false;
    // A quoted opaque tag may contain a comma.
    const tags = h['if-none-match'].match(/(?:W\/)?"[^"]*"/g) ?? [];
    return tags.some(t => t.replace(/^W\//, '') === headers.etag.replace(/^W\//, ''));
  }
  return Date.parse(headers['last-modified']) <= Date.parse(h['if-modified-since']);
}

// Return [start, end), null for an ignored range, or [] for an unsatisfiable one.
function interval(range, size) {
  const m = /^bytes=(\d*)-(\d*)$/i.exec(range);
  if (!m || (!m[1] && !m[2])) return null;
  if (!m[1]) {
    return size && Number(m[2]) ? [Math.max(0, size - Number(m[2])), size] : [];
  }
  const start = Number(m[1]);
  if (m[2] && Number(m[2]) < start) return null;
  if (start >= size) return [];
  return [start, m[2] ? Math.min(Number(m[2]) + 1, size) : size];
}

function plan(method, h, entry) {
  if (torch.hosts.includes(entry.rep?.[0])) {
    if (entry.rep[2] !== method) throw Error('Recording method mismatch');
    return torch.plan(entry);
  }
  let {status, headers, size} = entry;
  if (!['GET', 'HEAD'].includes(method)) throw Error('Unsupported method');
  let out = {...headers, 'accept-ranges': 'bytes'};
  let start = 0;
  let length = size;
  if (status === 200) {
    if (notModified(h, headers)) return {status: 304, out, start, length: 0};
    const ir = h['if-range'];
    // Honor an exact strong entity tag. Conservatively ignore date ranges.
    if (method === 'GET' && (!ir || (ir.startsWith('"') && ir === headers.etag))) {
      const bounds = interval(h.range, size);
      if (bounds) {
        if (!bounds.length) {
          return {status: 416, out: {'content-range': 'bytes */' + size, 'content-length': 0},
            start, length: 0};
        }
        status = 206;
        start = bounds[0];
        length = bounds[1] - start;
        out['content-range'] = 'bytes ' + start + '-' + (bounds[1] - 1) + '/' + size;
      }
    }
  }
  out['content-length'] = length;
  return {status, out, start, length: method === 'HEAD' ? 0 : length};
}

class Pool {
  constructor(width) {
    this.free = width;
    this.pending = new Set();
  }
  async take(signal) {
    signal.throwIfAborted();
    if (this.free) {
      this.free--;
      return;
    }
    await new Promise((resolve, reject) => {
      const wake = () => {
        signal.removeEventListener('abort', cancel);
        this.pending.delete(wake);
        resolve();
      };
      const cancel = () => {
        this.pending.delete(wake);
        reject(signal.reason);
      };
      this.pending.add(wake);
      signal.addEventListener('abort', cancel, {once: true});
    });
    // The caller owns the slot even if it was aborted after wake().
  }
  release() {
    const first = this.pending.values().next().value;
    if (first) first();
    else this.free++;
  }
}

async function transfer(p, model, io) {
  const base = io.now() + model.latencyMs;
  await io.at(base);
  io.headers(p);
  for (let sent = 0; sent < p.length;) {
    const n = Math.min(model.chunk, p.length - sent);
    const data = await io.read(p.start + sent, n);
    sent += n;
    await io.at(base + 1000 * sent / model.bytesPerSecond);
    await io.write(data);
  }
}

function rebase(out, now) {
  const date = new Date(now).toUTCString();
  const old = Date.parse(out.date);
  const expires = Date.parse(out.expires);
  if (Number.isFinite(old) && Number.isFinite(expires)) {
    return {...out, date, expires: new Date(Date.parse(date) + expires - old).toUTCString()};
  }
  return {...out, date};
}

module.exports = {rebase, HOSTS, representation, plan, Pool, transfer};
