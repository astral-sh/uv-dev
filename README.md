# Wheel variants: mkl dependency is not installed when the mkl variant of numpy/scipy is selected

**Issue** astral-sh/uv#23931

**Classification** duplicate

## Summary

The reporter uses `uv pip install` with the `wheel-variants` preview and `--variants-target` to select the `x8664v4_mkl` wheels of NumPy 2.5.4 and SciPy 1.18.1 from the WheelNext v0.2.0 index. On uv 0.13.16 with Python 3.14.7 and Ubuntu 26.04.1 x86_64 under WSL2, uv reports installing only NumPy and SciPy. `import numpy` then fails with `ImportError: libmkl_intel_ilp64.so.3: cannot open shared object file: No such file or directory`.

The reporter uses wheel variants to run the same computational lithography workflow across machines. It builds a large matrix with BLAS, computes its leading eigenvectors with NumPy, and runs repeated 2-D FFTs with SciPy. The reporter says Accelerate on macOS and OpenBLAS already work with uv. The missing MKL dependency blocks the workflow's MKL configuration on AVX-512 machines.

astral-sh/uv#22043 tracks the missing selected-wheel marker evaluation. astral-sh/uv#23374 explains the empty-set fallback shipped in uv, and astral-sh/uv#23221 and astral-sh/uv#12203 show earlier implementation work.

## Draft response

In uv 0.13.16, dependency resolution uses an empty `variant_properties` set for the selected wheel. That makes the MKL condition false and skips `mkl`. Please follow astral-sh/uv#22043 for evaluation against the selected wheel.

## Classification

astral-sh/uv#22043 already tracks evaluating PEP 825 dependency markers against the selected wheel. The uv 0.13.16 source confirms that dependency expansion still uses empty variant properties, so the report is a concrete instance of that outstanding work. The tracker can carry this NumPy and SciPy case alongside other dependencies guarded by variant markers.

## Related

- astral-sh/uv#22043 — Wheel variant preview implementation tracker (open issue). The tracker explicitly lists evaluating PEP 825 dependency markers against the selected wheel as outstanding work. That is the capability needed to activate the reported MKL dependency.
- astral-sh/uv#23221 — Evaluate dependency markers for the selected wheel variant (closed PR). This earlier implementation targeted the same platform-specific resolution behavior and illustrated it with a BLAS property in `variant_properties`. It linked to astral-sh/uv#22043 and closed before merging.
- astral-sh/uv#23374 — Parse wheel variant dependency markers (merged PR). Shipped in uv 0.13.11. It added parsing and defined an empty-set fallback for variant properties pending evaluation against the declaring wheel. That fallback makes the reported MKL membership test false in uv 0.13.16.
- astral-sh/uv#12203 — Add prototype implementation of wheel variant specification (open PR). The earlier prototype includes evaluation of `variant_properties` against the wheel declaring the dependency and points to astral-sh/uv#22043 for the preview rollout.

## Supporting evidence

The reported wheel metadata declares the runtime dependency as follows.

```text
Requires-Dist: mkl; "blas_lapack::provider::mkl" in variant_properties
```

The reporter used this target file to prefer MKL over OpenBLAS.

```toml
[x86_64]
level = ["v4", "v3", "v2", "v1"]
[blas_lapack]
provider = ["mkl", "openblas"]
```

```sh
uv venv --python 3.14
uv pip install --preview-features wheel-variants \
  --index https://wheelnext.github.io/variants-index/v0.2.0/ \
  --variants-target v4-mkl.toml numpy==2.5.4 scipy==1.18.1
.venv/bin/python -c 'import numpy'
```

- The uv 0.13.16 marker code resolves variant predicates with an empty label and empty sets. In dependency expansion, the modifier drops a requirement when that fallback turns its marker false. The MKL predicate takes that path. [Marker evaluation](https://github.com/astral-sh/uv/blob/0.13.16/crates/uv-pep508/src/marker/tree.rs#L1551) · [Dependency expansion](https://github.com/astral-sh/uv/blob/0.13.16/crates/uv-configuration/src/dependency_modifier.rs#L125)
- The 0.13.11 changelog records marker parsing with evaluation deferred. The 0.13.16 changelog records the addition of `--variants-target` for wheel selection. [Changelog](https://github.com/astral-sh/uv/blob/0.13.16/CHANGELOG.md)

## Search scope

Searched open and closed issues and open, closed, and merged PRs for `libmkl_intel_ilp64.so.3`, `x8664v4_mkl`, `blas_lapack`, `variant_properties`, MKL install and import failures, and broader terms for skipped wheel dependencies and PEP 825 marker evaluation. Cross-checked the PR listing, tracker and PR references, and release history for uv 0.13.16. Ruled out astral-sh/uv#23527 as a fix because it configures wheel selection, astral-sh/uv#23026 because it covers PEP 850 ABI providers with ordinary wheel requirements, and astral-sh/uv#23549 because it carries index metadata for locking.
