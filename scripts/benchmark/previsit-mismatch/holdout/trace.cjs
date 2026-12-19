"use strict";
const {prepare, solve, valid} = require("./solver.cjs");

const inputs = {
    "minimum": {
        "dandi": "0.24",
        "selenium": "4",
        "requests": "2.20",
        "zarr-checksum": "0",
        "boto3": "1.24",
        "botocore": "1.27",
        "s3transfer": "0.5",
        "urllib3": "1.21.1",
        "dagster": "1.1",
        "dagster-graphql": "1.1",
        "dagster-cloud": "1.1",
        "dagster-webserver": "1.1",
        "dagster-aws": "0.17",
        "dagster-pandas": "0.17",
        "dagster-cloud-cli": "1.1",
        "universal-pathlib": "0",
        "s3fs": "2022",
        "aiobotocore": "2",
        "moto": "4",
        "apache-airflow-providers-amazon": "7"
    },
    "cases": {
        "base-dagster": [
            "dagster",
            "dagster-cloud",
            "dagster-cloud-cli",
            "dagster-webserver",
            "dagster-aws",
            "dagster-pandas"
        ],
        "direct-upper-bound": [
            "dagster<=1.3.0",
            "dagster-webserver",
            "dagster-aws"
        ],
        "graphql-upper-bound": [
            "dagster-webserver",
            "dagster-graphql<=1.4.1"
        ],
        "direct-urllib3": [
            "urllib3",
            "dagster-aws"
        ],
        "extra-urllib3": [
            "urllib3[socks]",
            "dagster-aws"
        ],
        "selenium": [
            "selenium",
            "dagster-aws"
        ],
        "moto": [
            "selenium",
            "moto[s3]"
        ],
        "s3fs": [
            "selenium",
            "s3fs"
        ],
        "dandi-s3fs": [
            "dandi",
            "selenium",
            "s3fs"
        ],
        "aiobotocore": [
            "urllib3[socks]",
            "aiobotocore[boto3]"
        ],
        "airflow-provider": [
            "selenium",
            "apache-airflow-providers-amazon"
        ],
        "unfixed-aws": [
            "boto3",
            "botocore"
        ],
        "unsat-aws": [
            "urllib3[socks]>=2",
            "dagster-aws"
        ],
        "no-socks": [
            "dandi",
            "urllib3"
        ],
        "dandi": [
            "dandi>=0.24.0",
            "selenium"
        ]
    }
};

function prepareTrace(wheels, roots) {
    const {index, releases, unconditional} = prepare(wheels, {
        minimum: inputs.minimum, roots, gaps: true, expanded: true
    });
    const names = ["root", ...Object.keys(releases)];
    const bit = v => 1n << BigInt(v);
    const id = n => {
        const p = names.indexOf(n.split("[")[0]);
        if (p === -1) throw Error(n);
        return p;
    };
    const masks = new Map();
    function dep([n, vs, exact]) {
        if (!masks.has(vs)) masks.set(vs, vs.reduce((m, v) => m | bit(v), 0n));
        return [id(n), masks.get(vs), exact];
    }
    const byId = names.map(n => index[n].map(([v, ds]) => ds && ({
        v: releases[n]?.[v - 1][0] ?? "1",
        bit: bit(v),
        deps: (unconditional[n]?.[v - 1] ?? ds).map(dep),
    })));
    const pkgs = byId.map(list => ({
        full: bit(list.length + 1) - 1n,
        releases: list.filter(Boolean).reverse()
    }));
    return function trace(policy = {}) {
        const events = [];
        const result = solve(index, policy, ({p: n, v, deps, ...other}) => {
            const p = id(n), r = byId[p][v - 1];
            events.push({...other, p, r, deps: deps?.map(([q]) => [id(q)])});
        });
        const {solution, attempts, events: _, ...stats} = result;
        if (solution && !valid(index, solution)) throw Error("invalid solution");
        const demanded = new Set(events.filter(e => !e.pre && !e.proxy && e.p && e.r).map(e => e.r));
        const chosen = solution && Object.fromEntries(Object.entries(solution)
            .filter(([n]) => n !== "root" && !n.includes("["))
            .map(([n, v]) => [n, releases[n][v - 1][0]]));
        return { chosen, c: {names, pkgs}, events,
            stats: {...stats, attempts: attempts.length, realPairs: demanded.size, sat: !!solution} };
    };
}

module.exports = {inputs, prepareTrace};
