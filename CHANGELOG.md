# Changelog

Dates are UTC. One line per release, what changed and why, so a reader of the diff has the
sentence beside it.

## Unreleased

- `Cargo.toml` carries an `include` list, so the package ships only the source, the tests, the
  falsification patches, the README, the changelog and the two license texts.
- The crate page, every public method and constant, `Stats`, the error types and the README carry
  examples; the README's examples run as doctests, and examples that return `Option` or `Result`
  use `?`.
- `mark_free` and `mark_used` compute the range end in `u128`, so a span ending at `2^64` keeps its
  last frame, and `PageFrameAllocator::new` panics when the span's last frame is past `u64::MAX`.
- The fields of `Stats` are private, behind `frames` and `used_frames` accessors. `free_frames`
  stays, and a caller can no longer build a snapshot whose `free_frames` underflows.
- `PageFrame::try_aligned` returns `Result<PageFrame, PhysicalAddressError>` in place of
  `Option<PageFrame>`, and `PhysicalAddressError` says `address is not frame-aligned`.
- `allocate_contiguous` and `allocate_contiguous_aligned` return
  `Result<PageFrame, AllocateError>` in place of `Option<PageFrame>`, and `AllocateError` names
  `OutOfMemory`, `ZeroFrames`, `RequestTooLarge`, `AlignmentNotPowerOfTwo` and `AlignmentOverflow`.
- `alloc`, `alloc_contiguous` and `alloc_contiguous_aligned` are `allocate`,
  `allocate_contiguous` and `allocate_contiguous_aligned`, and `mark_free` and `mark_used` name
  their length `size_bytes`.
- `Stats` implements `Hash`, and `PageFrameAllocator` implements `Debug` over its base, total,
  used and hint fields.

## 0.1.0-pre.1 (2026-12-26)

- First version.
- Every physical address is a `memory_address_kinds::PhysicalMemoryAddress` in place of a `u64`,
  so that a virtual or a device address cannot name a frame. A caller wraps with
  `PhysicalMemoryAddress::new` and unwraps with `get`. `PageFrame`'s `Debug` output prints the
  address in hexadecimal. The crate now depends on `memory_address_kinds`.
- `memory_address_kinds` is pinned by its release tag `v0.1.0-pre.1` in place of a commit. A caller
  that pins it by `rev` must name the same `tag`, because Cargo reads the two as different sources
  and the address types do not match.

## BUGS

- The template's lag check guards the CI pin, not this file; a change that matters to a user of
  the crate belongs in a release line here.
