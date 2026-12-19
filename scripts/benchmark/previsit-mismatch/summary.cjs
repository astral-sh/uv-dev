"use strict";

const round = n => Math.round(n * 1000) / 1000;
const field = x => /[,"\n\r]/.test(String(x)) ? '"' + String(x).replaceAll('"', '""') + '"' : x;

// Each delta is candidate minus stock in simulated milliseconds.
module.exports = rows => {
    const summary = rows.map(({tag, upgrade, solver, profile, seed, stats, results}) => {
        const {stock, checked} = results;
        if (!stock) throw Error("CSV output requires the stock policy");
        const row = {
            case: tag, operation: solver || upgrade || "full", profile, ...(seed === undefined ? {} : {seed}),
            attempts: stats.attempts, pairs: stats.realPairs ?? stats.pairs,
            stock_ms: round(stock.end), stock_requests: stock.served, stock_bytes: Math.round(stock.bytes)
        };
        if (checked) Object.assign(row, {
            checked_requests: checked.served, checked_bytes: Math.round(checked.bytes),
            unused: checked.unused, canceled: checked.canceled,
            canceled_bytes: Math.round(checked.canceledBytes),
            observations: checked.observations, timers: checked.listingTimers + checked.starts,
            deps_examined: checked.checks, predictions: checked.spec
        });
        for (const [name, r] of Object.entries(results)) {
            if (name !== "stock") row[name + "_delta_ms"] = round(r.end - stock.end);
        }
        return row;
    });
    return [Object.keys(summary[0]).join(","),
        ...summary.map(r => Object.values(r).map(field).join(","))].join("\n");
};
