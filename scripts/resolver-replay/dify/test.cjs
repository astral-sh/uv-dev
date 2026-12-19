'use strict';
const {rebase, plan, Pool, transfer, representation} = require('./model.cjs');

async function test() {
  let assertions = 0;
  const eq = (a, b) => {
    assertions++;
    if (JSON.stringify(a) !== JSON.stringify(b)) throw Error(JSON.stringify({got: a, expected: b}));
  };
  const headers = {etag: '"a,b"', 'last-modified': 'Sat, 01 Jan 2000 00:00:00 GMT'};
  const response = {status: 200, size: 17, headers};
  function outcome(h, method = 'GET', rep = response) {
    const {status, start, length} = plan(method, h, rep);
    return [status, start, length];
  }
  eq(representation('/path?q=2', {':authority':'pypi.org:443', accept:'json'}),
    ['pypi.org', '/path?q=2', 'json', 'identity']);
  for (const h of [{host:'other'}, {host:'pypi.org', authorization:'x'},
    {host:'pypi.org', cookie:'x'}, {host:'pypi.org', 'if-match':'x'}]) {
    let rejected = false;
    try { representation('/path', h); } catch { rejected = true; }
    eq(rejected, true);
  }
  eq(outcome({'if-none-match':'"x", W/"a,b"', range:'bytes=2-6'}), [304, 0, 0]);
  eq(outcome({'if-modified-since':headers['last-modified']}), [304, 0, 0]);
  eq(outcome({'if-modified-since':headers['last-modified'], 'if-none-match':'"x"'}), [200, 0, 17]);
  eq(outcome({'if-none-match':'*'}, 'GET', {...response, status:404}), [404, 0, 17]);
  eq(outcome({range:'bytes=1-2'}, 'HEAD'), [200, 0, 0]);
  eq(plan('HEAD', {}, response).out['content-length'], 17);
  eq(outcome({range:'bytes=1-', 'if-range':'W/"a,b"'}), [200, 0, 17]);
  eq(outcome({range:'bytes=1-', 'if-range':'"a,b"'}), [206, 1, 16]);
  for (let size = 0; size <= 24; size++) {
    const bytes = Array.from({length:size}, (_, i) => i);
    const check = (r, expected) => {
      const {status, start, length, out} = plan('GET', {range:'bytes=' + r}, {...response, size});
      eq([status, bytes.slice(start, start + length), out['content-range']],
        expected.length
          ? [206, expected, 'bytes ' + expected[0] + '-' + expected.at(-1) + '/' + size]
          : [416, [], 'bytes */' + size]);
    };
    for (let x = 0; x < 30; x++) {
      check('-' + x, x ? bytes.slice(-x) : []);
      check(x + '-', bytes.slice(x));
      for (let y = x; y < 30; y++) check(x + '-' + y, bytes.slice(x, y + 1));
    }
  }

  const pool = new Pool(1);
  const live = new AbortController().signal;
  const dead = new AbortController();
  const order = [];
  await pool.take(live);
  const a = pool.take(live).then(() => order.push(1));
  const b = pool.take(dead.signal).then(() => order.push(2), () => order.push('cancel'));
  const c = pool.take(live).then(() => order.push(3));
  dead.abort();
  await b;
  eq(order, ['cancel']);
  pool.release();
  await a;
  eq(order, ['cancel', 1]);
  pool.release();
  await c;
  eq(order, ['cancel', 1, 3]);
  pool.release();
  eq(pool.free, 1);

  const model = {latencyMs: 20, bytesPerSecond: 1000, chunk: 4};
  const p = plan('GET', {range:'bytes=6-16'}, response);
  function replay(cancelAt) {
    const trace = [];
    let now = 100;
    return transfer(p, model, {
      now: () => now,
      at(t) { if (t >= cancelAt) throw Error('cancel'); now = Math.max(now, t); },
      headers() { trace.push(['headers', now]); },
      read: (pos, n) => [pos, n],
      write(data) { trace.push([...data, now]); },
    }).catch(e => { if (e.message !== 'cancel') throw e; }).then(() => trace);
  }
  eq(await replay(Infinity), [['headers',120], [6,4,124], [10,4,128], [14,3,131]]);
  eq(await replay(126), [['headers',120], [6,4,124]]);
  eq(await replay(119), []);

  const date = 'Sat, 01 Jan 2000 00:00:00 GMT';
  const expires = 'Sat, 01 Jan 2000 00:01:00 GMT';
  const policy = {date, expires, age:'18', etag:'"e"',
    'cache-control':'public, immutable, max-age=60', 'last-modified':date};
  for (const cond of [{}, {range:'bytes=-1'}, {'if-none-match':'"e"'}]) {
    const p = plan('GET', cond, {...response, headers:policy});
    const out = rebase(p.out, Date.parse(date) + 86400222);
    eq(out.age, '18');
    eq(out['cache-control'], policy['cache-control']);
    eq(out.date, 'Sun, 02 Jan 2000 00:00:00 GMT');
    eq(Date.parse(out.expires) - Date.parse(out.date), 60000);
    eq(out['last-modified'], date);
  }
  return assertions;
}

module.exports = test;
if (require.main === module) {
  test().then(assertions => console.log({assertions}))
    .catch(err => { console.error(err); process.exitCode = 1; });
}
