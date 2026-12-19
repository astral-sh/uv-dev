# How much of a replay's request span could better scheduling remove?

Run after timing on one valid replay JSONL file. Tested against the schema in
uv-pypi-replay-v2 at 96bb0ee946be8f0f2612779be5c1ec6ce07a85358703ad196cdae6e76587473c.
Only Node.js built-ins are needed.

```sh
sha256sum -c SHA256SUMS
node test.cjs
node slot-floor.cjs trial.jsonl
```

## Reading the output

`sameCompletedWorkFloorMs` bounds how quickly the pool could serve the
same completed responses, even if every URL were known at the start.
`spanAboveFloorMs` gives an upper bound on the saving within that proxy
span. Dependency discovery, fixed request order and backpressure can make
some or all of it unattainable. Recompute the floor on each side when
requests change.

For example, schedule 17 HEAD requests on 16 slots with 20 ms latency.

| Idealized arrival pattern | Proxy span | Floor | Span above floor |
| --- | ---: | ---: | ---: |
| All URLs known at the start | 40 ms | 40 ms | 0 ms |
| Each URL discovered after the previous response | 340 ms | 40 ms | 300 ms |

Even the optimal schedule leaves 15 slots idle during its second wave.
Low average utilization alone cannot establish that a priority change could help.

## Derivation

Each completed response occupies one slot for at least its modeled latency
plus the time to transfer its encoded body. Let W be the pool width.
Total completed service divided by W is one lower bound. A second bound
uses whole responses. Among the kW+1 longest responses, some slot must
serve at least k+1. Take the sum of the shortest k+1 of those responses.
Report the largest bound over all k and the total-service bound.
Cancellations are excluded from the floor so that faster cancellation
does not violate it.

The four values in spanBreakdownMs sum to the observed proxy span.
They are slot time divided by W.

* completedServiceAtCapacity counts completed modeled service.
* otherBusyIncludingCancellation includes occupied time beyond that service,
  such as disk reads that miss transfer deadlines, flow control, late wakeups,
  and time spent serving canceled requests.
* idleWithPendingRequests counts idle capacity between recorded queue and
  admission or cancellation. Large values warrant investigating the simulator.
* idleWithoutPendingRequests counts idle capacity when no request is queued.
  Compare logs and resolver traces to distinguish sequential discovery,
  resolver CPU work and builds.

The span starts at first receipt and ends at last finish on the proxy clock.
It excludes process startup before the first request and CPU work after the
last response. Speculative streams can outlive uv. Completion and queued
bytes are server-side observations. Keep the primary result as paired uv
process wall time, measured independently.
