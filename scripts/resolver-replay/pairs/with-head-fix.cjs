'use strict';
// Apply the queued HEAD reset fix after any Dify transport overlay.
const fs = require('node:fs');
const {join} = require('node:path');
const {createHash} = require('node:crypto');
const hash = s => createHash('sha256').update(s).digest('hex');
const [base,dest] = process.argv.slice(2);
if (!base || !dest) throw Error('expected source and new destination directories');
const pins = {
  "96bb0ee946be8f0f2612779be5c1ec6ce07a85358703ad196cdae6e76587473c": "b171a5cbf77d868bdcf2f882d5e4fe560dcf91a83b2b7b6c34cb3a3b426412c5",
  "14dfc79da67f777e963fb2d3f09f5b90e00d2d84d607cdae32d4a38f6e5be346": "f207158f8ec39a4fad1b568d6a90dbf12a596349eb09f1c6f3f2c3233a5d95dd"
};
const edits = {
  "server.cjs": [
    [
      "const {once} = require('node:events');\n",
      "const {once} = require('node:events');\nconst {NGHTTP2_CANCEL} = require('node:http2').constants;\n"
    ],
    [
      "  const abort = () => ctl.abort();\n  req.on('aborted', abort).on('error', abort);\n  res.on('close', () => { if (!res.writableFinished) abort(); }).on('error', abort);\n  if (req.aborted || res.destroyed) abort();\n  const event = {received: now(), method: req.method, http: req.httpVersion,\n    range: req.headers.range, queuedBodyBytes: 0};\n",
      "  const abort = () => ctl.abort();\n  req.on('aborted', abort).on('error', abort);\n  res.on('close', () => { if (!res.writableFinished) abort(); }).on('error', abort);\n  // Node ends the raw writable side on receipt of HEAD. In that case a\n  // CANCEL before res.end() need not emit 'aborted' or close the response.\n  const stream = req.stream;\n  if (stream) {\n    const checkReset = () => { if (stream.rstCode === NGHTTP2_CANCEL) abort(); };\n    stream.once('close', checkReset);\n    checkReset();\n  }\n  if (req.aborted || res.destroyed) abort();\n  const event = {received: now(), method: req.method, http: req.httpVersion,\n    range: req.headers.range, queuedBodyBytes: 0};\n"
    ]
  ],
  "smoke.cjs": [
    [
      "    assert.ok(peak > 1 && peak <= 16);\n\n    await connect(await launch());\n    const miss = session.request({':path':'/missing'});\n    miss.on('error', () => {});\n    miss.resume();\n    await new Promise(resolve => miss.on('close', resolve));\n    session.destroy();\n    const [failure] = await stop(1);\n    assert.match(failure.summary.invalid.join(), /Missing/);\n    console.log({requests:summary.requests, peak, missingFixtureRejected:true});\n  } finally {\n",
      "    assert.ok(peak > 1 && peak <= 16);\n\n    await connect(await launch());\n    // Leave 16 response bodies unread so flow control occupies every slot.\n    const blockers = Array.from({length:16}, () => session.request({':path':'/artifact'}));\n    await Promise.all(blockers.map(req => once(req, 'response')));\n    const head = session.request({':path':'/artifact', ':method':'HEAD'});\n\n    // A lookup miss bypasses the pool. Its reset confirms receipt of\n    // the preceding HEADERS on this session before we cancel the HEAD.\n    const miss = session.request({':path':'/missing'});\n    miss.on('error', () => {});\n    miss.resume();\n    await new Promise(resolve => miss.on('close', resolve));\n    const headClosed = once(head, 'close');\n    head.close(h2.constants.NGHTTP2_CANCEL);\n    await headClosed;\n    await Promise.all(blockers.map(req => {\n      const done = once(req, 'end');\n      req.resume();\n      return done;\n    }));\n    session.destroy();\n    const [failure, ...cancelEvents] = await stop(1);\n    assert.equal(failure.summary.invalid.length, 1);\n    const cancelledHead = cancelEvents.find(e => e.method === 'HEAD');\n    assert.ok(cancelledHead.cancelled);\n    assert.equal(typeof cancelledHead.queued, 'number');\n    assert.equal(cancelledHead.admitted, undefined);\n    assert.equal(cancelledHead.queuedBodyBytes, 0);\n    assert.match(failure.summary.invalid.join(), /Missing/);\n    console.log({requests:summary.requests, peak, missingFixtureRejected:true});\n  } finally {\n"
    ]
  ]
};
const sums = fs.readFileSync(join(base,'SHA256SUMS'),'utf8');
const target = pins[hash(sums)];
if (!target) throw Error('expected pristine v2 or installed Dify replay');
const files = new Map();
for (const line of sums.trim().split('\n')) {
  const [expected,name] = line.split('  ');
  let text = fs.readFileSync(join(base,name),'utf8');
  if (hash(text) !== expected) throw Error('input mismatch at '+name);
  for (const [before,after] of edits[name] ?? []) {
    if (text.split(before).length !== 2) throw Error('missing context at '+name);
    text = text.replace(before,() => after);
  }
  files.set(name,text);
}
const updated = [...files.keys()].sort().map(n => hash(files.get(n))+'  '+n+'\n').join('');
if (hash(updated) !== target) throw Error('output mismatch');
files.set('SHA256SUMS',updated);
fs.mkdirSync(dest);
for (const [name,bytes] of files) fs.writeFileSync(join(dest,name),bytes,{flag:'wx'});
