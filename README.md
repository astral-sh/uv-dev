# Installing torch 2.16.0+xpu failed on resolving dependency triton-xpu

Issue astral-sh/uv#24188

Classification `duplicate`

## Summary

The reporter used uv 0.14.0 on Windows 11 with Python 3.15.3 in a new project with `requires-python = ">=3.15"`. Both `torch` and `triton-xpu` have entries in `[tool.uv.sources]` pointing to `pytorch-xpu`, an index marked `explicit = true`.

When the project declares `torch>=2.16` alone, uv reports that the Python `<3.16` branch can see `triton-xpu` versions only through `3.3.0b1`, while Torch requires `>=3.9.1,<3.10.dev0`. The reporter says an unconstrained `uv add torch` selects `torch==2.14.1+xpu`, and adding both packages directly selects `torch==2.16.0+xpu` and `triton-xpu==3.9.1`.

astral-sh/uv#8253 tracks explicit index pins for transitive dependencies. astral-sh/uv#17022 confirms the same XPU workaround, astral-sh/uv#19095 documents it under the current package name, and astral-sh/uv#9409 shows the same limitation during universal locking.

## Draft response

With `explicit = true`, uv uses the PyTorch XPU index for packages pinned to it. A `[tool.uv.sources]` entry takes effect when the project declares the package as a dependency. In your example, `triton-xpu` is only a dependency of `torch`, so uv skips that index for it.

Keep the existing source entry and run `uv add "torch>=2.16" triton-xpu` to declare Triton directly and keep your Torch version requirement. The PyTorch guide’s Intel GPU example uses this setup. Support for applying source pins to transitive dependencies is tracked in astral-sh/uv#8253.

## Classification

The failed resolution and successful direct add match the explicit-index behavior tracked in astral-sh/uv#8253. The uv 0.14.0 guide already documents declaring `triton-xpu` directly for this setup, and maintainer comments confirm the behavior predates this release.

## Related

- Explicit index not respected for transitive dependency (issue, open). Canonical tracker for applying an explicit index pin to a transitive dependency. A maintainer confirmed that project sources apply to declared dependencies and that adding the transitively required package directly activates its pin. astral-sh/uv#8253
- ERROR: pytorch-triton-xpu was not found in the package registry (issue, closed). Same PyTorch XPU index setup and direct-dependency workaround with the older `pytorch-triton-xpu` name. Torch 2.9.1 reported the package missing, while Torch 2.16 reports that the available versions miss its required range. astral-sh/uv#17022
- Update PyTorch documentation for PyTorch 2.11 (PR, merged). Updated the Intel GPU example to use `triton-xpu` and kept it in both `project.dependencies` and the sources table. That documented setup shipped before uv 0.14.0. astral-sh/uv#19095
- Installing torch+xpu on Windows (issue, closed). A maintainer confirmed the same explicit-index limitation and direct-dependency workaround. The older Torch build required Triton only for Linux, so a Windows-only lock also worked in that case. astral-sh/uv#9409

## Supporting evidence

The PyTorch guide at the 0.14.0 tag puts `triton-xpu` in `project.dependencies` and pins it to the named XPU index in `[tool.uv.sources]`. The resolver builds its index pin map from requirements in the manifest. The available versions in the error describe the candidates uv considered with that configuration. The Windows install outcomes are from the report. [PyTorch guide in uv 0.14.0](https://github.com/astral-sh/uv/blob/0.14.0/docs/guides/integration/pytorch.md#using-a-pytorch-index) · [Resolver index pinning](https://github.com/astral-sh/uv/blob/0.14.0/crates/uv-resolver/src/resolver/indexes.rs)

Searched open and closed issues and open, closed, and merged PRs for `triton-xpu`, `pytorch-triton-xpu`, the reported Torch and Triton versions, and the no-solution diagnostic. Searched separately for older-version selection, explicit index pins, indirect dependencies, and `tool.uv.sources`. Followed maintainer comments and duplicate links to astral-sh/uv#8253 and checked merged index and PyTorch changes against the uv 0.14.0 guide. Ruled out astral-sh/uv#10046, which handles missing platform wheels, and astral-sh/uv#10693, which concerns inconsistent CUDA wheel metadata.
