'use strict';
module.exports = function layers(fs,execFileSync) {
  const mounts = [];
  function overlay(base,target) {
    const upper = target+'.upper', work = target+'.work';
    for (const path of [target,upper,work]) fs.mkdirSync(path);
    const options = ['lowerdir='+base,'upperdir='+upper,'workdir='+work,'index=off','xino=off'];
    execFileSync('/bin/mount',['-t','overlay','overlay','-o',options.join(','),target]);
    mounts.push({target,upper,work});
  }
  function seal(target,destination) {
    const last = mounts[mounts.length-1];
    if (last?.target !== target) throw Error('unexpected mount to seal');
    execFileSync('/bin/umount',[target]);
    mounts.pop();
    fs.rmdirSync(target);
    fs.renameSync(last.upper,destination);
    fs.rmSync(last.work,{recursive:true});
  }
  function release() {
    while (mounts.length) {
      const {target,upper,work} = mounts[mounts.length-1];
      // Stop if unmount fails. Never recursively delete the mountpoint.
      execFileSync('/bin/umount',[target]);
      mounts.pop();
      fs.rmdirSync(target);
      for (const path of [upper,work]) fs.rmSync(path,{recursive:true,force:true});
    }
  }
  return {overlay,seal,release};
};
