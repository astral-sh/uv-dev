'use strict';
const {createHash} = require('node:crypto');
const {representation} = require('./model.cjs');
const git = require('./dify-git.cjs');
const sha = x => createHash('sha256').update(x).digest('hex');

async function test() {
  let assertions = 0;
  function eq(a, b) {
    if (JSON.stringify(a) !== JSON.stringify(b)) throw Error(JSON.stringify({a,b}));
    assertions++;
  }
  async function reject(f) {
    let failed = false;
    try { await f(); } catch { failed = true; }
    eq(failed, true);
  }
  const {REPO, COMMIT} = git;
  const post = REPO + '/git-upload-pack', h = {
    host: 'github.com', 'git-protocol': 'version=2',
    'content-type': 'application/x-git-upload-pack-request',
  };
  function key(headers = h, chunks = [], path = post, method = 'POST') {
    return git.key(representation(path, headers), {
      headers, method,
      async *[Symbol.asyncIterator]() { yield* chunks; }
    }, sha);
  }
  const bytes = Uint8Array.from({length: 256}, (_, i) => i);
  const first = await key(h, [bytes]);
  eq(first.rep[4].upload, '40aff2e9d2d8922e47afd4648e6967497158785fbd1da870e7110266bf944880');
  for (let i = 0; i <= bytes.length; i++) {
    const copy = await key(h, [bytes.subarray(0,i), bytes.subarray(i)]);
    eq(copy.rep, first.rep);
    eq(Array.from(copy.body), Array.from(bytes));
  }
  for (const other of [
    await key(h, [bytes.subarray(1)]),
    await key({...h, 'git-protocol': 'version=1'}, [bytes]),
    await key({...h, 'content-encoding': 'gzip'}, [bytes]),
  ]) eq(JSON.stringify(first.rep) === JSON.stringify(other.rep), false);

  for (const addition of [{authorization:'x'}, {cookie:'x'}, {'if-none-match':'*'},
    {range:'bytes=1-2'}, {'content-type':'other'}, {'git-protocol':['v2']}])
    await reject(() => key({...h, ...addition}));

  for (const path of [REPO+'/git-receive-pack', '/other/git-upload-pack',
    post+'/', post+'?x=1', REPO+'/%67it-upload-pack'])
    await reject(() => key(h, [], path));
  await reject(() => key(h, [new Uint8Array(git.MAX_UPLOAD + 1)]));
  await reject(() => key({host:'pypi.org'}, [], '/simple/', 'POST'));
  eq(await key({host:'pypi.org'}, [], '/simple/', 'HEAD'),
    {rep:['pypi.org','/simple/','*/*','identity']});

  for (const ext of ['', '.git']) {
    const v = await key({':authority':'github.com:443'}, [],
      REPO+ext+'/info/refs?service=git-upload-pack','GET');
    eq(v.rep[4].kind, 'application/x-git-upload-pack-advertisement');
  }
  for (const [host, path, status] of [
    ['raw.githubusercontent.com', REPO+'/'+COMMIT+'/pyproject.toml', 404],
    ['api.github.com', '/repos'+REPO+'/commits/'+COMMIT, 200],
  ]) {
    const v = await key({host}, [], path, 'GET');
    git.validate(v.rep[4], {statusCode:status, headers:{}});
    await reject(() => key({host}, [], path.replace(COMMIT, 'main'), 'GET'));
    await reject(() => git.validate(v.rep[4], {statusCode:403, headers:{}}));
  }
  await reject(() => git.validate(first.rep[4], {
    statusCode:200, headers:{'content-type':'text/html'}
  }));
  const pack = {size:123, status:200, headers:{'cache-control':'no-store'}};
  eq(git.plan(pack), {status:200, out:{...pack.headers, 'content-length':123},
    start:0, length:123});
  return assertions;
}

module.exports = test;
if (require.main === module) test().then(assertions => console.log({assertions}))
  .catch(err => { console.error(err); process.exitCode = 1; });
