# uv python install fails on stalled downloads instead of resuming with HTTP Range

**Issue** astral-sh/uv#23919

**Classification** `duplicate`

## Summary

On macOS 27.2.1 on Apple Silicon, the reporter ran `uv python install cpython-3.15.3-macos-aarch64-none --system-certs` with uv 0.13.15 behind Palo Alto Prisma TLS inspection, both on the corporate network and over GlobalProtect. They report that the 20261211 archive transfer stalls around 21.47 MiB of 24.13 MiB, uv retries from byte zero, and installation ultimately fails with `Failed to extract archive`, `Invalid tar file`, and `unexpected end of file`.

A full transfer with `curl --http1.1` also stalled. The reporter resumed it with `curl -C -`, verified the completed archive with `gzip -t` and `tar -tzf`, and ran the interpreter after extracting it manually. The request is to retain partial downloads and resume them with HTTP Range. The cause of the stall remains unconfirmed.

A second user reports the same issue on uv 0.13.17. Their platform, Python archive, and exact error are unknown. They report working around it by setting `UV_NATIVE_TLS=1` and `UV_PYTHON_INSTALL_MIRROR=https://github.com/astral-sh/python-build-standalone/releases/download` together. The effect of each setting is unknown.

astral-sh/uv#8525 is the closest match for resuming an interrupted managed Python download. astral-sh/uv#9274 and astral-sh/uv#9753 added whole-download retries. astral-sh/uv#21570 added HTTP Range resumption for wheels.

## Draft response

Your `curl -C -` result shows that resuming the archive transfer works on your connection. uv 0.13.15 starts managed Python downloads from byte zero on each retry. The HTTP Range support in astral-sh/uv#21570 applies to wheels.

Please add the consistent cutoff and the successful `curl -C -` result to astral-sh/uv#8525, which tracks resuming interrupted Python downloads. The cause of the initial stall is still unknown.

## Classification

astral-sh/uv#8525 reports the same managed Python extraction EOF after an interrupted transfer and explicitly asks uv to continue the download. Its closing change, astral-sh/uv#9274, added full-download retries. uv 0.13.15 still starts a fresh GET for interpreter archives, while the later Range implementation in astral-sh/uv#21570 covers wheels. The requested interpreter resume behavior remains outstanding.

## Investigation status

A maintainer asked whether the reporter had brought the stall to the corporate TLS middleware vendor for investigation. They described HTTP Range retries as a possible workaround for some interrupted transfers. The reporter indicated that they had yet to raise the stall with their internal security team. Direct vendor contact and the cause of the stall remain unconfirmed.

## Related

- astral-sh/uv#8525 (closed) — Python download retrying. The original report describes a managed Python archive that ends mid-download with an extraction EOF and asks uv to continue from the interruption as wget does. The closing change added full-download retries.
- astral-sh/uv#9274 (merged) — Add retries for Python downloads. Closed astral-sh/uv#8525 and shipped in uv 0.5.4. Its retry loop calls the whole download-and-extract operation again, so each attempt starts at byte zero.
- astral-sh/uv#9747 (closed) — Downloading python from behind corporate proxy fails to download in `uv` but works with `wget` and `rye`. Reports a corporate-proxy interruption during streamed Python extraction and successful downloads with other tools. This report led to recognizing tar EOF as retryable.
- astral-sh/uv#9753 (merged) — Retry on tar extraction errors. Closed astral-sh/uv#9747 and shipped in uv 0.5.8. It lets a tar extraction error with an underlying unexpected EOF trigger another full attempt.
- astral-sh/uv#12149 (open) — Cannot install python behind company proxy. Links astral-sh/uv#8525 and astral-sh/uv#9747 and reports that full retries still end in an extraction error behind a company proxy. The original reporter later reported success after upgrading, and the discussion does not establish that Range was needed.
- astral-sh/uv#16934 (closed) — Support resumable downloads. Tracks HTTP Range resumption and includes a similar report of a corporate proxy cutting off downloads around 25 MB that curl could resume. That example involves package wheels, and the closing implementation covers wheel downloads.
- astral-sh/uv#21570 (merged) — Retry failed partial downloads with HTTP Range header when supported. Closed astral-sh/uv#16934 by implementing Range resumption in the wheel download fallback. Its Python-side change adapted the download catalog callback signature. The interpreter archive path in uv 0.13.15 still issues a fresh GET.

## Supporting evidence

- The 0.13.15 download catalog selects the CPython 3.15.3 Apple Silicon archive from python-build-standalone release 20261211. The release asset is 25,297,048 bytes, approximately 24.13 MiB.
- In the 0.13.15 tag, `crates/uv-python-managed/src/downloads.rs` has `fetch_with_retry` call `fetch_from_url` for each attempt. The usual path streams `read_url` into the extractor. The optional archive cache also starts with `read_url` and writes to a fresh temporary file. For HTTP, `read_url` sends an ordinary GET and converts the response body into a reader.
- In the same tag, `crates/uv-distribution/src/distribution_database.rs` maintains a download offset in the wheel fallback and sends a `Range` request when the response supports resumption. This was present before the current report.
- The managed Python download source is identical in uv 0.13.15 and 0.13.17, so 0.13.17 still starts a fresh GET for each retry. The bundled catalog in 0.13.17 selects build 20261215 for the same CPython 3.15.3 Apple Silicon request. [Download source](https://github.com/astral-sh/uv/blob/0.13.17/crates/uv-python-managed/src/downloads.rs#L1138) [Download catalog](https://github.com/astral-sh/uv/blob/0.13.17/crates/uv-python-managed/download-metadata.json)

## Search scope

Searched open and closed issues and open, closed, and merged pull requests in astral-sh/uv with authenticated gh. Literal searches covered `uv python install`, `Failed to extract archive`, `Invalid tar file`, `unexpected end of file`, the exact interpreter request, uv 0.13.15, release 20261211, and Palo Alto/GlobalProtect. Conceptual searches covered interrupted and resumable downloads, HTTP Range, mid-stream retries, timeouts, and managed Python behind a proxy. Followed closing and supersession references and checked the uv 0.13.15 source for interpreter and wheel behavior. Ruled out astral-sh/uv#21349, which concerns wheel metadata reads during resolution, and astral-sh/uv#23576, which concerns error details after a wheel resume request has already been sent.
