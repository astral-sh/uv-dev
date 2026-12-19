'use strict';

const {join} = require('node:path');
const {execFileSync:exec} = require('node:child_process');
const {run, summary} = require('./sensitivity.cjs');
const {training, pairs} = require('./inputs.json');

function load({repo, commit, path, blob}) {
  const cwd = join(process.argv[2], repo);
  const input = exec('git', ['show', commit + ':' + path], {cwd, maxBuffer:64 * 1024 * 1024});
  const got = exec('git', ['hash-object', '--stdin'], {cwd, input}).toString().trim();
  if (got !== blob) throw Error('Unexpected input for ' + repo);
  return input.toString();
}

const cols = ['set','project','prime','mode','strategy','scenarios',
  'median_change_pct','best_change_pct','worst_change_pct',
  'median_extra_requests','max_extra_requests'];
function stats(set, repo, prime, rows) {
  const lines = [];
  for (const mode of ['cold','warm-full','warm-targeted']) {
    for (const strategy of ['idle','cut','cut+bfs','eager','cursor']) {
      const group = rows.filter(x => x.mode === mode && x.strategy === strategy);
      if (!group.length) continue;
      const [median,,max] = summary(group, 'extra');
      lines.push([set,repo,prime,mode,strategy,group.length,
        ...summary(group,'change'),median,max].join(','));
    }
  }
  return lines;
}

module.exports = {cols, stats};
if (require.main === module) {
  console.log(cols.join(','));
  for (const x of training) {
    const rows = run(load(x));
    console.log(stats('training',x.repo,'initial',rows).join('\n'));
  }
  for (const [old, actual] of pairs) {
    const before = load(old);
    const actualLock = load(actual);
    const injectTarget = old.repo === 'langgenius/dify' ? 'unstructured' : undefined;
    for (const prime of ['initial','upgrade']) {
      const rows = run(before, {actualLock,churn:false,prime,injectTarget,
        only:prime === 'upgrade' ? ['cursor'] : undefined});
      console.log(stats('chronological',old.repo,prime,rows).join('\n'));
    }
  }
}
