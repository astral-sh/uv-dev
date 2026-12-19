'use strict';
const fs = require('node:fs');
const {join} = require('node:path');
const {createHash} = require('node:crypto');
const hash = x => createHash('sha256').update(x).digest('hex');

if (process.argv.length !== 4) throw Error('Usage: node install.cjs V2_DIRECTORY NEW_DIRECTORY');
const [base, dest] = process.argv.slice(2);
const manifest = fs.readFileSync(join(base,'SHA256SUMS'),'utf8');
if (hash(manifest) !== '96bb0ee946be8f0f2612779be5c1ec6ce07a85358703ad196cdae6e76587473c')
  throw Error('Expected pristine replay v2');
const files = {};
for (const line of manifest.trim().split('\n')) {
  const [expected, path] = line.split('  ');
  files[path] = fs.readFileSync(join(base,path),'utf8');
  if (hash(files[path]) !== expected) throw Error('Invalid v2 file ' + path);
}
const edits = {
  "cert.sh": [
    [
      "subjectAltName=DNS:pypi.org,DNS:files.pythonhosted.org",
      "subjectAltName=DNS:pypi.org,DNS:files.pythonhosted.org,DNS:github.com,DNS:api.github.com,DNS:raw.githubusercontent.com"
    ]
  ],
  "model.cjs": [
    [
      "const HOSTS = ['pypi.org', 'files.pythonhosted.org'];",
      "const HOSTS = ['pypi.org', 'files.pythonhosted.org', ...require('./dify-git.cjs').HOSTS];"
    ]
  ],
  "server.cjs": [
    [
      "const {once} = require('node:events');",
      "const {once} = require('node:events');\nconst git = require('./dify-git.cjs');"
    ],
    [
      "entry.schema !== 2",
      "entry.schema !== (git.HOSTS.includes(rep[0]) ? 3 : 2)"
    ],
    [
      "async function capture(rep, id)",
      "async function capture(rep, id, body)"
    ],
    [
      "const [hostname, path, accept, encoding] = rep;",
      "const [hostname, path, accept, encoding, meta] = rep;"
    ],
    [
      "  const {get} = require('node:https');\n  const req = get({hostname, path, headers: {\n    accept, 'accept-encoding': encoding, 'user-agent': 'uv-resolver-benchmark',\n  }});",
      "  const {request} = require('node:https');\n  const req = request({hostname, path, method: meta?.method ?? 'GET', headers: {\n    accept, 'accept-encoding': encoding, 'user-agent': 'uv-resolver-benchmark',\n    ...meta?.extra, ...(body && {'content-length': body.length}),\n  }});"
    ],
    [
      "const [res] = await once(req, 'response');",
      "const response = once(req, 'response');\n  req.end(body);\n  const [res] = await response;"
    ],
    [
      "    if (vary.some(k",
      "    if (meta) {\n      git.validate(meta, res);\n    } else if (vary.some(k"
    ],
    [
      "if (!res.headers['cache-control']",
      "if (!meta && !res.headers['cache-control']"
    ],
    [
      "{schema: 2, id, rep",
      "{schema: meta ? 3 : 2, id, rep"
    ],
    [
      "function lookup(rep, id)",
      "function lookup(rep, id, body)"
    ],
    [
      "capture(rep, id).finally",
      "capture(rep, id, body).finally"
    ],
    [
      "    if (!['GET', 'HEAD'].includes(req.method)) throw Error('Expected GET or HEAD');\n    const rep = representation(req.url, req.headers);\n    event.id = idFor(rep);\n    const entry = await lookup(rep, event.id);\n    const p = plan(req.method, req.headers, entry);",
      "    const base = representation(req.url, req.headers);\n    const {rep, body} = await git.key(base, req, digest);\n    if (body) event.uploadBytes = body.length;\n    event.id = idFor(rep);\n    const entry = await lookup(rep, event.id, body);\n    const p = rep[0] === 'github.com' ? git.plan(entry) : plan(req.method, req.headers, entry);"
    ]
  ]
};
for (const [path, pairs] of Object.entries(edits)) {
  for (const [old, replacement] of pairs) {
    const parts = files[path].split(old);
    if (parts.length !== 2) throw Error('Unexpected patch context in ' + path);
    files[path] = parts.join(replacement);
  }
}
for (const path of ["dify-git.cjs","dify-test.cjs","dify-smoke.cjs","DIFY.md"])
  files[path] = fs.readFileSync(join(__dirname,path),'utf8');
const sums = Object.keys(files).sort().map(path => hash(files[path])+'  '+path+'\n').join('');
if (hash(sums) !== '14dfc79da67f777e963fb2d3f09f5b90e00d2d84d607cdae32d4a38f6e5be346')
  throw Error('Output digest mismatch');
fs.mkdirSync(dest);
for (const [path,data] of Object.entries({...files,SHA256SUMS:sums}))
  fs.writeFileSync(join(dest,path),data,{flag:'wx'});
