# page_frames

[![check](https://github.com/partsfoundry/page_frames/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/partsfoundry/page_frames/actions/workflows/ci.yml?query=branch%3Amain)
[![proofs](https://github.com/partsfoundry/page_frames/actions/workflows/proofs.yml/badge.svg?branch=main)](https://github.com/partsfoundry/page_frames/actions/workflows/proofs.yml?query=branch%3Amain)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/partsfoundry/page_frames#license)
[![minimum Rust version](https://img.shields.io/badge/rust-1.87%2B-blue.svg)](https://github.com/partsfoundry/page_frames/blob/main/Cargo.toml)

A physical page frame allocator over a borrowed bitmap, where every frame starts used and
`mark_free` declares the ranges that are RAM.

It hands out 4 KiB frames of physical memory, one bit per frame, from a bitmap the caller owns. It
is the bottom of a kernel's memory hierarchy: page tables, the kernel heap, direct memory access
(DMA) buffers and user pages all ask it, and nothing sits underneath it to ask. The crate is
`no_std`, has no `unsafe` and one dependency,
[`memory_address_kinds`](https://github.com/partsfoundry/memory_address_kinds), whose
`PhysicalMemoryAddress` is the type of every address here, and is dual licensed
`MIT OR Apache-2.0`. Where a property it claims is carried by a Kani harness in the tree, the
harness carries a falsification patch that shows what turns it red.

The crate is not on crates.io: `Cargo.toml` sets `publish = false`, so `cargo add page_frames`
cannot find it. Depend on it by Git instead:

```sh
cargo add --git https://github.com/partsfoundry/page_frames --rev <full commit hash>
```

To build an address, depend on `memory_address_kinds` too, with this line under `[dependencies]`
in your `Cargo.toml`:

```toml
memory_address_kinds = { version = "0.1.0-pre.1", git = "https://github.com/partsfoundry/memory_address_kinds", tag = "v0.1.0-pre.1" }
```

Use the `memory_address_kinds` release tag that `Cargo.toml` names at the `page_frames` commit
you pin. Another tag, or a `rev` of the same commit, gives a different `PhysicalMemoryAddress` type
that does not match the one this crate takes.

`cargo doc --open` builds the documentation. docs.rs has no page for this crate until its first
release on crates.io.

## EXAMPLES

The wiring an early boot does. Name the span, hand it a bitmap, declare what is real RAM, then
reserve what inside it is already spoken for:

```rust
use memory_address_kinds::PhysicalMemoryAddress;
use page_frames::{FRAME_BYTES, PageFrameAllocator};

const BASE: PhysicalMemoryAddress = PhysicalMemoryAddress::new(0x4000_0000);
const TOTAL: usize = 64; // 64 frames of address space

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut bitmap = [0u8; PageFrameAllocator::bitmap_size_bytes(TOTAL)];
    let mut allocator = PageFrameAllocator::new(BASE, TOTAL, &mut bitmap);
    assert_eq!(allocator.stats().free_frames(), 0); // nothing is free until someone says so

    allocator.mark_free(BASE, TOTAL as u64 * FRAME_BYTES); // all of it is real RAM
    allocator.mark_used(BASE, 4 * FRAME_BYTES); // the first four frames hold the kernel image

    let frame = allocator.allocate().ok_or("60 frames are free")?;
    assert!(frame.physical_address().get() >= BASE.get() + 4 * FRAME_BYTES);
    allocator.free(frame);

    let run = allocator.allocate_contiguous(8)?;
    allocator.free_contiguous(run, 8);
    assert_eq!(allocator.stats().free_frames(), TOTAL - 4);
    Ok(())
}
```

## What is proven

Eleven Kani harnesses, each over an 8-frame bitmap with arbitrary contents unless its bullet says
otherwise:

- `containing` rounds every address down to an aligned frame that holds it.
- `bitmap_size_bytes` gives enough bytes for every frame count up to 2^40.
- A frame's address and its bitmap index are inverses, for every aligned base and totals up to 2^20.
- Two back-to-back allocations at base 0 never return the same frame.
- Every frame `allocate` returns at base `0x4000_0000` lies on a frame boundary inside the allocator's span.
- `mark_free` frees only frames wholly inside its range, from an all-used bitmap, for every aligned base, start and length.
- `mark_used` claims exactly the frames its range touches, from an all-free bitmap, for every aligned base, start and length.
- Over two frames that end at `2^64`, both used, `mark_free` frees both and `mark_used` then claims the top one.
- After any one of `mark_free`, `mark_used`, `allocate`, `allocate_contiguous` or `free` at base 0, the
  used count equals the number of set bits.
- A successful `allocate_contiguous` at base 0 returns a run that was all free and is now all used.
- A successful `allocate_contiguous_aligned` at base `0x4000_1000` returns a run that starts on the requested alignment of 1, 2, 4 or 8 frames, was all free before and is all used after.

No harness covers `free_contiguous`, `new`, `largest_free_run`, or the panics in `free` and
`free_contiguous`; the host tests cover them.

## Design

A bitmap, not a free list. A free list links each free frame to the next through the frame itself,
which costs no metadata. It cannot answer a request for eight physically adjacent frames, and a
device doing DMA needs exactly that, because it reads physical addresses with no memory management
unit (MMU) to hide a scattered buffer. A bitmap also keeps its state outside the memory it manages,
so its logic tests on the host with no memory at all. The cost is one bit per frame: 32 KiB of
bitmap per GiB of RAM.

Everything starts used. `new` marks every frame used, and a frame becomes allocatable after a
`mark_free` names its range as RAM. `free` and `free_contiguous` mark a used frame free without
asking how it became used, so a caller must pass only frames an allocation returned; freeing a
frame that was never declared RAM or that `mark_used` reserved frees it. A bitmap that started free
would hand out a memory-mapped device's registers as scratch memory. While the caller frees only
what an allocation returned, starting used makes the worst case wasted memory, never a write to a
device.

Reserved memory rounds out and usable memory rounds in. `mark_used` claims every frame its range
touches. A kernel image that ends at `0x4009_7010` still owns the frame at `0x4009_7000`, which
holds its last 16 bytes. Rounding that end down would free the frame, and the next allocation would
overwrite the tail of the kernel. `mark_free` frees only the frames wholly inside its range, because
a frame at an unaligned end also holds bytes nobody said were RAM. Either rule wastes at most one
frame at each end of a region. Getting either one wrong corrupts whatever owns the other bytes.

The bitmap spans from the lowest frame to the highest, holes included. While the caller frees only
what an allocation returned, a hole never gets freed, and a frame's index stays one subtraction and
one division.

## Building and testing

Install Rust with `rustup` from [rustup.rs](https://rustup.rs). `cargo test` also needs a C
toolchain for the host linker, for example `apt-get install -y build-essential` on Debian and
Ubuntu; `cargo build` does not.

```sh
cargo build
cargo test
rustup target add x86_64-unknown-none aarch64-unknown-none-softfloat riscv64imac-unknown-none-elf
cargo build --lib --target x86_64-unknown-none
cargo build --lib --target aarch64-unknown-none-softfloat
cargo build --lib --target riscv64imac-unknown-none-elf
```

The tests run on the host and need no emulator.

### Running the proofs

Install Kani first: `cargo install --locked
kani-verifier --version 0.68.0`, then `cargo kani setup`. The setup step downloads a model
checker and installs a nightly Rust toolchain through rustup, so it needs network access and takes
about 500 megabytes of disk under Kani's directory, and about 1.5 gigabytes more for the toolchain
under rustup's.

`cargo kani` runs all eleven harnesses. On a shared build machine it took about two minutes, the first
build included, with its largest process at about 600 megabytes. One harness runs alone with its
full path:

```sh
cargo kani --harness verification::two_allocations_are_distinct --exact
```

Warnings you may see on a passing run, and that mean nothing, include `use of an unstable
feature`, `Found the following unsupported constructs`, `aborting path on assume(false)`, checks
described as unreachable code, and future-compatibility warnings from Kani's toolchain. The last
line is the answer: `Complete - 11
successfully verified harnesses, 0 failures, 11 total.`

### Running one falsification patch

The patch below makes `allocate` mark the frame it hands out as free, so the next allocation can
return the same frame. Each patch `falsifications/verification.<name>.patch` replays the harness
`verification::<name>`:

```sh
patch -p1 --no-backup-if-mismatch < falsifications/verification.two_allocations_are_distinct.patch
cargo kani --harness verification::two_allocations_are_distinct --exact   # ends VERIFICATION:- FAILED
patch -R -p1 --no-backup-if-mismatch < falsifications/verification.two_allocations_are_distinct.patch
```

The failing run reports `Status: FAILURE` on
`core::panicking::assert_failed_inner.assertion.2`, at `library/core/src/panicking.rs` line 452,
then `VERIFICATION:- FAILED`. Kani prints the check's message as a placeholder (`This is a
placeholder message; Kani doesn't support message formatted at runtime`), because it cannot format
a message at run time.

## BUGS

- `free` and `free_contiguous` cannot tell a frame an allocation returned from one `new` left used or
  `mark_used` reserved. Freeing such a frame does not panic, and a later allocation can return it.
- `allocate_contiguous` takes no alignment beyond one frame, and `allocate_contiguous_aligned` accepts only a power-of-two alignment in frames; a device that needs any other alignment cannot ask for one.
- The crate needs a 64-bit `usize`. The code casts a frame count and a bitmap index between `u64`
  and `usize`, and a `const` assertion refuses to build on a narrower target.
- `allocate_contiguous` leaves the scan hint where it was, so the next `allocate` scans over the run's
  frames before it finds a free one. The answer stays correct; only the scan is longer.
- `largest_free_run` walks every frame, and `allocate_contiguous` stops at the first run it finds and
  walks every frame only when none is long enough.

## Minimum Rust version

Rust 1.87 is the oldest release this crate is tested on. Check it with
`rustup toolchain install 1.87 --profile minimal`, `cargo +1.87 test`, and the bare-metal builds
after adding the targets to that toolchain:

```sh
rustup target add --toolchain 1.87 x86_64-unknown-none aarch64-unknown-none-softfloat riscv64imac-unknown-none-elf
cargo +1.87 build --lib --target x86_64-unknown-none
cargo +1.87 build --lib --target aarch64-unknown-none-softfloat
cargo +1.87 build --lib --target riscv64imac-unknown-none-elf
```

## License

Licensed under either of the MIT license (`LICENSE-MIT`) or the Apache License, Version 2.0
(`LICENSE-APACHE`), at your option.
