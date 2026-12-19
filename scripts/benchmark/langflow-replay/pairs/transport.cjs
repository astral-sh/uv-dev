'use strict';

function verifyRelease(spec,readSumList,hashPath) {
  if (!/^[a-f0-9]{64}$/.test(spec.simSha256Sums) ||
      hashPath('SHA256SUMS') !== spec.simSha256Sums) throw Error('replay release mismatch');
  const names = new Set();
  for (const line of readSumList().trim().split('\n')) {
    const [,digest,file] = /^([a-f0-9]{64})  ([a-zA-Z0-9][a-zA-Z0-9._-]*)$/.exec(line) ?? [];
    if (!file || names.has(file) || hashPath(file) !== digest) throw Error('bad replay file '+line);
    names.add(file);
  }
  const required = ['model.cjs','server.cjs','cert.sh','smoke.cjs'];
  if (spec.langflowCPU) required.push('torch.cjs');
  if (spec.difyGit) required.push('dify-git.cjs');
  if (!required.every(f => names.has(f))) throw Error('incomplete replay installation');
  return spec.simSha256Sums;
}

function gitEnv(spec,ca) {
  if (!spec.difyGit) return {};
  if (spec.gitConfig || spec.mirror) throw Error('local Git config with Dify replay');
  return {
    GIT_ALLOW_PROTOCOL:'file:https', GIT_SSL_CAINFO:ca, GIT_CONFIG_COUNT:'2',
    GIT_CONFIG_KEY_0:'protocol.version', GIT_CONFIG_VALUE_0:'2',
    GIT_CONFIG_KEY_1:'transfer.advertiseSID', GIT_CONFIG_VALUE_1:'false'
  };
}

function primedIds(events,entries,difyGit,langflowCPU) {
  const ids = [];
  const count = n => Number.isSafeInteger(n) && n >= 0;
  for (const e of events) {
    if (e.error || !count(e.queuedBodyBytes) || !count(e.uploadBytes ?? 0)) {
      throw Error('bad replay event '+e.id);
    }
    const host = entries.get(e.id)?.rep[0];
    if (langflowCPU && ['download.pytorch.org','download-r2.pytorch.org'].includes(host)) {
      ids.push(e.id);
      continue;
    }
    if (!['pypi.org','files.pythonhosted.org'].includes(host)) {
      if (!difyGit || !['github.com','api.github.com','raw.githubusercontent.com'].includes(host)) {
        throw Error('unexpected replay source '+host);
      }
      // Smart HTTP negotiation is uncached. Retain API/raw metadata lookups.
      if (host === 'github.com') continue;
    }
    ids.push(e.id);
  }
  return ids;
}
module.exports = {verifyRelease,gitEnv,primedIds};
