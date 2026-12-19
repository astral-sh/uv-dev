'use strict';

// Exact recordings for Langflow's large PyTorch wheels. Keep the encoded
// filename, method, validators, range and response framing intact.
const index = 'download.pytorch.org';
const hosts = [index, 'download-r2.pytorch.org'];
const allowed = new Set(['accept', 'accept-encoding', 'accept-language',
  'user-agent', 'cache-control', 'pragma', 'range',
  'if-range', 'if-none-match', 'if-modified-since']);
const absent = new Set(['origin', 'access-control-request-headers', 'access-control-request-method']);
// Transport headers are specific to the proxy connection.
const transport = new Set([':method', ':path', ':scheme', ':authority', 'host',
  'connection', 'proxy-connection', 'te', 'priority']);

function representation(host, path, method, h) {
  const listing = host === index && /^\/whl\/cpu\/(torch|torchvision)(?:\/(?:index\.html)?)?$/.test(path);
  const wheel = /^\/whl\/cpu\/(?:torch|torchvision)-[0-9][\w.!+-]*-[\w.]+-[\w.]+-[\w.]+\.whl(?:\.metadata)?$/
    .test(path.replace(/%2b/ig, '+'));
  if (!hosts.includes(host) || !(listing || wheel) || path.includes('..') ||
      !['GET', 'HEAD'].includes(method)) throw Error('Unsupported PyTorch route');
  for (const key of ['host', ':authority']) {
    if (h[key] !== undefined && h[key].replace(/:443$/, '') !== host) throw Error('Authority mismatch');
  }
  const forward = {};
  for (const key of Object.keys(h).sort()) {
    if (transport.has(key) || (key === 'content-length' && h[key] === '0')) continue;
    if (!allowed.has(key) || typeof h[key] !== 'string') throw Error('Unsupported PyTorch request header');
    forward[key] = h[key];
  }
  return [host, path, method, forward];
}

function canVary(key) {
  return key === '' || allowed.has(key) || absent.has(key);
}

function plan({rep, status, headers, size}) {
  if ((rep[2] === 'HEAD' || status === 304) && size) throw Error('Unexpected response body');
  return {status, out: headers, start: 0, length: size};
}

// A new range or conditional request must describe the same entity as
// earlier recordings. Run outside timing during freeze and replay startup.
async function validate(entries, sliceHash) {
  const dimensions = new Map();
  for (const {rep: [host, path], headers} of entries) {
    if (!hosts.includes(host)) continue;
    const resource = JSON.stringify([host, path]);
    if (!dimensions.has(resource)) dimensions.set(resource, new Set());
    for (const key of (headers.vary ?? '').toLowerCase().split(',').map(s => s.trim())) {
      if (!canVary(key)) throw Error('Unsupported Vary');
      if (key && key !== 'range' && !key.startsWith('if-')) dimensions.get(resource).add(key);
    }
  }
  const groups = new Map();
  for (const {rep, status, headers, size, blob} of entries) {
    const [host, path, method, h] = rep;
    if (!hosts.includes(host)) continue;
    if (JSON.stringify(representation(host, path, method, h)) !== JSON.stringify(rep)) {
      throw Error('Noncanonical PyTorch key');
    }
    plan({rep, status, headers, size});
    // Keep representation variants separate. Range and conditional headers
    // select a part or test a validator of the underlying representation.
    const resource = JSON.stringify([host, path]);
    const variant = JSON.stringify([resource, ...Array.from(dimensions.get(resource), k => h[k])]);
    if (!groups.has(variant)) groups.set(variant, {conditions: [], slices: []});
    const g = groups.get(variant);
    const agree = (key, value) => {
      if (value === undefined) return;
      if (g[key] !== undefined && g[key] !== value) throw Error('PyTorch entity changed: ' + key);
      g[key] = value;
    };
    const length = headers['content-length'] === undefined ? undefined : Number(headers['content-length']);
    if (length !== undefined && (!Number.isSafeInteger(length) || length < 0 ||
        (method !== 'HEAD' && status !== 304 && length !== size))) throw Error('Invalid Content-Length');
    if (status !== 416) {
      agree('etag', headers.etag);
      agree('modified', headers['last-modified']);
      agree('encoding', status === 304 ? headers['content-encoding'] : headers['content-encoding'] ?? 'identity');
    }
    agree('status', [206, 304, 416].includes(status) ? 200 : status);
    switch (status) {
      case 200:
        agree('total', method === 'GET' ? size : length);
        if (!/^"[^"]*"$/.test(headers.etag ?? '')) g.missingStrongTag = true;
        if (method === 'GET') { agree('fullBody', blob); g.slices.push({start: 0, end: size, blob}); }
        break;
      case 206: {
        const m = /^bytes (\d+)-(\d+)\/(\d+)$/.exec(headers['content-range']);
        const [a, b, n] = m?.slice(1).map(Number) ?? [];
        if (!h.range || ![a, b, n].every(Number.isSafeInteger) || !(a <= b && b < n) ||
            (method === 'GET' && b - a + 1 !== size) || !/^"[^"]*"$/.test(headers.etag ?? '')) {
          throw Error('Unverifiable partial response');
        }
        agree('total', n);
        if (method === 'GET') { agree('slice ' + a + '-' + b, blob); g.slices.push({start: a, end: b + 1, blob}); }
        g.partial = true;
        break;
      }
      case 416: {
        const m = /^bytes \*\/(\d+)$/.exec(headers['content-range']);
        if (!h.range || !m || !Number.isSafeInteger(+m[1])) throw Error('Invalid 416');
        agree('total', +m[1]);
        break;
      }
      case 304:
        agree('total', length);
        g.conditions.push(h);
        break;
      default:
        if (status >= 300 && status < 400) {
          if (!headers.location) throw Error('Missing redirect location');
          agree('location', headers.location);
        }
    }
  }
  for (const g of groups.values()) {
    if (g.partial && g.missingStrongTag) throw Error('Mixed partial data without a strong validator');
    // Check even partially overlapping byte ranges. Keep the previous slice
    // extending furthest right. Other overlaps follow by transitivity.
    let cover;
    for (const s of g.slices.sort((a, b) => a.start - b.start || b.end - a.end)) {
      if (cover && s.start < cover.end && !(s.start === cover.start && s.blob === cover.blob)) {
        const end = Math.min(s.end, cover.end);
        const a = await sliceHash(cover.blob, s.start - cover.start, end - cover.start);
        const b = await sliceHash(s.blob, 0, end - s.start);
        if (a !== b) throw Error('Overlapping response bytes differ');
      }
      if (!cover || s.end > cover.end) cover = s;
    }
    for (const h of g.conditions) {
      const tag = h['if-none-match'];
      const tags = tag?.match(/(?:W\/)?"[^"]*"/g) ?? [];
      const weak = s => s?.replace(/^W\//, '');
      const agrees = tag !== undefined
        ? tag.trim() === '*' || tags.some(t => weak(t) === weak(g.etag))
        : Date.parse(h['if-modified-since']) >= Date.parse(g.modified);
      if (!g.slices.length || !agrees) throw Error('304 without the matching representation');
    }
  }
}

module.exports = {hosts, representation, canVary, plan, validate};
