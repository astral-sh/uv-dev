"use strict";

const {releasePins} = require("./newer.cjs");
const {specifiers} = require("./langflow.cjs");

// Restrict private requests to a release whose recorded wheel choice is unambiguous.
// The PyPI JSON archive records the wheel hash. Sidecar hashes are still assumed.
module.exports = async function availability(read) {
    const {matches, parse} = specifiers();
    const hasWheel = new Set();
    for (const [name, digest] of releasePins) {
        for (const [version, record] of Object.entries(JSON.parse(await read(digest)))) {
            const files = record.urls.filter(url => url.packagetype === "bdist_wheel");
            if (files.length !== 1 || record.info.yanked) continue;
            const [f] = files;
            if (f.yanked || !/-(?:py2\.)?py3-none-any\.whl$/.test(f.filename)) continue;
            if (!/^[a-f0-9]{64}$/.test(f.digests.sha256)) continue;
            try {
                const constraint = f.requires_python || record.info.requires_python || "*";
                if (matches(parse(constraint), "3.10.14")) hasWheel.add(name + "==" + version);
            } catch {
                continue;
            }
        }
    }
    return c => {
        const allowed = new Set();
        c.pkgs.forEach(({releases}, p) => {
            for (const r of releases) {
                if (hasWheel.has(c.names[p] + "==" + r.v)) allowed.add(r);
            }
        });
        return allowed;
    };
};
