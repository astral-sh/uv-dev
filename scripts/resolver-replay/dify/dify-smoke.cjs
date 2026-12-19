// Offline Git integration test. The capture subprocess alone uses this file
// as a preload to serve its origin requests from a temporary local repository.
'use strict';
const https = require('node:https');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const {join} = require('node:path');
const {once} = require('node:events');
const {createInterface} = require('node:readline');
const {spawn, execFile, execFileSync} = require('node:child_process');
const {promisify} = require('node:util');
const {createHash} = require('node:crypto');
const {gunzipSync} = require('node:zlib');
const {REPO, route} = require('./dify-git.cjs');

if (require.main !== module && process.env.TEST_ORIGIN_PORT) {
  const original = https.request;
  https.request = options => {
    assert.equal(options.hostname, 'github.com');
    return original({...options, hostname:'127.0.0.1', servername:'github.com',
      port:Number(process.env.TEST_ORIGIN_PORT), agent:false});
  };
}

async function smoke() {
  const root = fs.mkdtempSync(join(require('node:os').tmpdir(), 'dify-replay-smoke-'));
  const tls = join(root, 'tls'), ca = join(tls, 'ca.pem');
  const fixture = join(root, 'fixture'), repo = join(root, 'origin.git');
  const env = {
    PATH:process.env.PATH, HOME:root, LANG:'C', TZ:'UTC',
    GIT_CONFIG_NOSYSTEM:'1', GIT_CONFIG_GLOBAL:'/dev/null', GIT_TERMINAL_PROMPT:'0',
    GIT_AUTHOR_NAME:'Fixture', GIT_COMMITTER_NAME:'Fixture',
    GIT_AUTHOR_EMAIL:'test@example.invalid', GIT_COMMITTER_EMAIL:'test@example.invalid',
    GIT_AUTHOR_DATE:'2000-01-01T00:00:00Z', GIT_COMMITTER_DATE:'2000-01-01T00:00:00Z',
  };
  const options = {cwd:root, env, timeout:20000, maxBuffer:16*1024*1024};
  const git = (args, input) => execFileSync('git', ['--git-dir', repo, ...args],
    {...options, input, encoding:'utf8'}).trim();
  const hash = x => createHash('sha256').update(x).digest();
  // Reproducible incompressible data, large enough to need multiple chunks.
  const payload = Buffer.concat(Array.from({length:8192}, (_, i) => hash(String(i))));
  const server = join(__dirname, 'server.cjs');
  let origin, child, closed;
  const failures = [];

  try {
    execFileSync('sh', [join(__dirname,'cert.sh'), tls], options);
    execFileSync('git', ['init','--bare','--initial-branch=main',repo], options);
    const blob = git(['hash-object','-w','--stdin'], payload);
    const tree = git(['mktree'], '100644 blob ' + blob + '\tdata\n');
    const commit = git(['commit-tree',tree,'-m','fixture']);
    git(['update-ref','refs/heads/main',commit]);
    const cert = fs.readFileSync(join(tls,'cert')), key = fs.readFileSync(join(tls,'key'));
    origin = https.createServer({cert, key}, async (req, res) => {
      try {
        const type = route(['github.com', req.url], req.method, req.headers);
        const chunks = [];
        for await (const chunk of req) chunks.push(chunk);
        const raw = Buffer.concat(chunks);
        const input = req.headers['content-encoding'] === 'gzip' ? gunzipSync(raw) : raw;
        const protocol = req.headers['git-protocol'] ?? '';
        const advertise = req.method === 'GET';
        const result = execFileSync('git', ['upload-pack','--stateless-rpc',
          ...(advertise ? ['--advertise-refs'] : []), repo],
          {...options, input, env:{...env, GIT_PROTOCOL:protocol}});
        res.writeHead(200, {'content-type':type, 'cache-control':'no-store'});
        if (advertise && protocol !== 'version=2') res.write('001e# service=git-upload-pack\n0000');
        res.end(result);
      } catch (err) {
        failures.push(String(err));
        res.destroy();
      }
    });
    origin.listen(0, '127.0.0.1');
    await once(origin, 'listening');

    async function trial(mode, extra) {
      const args = [...(mode === 'capture' ? ['--require', __filename] : []),
        server,mode,fixture,'0',join(tls,'cert'),join(tls,'key')];
      child = spawn(process.execPath, args, {
        cwd:root, env:{...env, ...extra}, stdio:['ignore','pipe','inherit'],
      });
      closed = once(child,'close');
      const input = createInterface({input:child.stdout});
      const records = [];
      input.on('line', l => records.push(JSON.parse(l)));
      const [first] = await once(input,'line',{signal:AbortSignal.timeout(10000)});
      const {ready, port} = JSON.parse(first);
      assert.equal(ready, mode);
      const proxy = 'http://127.0.0.1:' + port;
      for (const v of ['0','2']) {
        const clone = join(root, mode + v + '.git');
        async function client(...args) {
          const {stdout} = await promisify(execFile)('git', ['--git-dir',clone,
            '-c','protocol.version='+v,'-c','transfer.advertiseSID=false', ...args],
            {...options, env:{...env, GIT_SSL_CAINFO:ca, https_proxy:proxy}});
          return stdout.trim();
        }
        execFileSync('git', ['init','--bare','--initial-branch=main',clone], options);
        for (let i = 0; i < 2; i++) {
          await client('fetch','--depth=1','https://github.com'+REPO,
            'refs/heads/main:refs/heads/main');
          assert.equal(await client('rev-parse','main'), commit);
        }
        assert.equal(await client('rev-parse','main:data'), blob);
        await client('fsck','--strict','--full');
      }
      child.kill('SIGTERM');
      const [code] = await closed;
      child = null;
      assert.deepEqual(failures, []);
      const {requests,invalid} = records[1].summary;
      assert.deepEqual(invalid, []);
      assert.equal(code, 0);
      const events = records.slice(2);
      assert.equal(events.length, requests);
      assert.ok(events.some(e => e.method === 'POST' && e.queuedBodyBytes > 65536));
      return events.map(e => JSON.stringify([e.id,e.status,e.uploadBytes,e.queuedBodyBytes])).sort();
    }

    const saved = await trial('capture', {
      TEST_ORIGIN_PORT:String(origin.address().port), NODE_EXTRA_CA_CERTS:ca,
    });
    const stopped = once(origin,'close');
    origin.close();
    await stopped;
    origin = null;
    const {sha256} = JSON.parse(execFileSync(process.execPath,
      [server,'freeze',fixture], {...options, encoding:'utf8'}));
    const replayed = await trial('replay',{SNAPSHOT_SHA:sha256});
    assert.deepEqual(replayed, saved);
    console.log({commit, blob, sha256, requests:saved.length});
  } finally {
    if (child) {
      child.kill('SIGKILL');
      await closed;
    }
    if (origin) {
      origin.close();
      origin.closeAllConnections();
    }
    fs.rmSync(root,{recursive:true});
  }
}

if (require.main === module) smoke().catch(err => {
  console.error(err);
  process.exitCode = 1;
});
