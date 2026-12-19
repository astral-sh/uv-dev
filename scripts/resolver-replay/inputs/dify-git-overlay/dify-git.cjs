// Optional Dify transport for the frozen registry benchmark.
'use strict';
const COMMIT = '27758e26f8f740d7525d5039c51a9e524b6e2b68';
const REPO = '/asukaminato0721/flask-restx';
const HOSTS = ['github.com', 'api.github.com', 'raw.githubusercontent.com'];
const MAX_UPLOAD = 8 * 1024 * 1024;

// Called after v2 representation() rejects credentials, cookies, unknown
// hosts and unsupported preconditions. No URL parsing or normalization.
function route([host, path], method, h) {
  if (!HOSTS.includes(host)) {
    if (!['GET', 'HEAD'].includes(method)) throw Error('Expected registry GET or HEAD');
    return null;
  }
  if (host === HOSTS[0]) {
    for (const key of Object.keys(h)) {
      if (key === 'range' || key.startsWith('if-')) throw Error('Conditional Git RPC');
    }
    for (const base of [REPO, REPO + '.git']) {
      if (method === 'GET' && path === base + '/info/refs?service=git-upload-pack')
        return 'application/x-git-upload-pack-advertisement';
      if (method === 'POST' && path === base + '/git-upload-pack' &&
          h['content-type'] === 'application/x-git-upload-pack-request')
        return 'application/x-git-upload-pack-result';
    }
  } else if (method === 'GET') {
    if (host === HOSTS[1] && path === '/repos' + REPO + '/commits/' + COMMIT)
      return 'commit';
    if (host === HOSTS[2] && path === REPO + '/' + COMMIT + '/pyproject.toml')
      return 'manifest';
  }
  throw Error('Outside pinned Dify Git fixture');
}

// Everything forwarded to a Git origin is in the frozen key or fixed
// (e.g. Host and Content-Length). Unlisted request headers are omitted.
async function key(rep, req, digest) {
  const {headers: h, method} = req;
  const kind = route(rep, method, h);
  if (!kind) return {rep};
  const extra = {};
  for (const k of ['git-protocol', 'content-type', 'content-encoding',
    'user-agent', 'accept-language', 'cache-control', 'pragma']) {
    if (k in h) {
      if (typeof h[k] !== 'string') throw Error('Ambiguous ' + k);
      extra[k] = h[k];
    }
  }
  let body;
  if (method === 'POST') {
    const chunks = [];
    let length = 0;
    for await (const buf of req) {
      length += buf.length;
      if (length > MAX_UPLOAD) throw Error('Git negotiation exceeds fixture limit');
      chunks.push(buf);
    }
    body = Buffer.concat(chunks, length);
  }
  return {rep: [...rep, {method, kind, extra, upload: body ? digest(body) : null}], body};
}

function validate(meta, res) {
  const ok = res.statusCode === (meta.kind === 'manifest' ? 404 : 200);
  if (!ok) throw Error('Unexpected Dify origin status ' + res.statusCode);
  if (meta.kind.startsWith('application/') &&
      res.headers['content-type']?.split(';')[0].trim() !== meta.kind)
    throw Error('Expected a Git protocol response');
  if ((res.headers.vary ?? '').split(',').some(k => k.trim() === '*'))
    throw Error('Unreplayable Git response');
}

// A negotiated pack is an RPC result. Do not synthesize Accept-Ranges,
// 206 or 304 for one. Keep the regular v2 planner for static/API reads.
function plan(entry) {
  return {
    status: entry.status,
    out: {...entry.headers, 'content-length': entry.size},
    start: 0,
    length: entry.size,
  };
}

module.exports = {HOSTS, route, key, validate, plan, COMMIT, REPO, MAX_UPLOAD};
