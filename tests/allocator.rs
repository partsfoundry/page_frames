//! Host tests for the frame allocator. No emulator, no hardware, milliseconds.

use memory_address_kinds::PhysicalMemoryAddress;
use page_frames::{AllocateError, FRAME_BYTES, PageFrame, PageFrameAllocator};

const BASE: PhysicalMemoryAddress = PhysicalMemoryAddress::new(0x4000_0000);

/// 64 frames = 256 KiB of pretend RAM, 8 bytes of bitmap.
fn allocator(bitmap: &mut [u8]) -> PageFrameAllocator<'_> {
    let mut a = PageFrameAllocator::new(BASE, 64, bitmap);
    a.mark_free(BASE, 64 * FRAME_BYTES);
    a
}

#[test]
fn everything_starts_used() {
    let mut bits = [0u8; 8];
    let a = PageFrameAllocator::new(BASE, 64, &mut bits);

    // Memory is guilty until proven innocent. If this ever defaults to free, the
    // allocator will happily hand out the MMIO hole where the UART lives.
    assert_eq!(a.stats().used_frames(), 64);
    assert_eq!(a.stats().free_frames(), 0);
}

#[test]
fn stats_can_key_a_set() {
    let mut bits = [0u8; 8];
    let a = allocator(&mut bits);
    let stats = a.stats();
    let mut set = std::collections::HashSet::new();
    set.insert(stats);
    assert!(set.contains(&stats));
    assert!(set.contains(&a.stats()));
}

#[test]
fn an_allocator_prints_its_four_fields() {
    let mut bits = [0u8; 8];
    let mut a = PageFrameAllocator::new(BASE, 64, &mut bits);
    assert_eq!(
        format!("{a:?}"),
        "PageFrameAllocator { base: PhysicalMemoryAddress(0x40000000), total: 64, used: 64, hint: 0 }"
    );

    a.mark_free(BASE, 64 * FRAME_BYTES);
    let frame = a.allocate().unwrap();
    assert_eq!(frame.physical_address(), BASE);
    assert_eq!(
        format!("{a:?}"),
        "PageFrameAllocator { base: PhysicalMemoryAddress(0x40000000), total: 64, used: 1, hint: 1 }"
    );
}

#[test]
fn stats_accessors_agree_with_free_frames() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    let before = a.stats();
    assert_eq!(before.frames(), 64);
    assert_eq!(before.used_frames(), 0);
    assert_eq!(before.free_frames(), 64);
    assert_eq!(before.frames(), before.used_frames() + before.free_frames());

    let f = a.allocate().unwrap();
    let allocated = a.stats();
    assert_eq!(allocated.frames(), 64);
    assert_eq!(allocated.used_frames(), 1);
    assert_eq!(allocated.free_frames(), 63);
    assert_eq!(
        allocated.frames(),
        allocated.used_frames() + allocated.free_frames()
    );

    a.free(f);
    let freed = a.stats();
    assert_eq!(freed.frames(), 64);
    assert_eq!(freed.used_frames(), 0);
    assert_eq!(freed.free_frames(), 64);
    assert_eq!(freed.frames(), freed.used_frames() + freed.free_frames());
}

#[test]
#[should_panic(expected = "base must be frame-aligned")]
fn new_refuses_an_unaligned_base() {
    let mut bits = [0u8; 8];
    let _ = PageFrameAllocator::new(PhysicalMemoryAddress::new(BASE.get() + 1), 64, &mut bits);
}

#[test]
#[should_panic(expected = "bitmap too small")]
fn new_refuses_a_bitmap_that_is_too_small() {
    let mut bits = [0u8; 7];
    let _ = PageFrameAllocator::new(BASE, 64, &mut bits);
}

#[test]
fn alloc_hands_out_distinct_frames() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    let mut seen = Vec::new();
    while let Some(f) = a.allocate() {
        assert!(!seen.contains(&f), "handed out {f:?} twice");
        assert_eq!(
            f.physical_address().get() % FRAME_BYTES,
            0,
            "not frame-aligned"
        );
        seen.push(f);
    }

    assert_eq!(seen.len(), 64);
    assert_eq!(a.stats().free_frames(), 0);
}

#[test]
fn free_returns_a_frame_to_the_pool() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    let f = a.allocate().unwrap();
    assert_eq!(a.stats().used_frames(), 1);

    a.free(f);
    assert_eq!(a.stats().used_frames(), 0);

    assert_eq!(
        a.allocate(),
        Some(f),
        "should reuse the frame we just freed"
    );
}

#[test]
#[should_panic(expected = "double free")]
fn double_free_panics() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    let f = a.allocate().unwrap();
    a.free(f);
    a.free(f);
}

#[test]
#[should_panic(expected = "do not own")]
fn freeing_a_foreign_frame_panics() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);
    a.free(PageFrame::from_physical_address(
        PhysicalMemoryAddress::new(0xdead_0000),
    ));
}

// --- the one that actually matters ---

#[test]
fn mark_used_claims_partially_covered_frames() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    // A region covering frame 0 entirely and ONE BYTE of frame 1.
    //
    // This is the shape of our real kernel image, which ends at 0x40097010: not
    // frame-aligned. If mark_used rounds the end DOWN, frame 1 stays free, gets handed
    // out, and something writes over the tail of the kernel.
    a.mark_used(BASE, FRAME_BYTES + 1);

    assert_eq!(
        a.stats().used_frames(),
        2,
        "must claim BOTH frames, not just the full one"
    );

    // And prove it by exhausting the allocator: neither frame may come back.
    // The loop is bounded by the frame count, so an allocator that never runs dry fails the
    // assertions below and does not hang the run.
    let mut handed_out = Vec::new();
    for _ in 0..64 {
        let Some(f) = a.allocate() else { break };
        handed_out.push(f.physical_address().get());
    }
    assert!(!handed_out.contains(&BASE.get()), "handed out frame 0");
    assert!(
        !handed_out.contains(&(BASE.get() + FRAME_BYTES)),
        "handed out frame 1, which contains the last byte of the kernel"
    );
}

#[test]
fn mark_used_of_an_unaligned_start_claims_the_frame_it_starts_in() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    // Starts halfway through frame 2, ends halfway through frame 3.
    a.mark_used(
        PhysicalMemoryAddress::new(BASE.get() + 2 * FRAME_BYTES + 100),
        FRAME_BYTES,
    );

    assert_eq!(a.stats().used_frames(), 2, "must claim frames 2 and 3");
}

#[test]
fn mark_used_is_idempotent() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    a.mark_used(BASE, 4 * FRAME_BYTES);
    a.mark_used(BASE, 4 * FRAME_BYTES);
    a.mark_used(
        PhysicalMemoryAddress::new(BASE.get() + FRAME_BYTES),
        FRAME_BYTES,
    );

    // The kernel image, the DTB, and the bitmap can overlap. Reserving a frame twice
    // must not corrupt the used count, or the allocator's accounting drifts and the
    // "free memory" number in the banner becomes a lie.
    assert_eq!(a.stats().used_frames(), 4);
}

#[test]
fn regions_outside_our_range_are_ignored() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    // The device tree can describe reserved regions in memory we do not manage (MMIO,
    // secure-world firmware). Clamping rather than panicking is the whole point.
    a.mark_used(PhysicalMemoryAddress::new(0), FRAME_BYTES); // below our base
    a.mark_used(
        PhysicalMemoryAddress::new(BASE.get() + 1000 * FRAME_BYTES),
        FRAME_BYTES,
    ); // above our top

    assert_eq!(a.stats().used_frames(), 0);
}

// --- mark_free rounds inward, the mirror of mark_used ---

/// An allocator over 64 frames with nothing freed yet, as `new` leaves it.
fn all_used(bitmap: &mut [u8]) -> PageFrameAllocator<'_> {
    PageFrameAllocator::new(BASE, 64, bitmap)
}

/// The frame indices `a` holds free, lowest first.
fn free_frames(a: &PageFrameAllocator<'_>) -> Vec<u64> {
    (0..64)
        .filter(|&i| {
            a.is_used(PageFrame::from_physical_address(
                PhysicalMemoryAddress::new(BASE.get() + i * FRAME_BYTES),
            )) == Some(false)
        })
        .collect()
}

#[test]
fn mark_free_of_an_unaligned_start_keeps_the_frame_it_starts_in() {
    let mut bits = [0u8; 8];
    let mut a = all_used(&mut bits);

    // A usable region from 100 bytes into frame 2 to the end of frame 5. Frame 2's first 100
    // bytes were never said to be RAM, so frame 2 stays used.
    a.mark_free(
        PhysicalMemoryAddress::new(BASE.get() + 2 * FRAME_BYTES + 100),
        4 * FRAME_BYTES - 100,
    );

    assert_eq!(free_frames(&a), [3, 4, 5]);
    assert_eq!(a.stats().free_frames(), 3);
}

#[test]
fn mark_free_of_an_unaligned_end_keeps_the_frame_it_ends_in() {
    let mut bits = [0u8; 8];
    let mut a = all_used(&mut bits);

    // Frames 2 to 4 whole, then the first byte of frame 5.
    a.mark_free(
        PhysicalMemoryAddress::new(BASE.get() + 2 * FRAME_BYTES),
        3 * FRAME_BYTES + 1,
    );

    assert_eq!(free_frames(&a), [2, 3, 4]);
}

#[test]
fn mark_free_of_a_region_smaller_than_a_frame_frees_nothing() {
    let mut bits = [0u8; 8];
    let mut a = all_used(&mut bits);

    // Inside one frame, touching neither of its edges.
    a.mark_free(
        PhysicalMemoryAddress::new(BASE.get() + 7 * FRAME_BYTES + 16),
        FRAME_BYTES - 32,
    );
    // Starting on a boundary, one byte short of a whole frame.
    a.mark_free(
        PhysicalMemoryAddress::new(BASE.get() + 9 * FRAME_BYTES),
        FRAME_BYTES - 1,
    );

    assert_eq!(a.stats().free_frames(), 0);
    assert_eq!(a.allocate(), None);
}

#[test]
fn mark_free_of_a_region_straddling_one_boundary_frees_nothing() {
    let mut bits = [0u8; 8];
    let mut a = all_used(&mut bits);

    // The second half of frame 3 and the first half of frame 4: a whole frame's worth of bytes,
    // and no whole frame.
    a.mark_free(
        PhysicalMemoryAddress::new(BASE.get() + 3 * FRAME_BYTES + FRAME_BYTES / 2),
        FRAME_BYTES,
    );

    assert_eq!(a.stats().free_frames(), 0);

    // Twice as long, it covers exactly frame 4 and part of frames 3 and 5.
    a.mark_free(
        PhysicalMemoryAddress::new(BASE.get() + 3 * FRAME_BYTES + FRAME_BYTES / 2),
        2 * FRAME_BYTES,
    );

    assert_eq!(free_frames(&a), [4]);
}

// --- contiguous allocation, the reason we're a bitmap ---

#[test]
fn alloc_contiguous_returns_adjacent_frames() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    let first = a.allocate_contiguous(4).unwrap();
    assert_eq!(a.stats().used_frames(), 4);

    for i in 0..4u64 {
        let f = PageFrame::from_physical_address(PhysicalMemoryAddress::new(
            first.physical_address().get() + i * FRAME_BYTES,
        ));
        assert_eq!(
            a.is_used(f),
            Some(true),
            "frame {i} of the run isn't marked"
        );
    }
}

#[test]
fn alloc_contiguous_skips_a_fragmented_gap() {
    let mut bits = [0u8; 8];
    let mut a = PageFrameAllocator::new(BASE, 64, &mut bits);
    a.mark_free(BASE, 64 * FRAME_BYTES);

    // Punch a hole so the first plausible run is too short: frames 0-2 free, 3 used,
    // then everything else free. A request for 4 must skip past the hole.
    a.mark_used(
        PhysicalMemoryAddress::new(BASE.get() + 3 * FRAME_BYTES),
        FRAME_BYTES,
    );

    let first = a.allocate_contiguous(4).unwrap();
    assert_eq!(
        first.physical_address(),
        PhysicalMemoryAddress::new(BASE.get() + 4 * FRAME_BYTES),
        "should start after the hole, not before it"
    );
}

#[test]
fn alloc_contiguous_fails_when_no_run_is_long_enough() {
    let mut bits = [0u8; 8];
    let mut a = PageFrameAllocator::new(BASE, 64, &mut bits);
    a.mark_free(BASE, 64 * FRAME_BYTES);

    // Reserve every other frame. Now the longest free run is 1.
    for i in (0..64).step_by(2) {
        a.mark_used(
            PhysicalMemoryAddress::new(BASE.get() + i * FRAME_BYTES),
            FRAME_BYTES,
        );
    }

    assert_eq!(a.allocate_contiguous(2), Err(AllocateError::OutOfMemory));
    assert!(a.allocate_contiguous(1).is_ok());
}

#[test]
fn alloc_contiguous_of_everything_works_exactly_once() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    assert!(a.allocate_contiguous(64).is_ok());
    assert_eq!(a.stats().free_frames(), 0);
    assert_eq!(a.allocate_contiguous(1), Err(AllocateError::OutOfMemory));
}

#[test]
fn alloc_contiguous_aligned_starts_on_the_boundary() {
    let mut bits = [0u8; 8];
    // A base one frame past a 64 KiB boundary, so the index and the address disagree.
    let base = PhysicalMemoryAddress::new(BASE.get() + FRAME_BYTES);
    let mut a = PageFrameAllocator::new(base, 64, &mut bits);
    a.mark_free(base, 64 * FRAME_BYTES);

    let first = a.allocate_contiguous_aligned(2, 16).unwrap();
    assert_eq!(first.physical_address().get() % (16 * FRAME_BYTES), 0);
    assert_eq!(
        first.physical_address(),
        PhysicalMemoryAddress::new(BASE.get() + 16 * FRAME_BYTES)
    );
    assert_eq!(a.stats().used_frames(), 2);
    // Exactly the run is taken: both its frames, and neither neighbor.
    for (index, used) in [(14, false), (15, true), (16, true), (17, false)] {
        assert_eq!(
            a.is_used(PageFrame::from_physical_address(
                PhysicalMemoryAddress::new(base.get() + index * FRAME_BYTES)
            )),
            Some(used),
            "frame {index}"
        );
    }
    // The frames below the boundary were skipped, not taken.
    assert_eq!(
        a.is_used(PageFrame::from_physical_address(base)),
        Some(false)
    );
}

#[test]
fn alloc_contiguous_aligned_skips_a_used_frame_inside_an_aligned_run() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);
    a.mark_used(
        PhysicalMemoryAddress::new(BASE.get() + 3 * FRAME_BYTES),
        FRAME_BYTES,
    );

    let first = a.allocate_contiguous_aligned(4, 8).unwrap();
    assert_eq!(
        first.physical_address(),
        PhysicalMemoryAddress::new(BASE.get() + 8 * FRAME_BYTES)
    );
}

#[test]
fn alloc_contiguous_aligned_refuses_what_it_cannot_place() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    assert_eq!(
        a.allocate_contiguous_aligned(1, 3),
        Err(AllocateError::AlignmentNotPowerOfTwo),
        "not a power of two"
    );
    assert_eq!(
        a.allocate_contiguous_aligned(0, 1),
        Err(AllocateError::ZeroFrames)
    );
    assert_eq!(
        a.allocate_contiguous_aligned(65, 1),
        Err(AllocateError::RequestTooLarge)
    );
    assert_eq!(
        a.allocate_contiguous_aligned(usize::MAX, 1),
        Err(AllocateError::RequestTooLarge)
    );
    assert_eq!(
        a.allocate_contiguous_aligned(1, 1 << 63),
        Err(AllocateError::AlignmentOverflow),
        "alignment in bytes overflows"
    );
    assert_eq!(a.stats().used_frames(), 0, "a refusal takes nothing");
    // 64 frames hold exactly one aligned run of 64, and no second one.
    assert!(a.allocate_contiguous_aligned(64, 64).is_ok());
    assert_eq!(
        a.allocate_contiguous_aligned(1, 1),
        Err(AllocateError::OutOfMemory)
    );
}

#[test]
fn allocate_error_names_each_refusal() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    assert_eq!(a.allocate_contiguous(0), Err(AllocateError::ZeroFrames));
    assert_eq!(
        a.allocate_contiguous(65),
        Err(AllocateError::RequestTooLarge)
    );
    assert_eq!(
        a.allocate_contiguous_aligned(1, 3),
        Err(AllocateError::AlignmentNotPowerOfTwo)
    );
    assert_eq!(
        a.allocate_contiguous_aligned(1, 1 << 63),
        Err(AllocateError::AlignmentOverflow)
    );

    // Reserve every other frame so no run of two exists.
    for i in (0..64).step_by(2) {
        a.mark_used(
            PhysicalMemoryAddress::new(BASE.get() + i * FRAME_BYTES),
            FRAME_BYTES,
        );
    }
    assert_eq!(a.allocate_contiguous(2), Err(AllocateError::OutOfMemory));

    let messages = [
        (
            AllocateError::OutOfMemory,
            "no free run of frames satisfies the request",
        ),
        (AllocateError::ZeroFrames, "zero frames were requested"),
        (
            AllocateError::RequestTooLarge,
            "the request is larger than the frames the allocator manages",
        ),
        (
            AllocateError::AlignmentNotPowerOfTwo,
            "the alignment is not a power of two",
        ),
        (
            AllocateError::AlignmentOverflow,
            "the alignment in bytes overflows",
        ),
    ];
    for (error, expected) in messages {
        assert_eq!(format!("{error}"), expected);
    }

    fn assert_traits<T>()
    where
        T: core::fmt::Debug + Clone + Copy + PartialEq + Eq + core::error::Error,
    {
    }
    assert_traits::<AllocateError>();
}

#[test]
fn free_contiguous_returns_the_whole_run() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    let before = a.stats();
    let first = a.allocate_contiguous(8).unwrap();
    a.free_contiguous(first, 8);
    assert_eq!(a.stats(), before);
    assert_eq!(a.largest_free_run(), 64);

    // The freed run is the lowest free frame again, so the next allocation starts there.
    assert_eq!(a.allocate(), Some(first));
}

#[test]
fn free_contiguous_of_nothing_frees_nothing() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    let before = a.stats();
    a.free_contiguous(PageFrame::from_physical_address(BASE), 0);
    assert_eq!(a.stats(), before);
}

#[test]
#[should_panic(expected = "double free")]
fn free_contiguous_refuses_a_run_with_a_free_frame() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    let first = a.allocate_contiguous(2).unwrap();
    a.free_contiguous(first, 3);
}

/// A refused run leaves the bitmap as it was: the check runs over the whole run before any frame
/// is freed, so a frame earlier in the run is still used after the panic.
#[test]
fn a_refused_free_contiguous_frees_no_frame() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    let first = a.allocate_contiguous(2).unwrap();
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        a.free_contiguous(first, 3);
    }));
    assert!(refused.is_err());
    assert_eq!(a.is_used(first), Some(true));
    assert_eq!(a.stats().used_frames(), 2);
}

#[test]
#[should_panic(expected = "reaches past")]
fn free_contiguous_refuses_a_run_past_the_end() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    let first = a.allocate_contiguous(64).unwrap();
    a.free_contiguous(first, 65);
}

#[test]
#[should_panic(expected = "do not own")]
fn free_contiguous_refuses_a_foreign_run() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);
    a.free_contiguous(
        PageFrame::from_physical_address(PhysicalMemoryAddress::new(0xdead_0000)),
        1,
    );
}

#[test]
fn bitmap_sizing() {
    assert_eq!(PageFrameAllocator::bitmap_size_bytes(0), 0);
    assert_eq!(PageFrameAllocator::bitmap_size_bytes(1), 1);
    assert_eq!(PageFrameAllocator::bitmap_size_bytes(8), 1);
    assert_eq!(PageFrameAllocator::bitmap_size_bytes(9), 2);

    // 128 MiB of RAM (a common size for a small virtual machine) is 32768 frames, so 4 KiB of bitmap.
    // One frame's worth of overhead to manage 128 MiB. That is the deal.
    assert_eq!(PageFrameAllocator::page_frames_in(0x800_0000), 32768);
    assert_eq!(PageFrameAllocator::bitmap_size_bytes(32768), 4096);
}

/// Boundaries the other tests missed: `is_used` could return `Some(true)` unconditionally, `index_of` could
/// refuse the base frame (`<` rotting to `<=`), and `page_frame_range` could turn a zero-byte range
/// into one frame (its guard's `||` rotting to `&&` makes `mark_used(physical_address, 0)` round the empty
/// range up). The base frame and the empty range are the boundaries no other test touched.
#[test]
fn the_base_frame_and_the_empty_range_are_exact() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    // The base frame is ours to answer for, free until allocated.
    assert_eq!(
        a.is_used(PageFrame::from_physical_address(BASE)),
        Some(false)
    );
    // One byte below it is not ours at all: None, never a verdict.
    assert_eq!(
        a.is_used(PageFrame::from_physical_address(
            PhysicalMemoryAddress::new(BASE.get() - FRAME_BYTES)
        )),
        None
    );

    // A zero-size range touches no frame, wherever it starts.
    a.mark_used(PhysicalMemoryAddress::new(BASE.get() + 100), 0);
    a.mark_used(BASE, 0);
    assert_eq!(
        a.is_used(PageFrame::from_physical_address(BASE)),
        Some(false)
    );

    // And an allocated frame answers true, so Some(false) above is not a stuck constant.
    let f = a.allocate().unwrap();
    assert_eq!(a.is_used(f), Some(true));
}

/// The other end of `index_of`, which the base-frame test above leaves open: the first frame past
/// the last one we manage.
///
/// 60 frames in an 8-byte bitmap on purpose. Index 60 is then a real bit *inside* the bitmap, still
/// 1 from the 0xff fill because `mark_free` clamps to `total`, so an inclusive upper bound answers
/// `Some(true)` for an address we do not own instead of crashing on a byte past the end. That is the
/// dangerous shape: `free` would find the bit set, sail past its double-free assert, clear a bit
/// outside the range and decrement `used` for somebody else's frame.
#[test]
fn a_frame_past_the_last_one_is_not_ours() {
    let mut bits = [0u8; 8];
    let mut a = PageFrameAllocator::new(BASE, 60, &mut bits);
    a.mark_free(BASE, 60 * FRAME_BYTES);

    assert_eq!(
        a.is_used(PageFrame::from_physical_address(
            PhysicalMemoryAddress::new(BASE.get() + 59 * FRAME_BYTES)
        )),
        Some(false)
    );
    assert_eq!(
        a.is_used(PageFrame::from_physical_address(
            PhysicalMemoryAddress::new(BASE.get() + 60 * FRAME_BYTES)
        )),
        None
    );
}

/// **Free frames and the longest free run are different numbers, and it is the second that fails a
/// boot.** A boot can hold 137 frames free and no run of 128; a total-free reading alone cannot
/// tell "out of memory" from "out of contiguity", and reading it as the former sends a search to
/// the wrong place.
#[test]
fn the_longest_free_run_is_not_the_free_count() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);

    // Whole and untouched: one run of everything.
    assert_eq!(a.largest_free_run(), 64);
    assert_eq!(a.stats().free_frames(), 64);

    // Punch a used frame into the middle. Free drops by one; the longest run halves.
    a.mark_used(
        PhysicalMemoryAddress::new(BASE.get() + 32 * FRAME_BYTES),
        FRAME_BYTES,
    );
    assert_eq!(a.stats().free_frames(), 63);
    assert_eq!(a.largest_free_run(), 32);
    assert_eq!(
        a.allocate_contiguous(33),
        Err(AllocateError::OutOfMemory),
        "63 frames are free and the longest run is 32: a 33-frame request must fail"
    );
    assert!(a.allocate_contiguous(32).is_ok(), "a 32-frame run is there");

    // Nothing free at all: a run of zero, and never a panic on an empty bitmap.
    let mut bits = [0u8; 8];
    let a = PageFrameAllocator::new(BASE, 64, &mut bits);
    assert_eq!(a.largest_free_run(), 0);
}

#[test]
fn a_span_that_ends_mid_frame_is_covered_but_not_whole() {
    // (span in bytes, whole frames, frames touched)
    let cases = [
        (0, 0, 0),
        (1, 0, 1),
        (FRAME_BYTES - 1, 0, 1),
        (FRAME_BYTES, 1, 1),
        (FRAME_BYTES + 1, 1, 2),
        (0x800_0000, 32768, 32768),
    ];
    for (span, whole, touched) in cases {
        assert_eq!(
            PageFrameAllocator::page_frames_in(span),
            whole,
            "whole {span}"
        );
        assert_eq!(
            PageFrameAllocator::page_frames_covering(span),
            touched,
            "covering {span}"
        );
    }
}

#[test]
fn an_unaligned_physical_address_is_refused_without_a_panic() {
    assert_eq!(
        PageFrame::try_aligned(BASE),
        Ok(PageFrame::from_physical_address(BASE))
    );
    assert!(PageFrame::try_aligned(PhysicalMemoryAddress::new(BASE.get() + 1)).is_err());
    assert!(PageFrame::try_aligned(PhysicalMemoryAddress::new(u64::MAX)).is_err());
}

#[test]
fn the_physical_address_error_reports_and_satisfies_its_traits() {
    fn assert_traits<T>()
    where
        T: core::fmt::Debug + Clone + Copy + PartialEq + Eq + core::error::Error,
    {
    }
    assert_traits::<page_frames::PhysicalAddressError>();

    let err = PageFrame::try_aligned(PhysicalMemoryAddress::new(BASE.get() + 1)).unwrap_err();
    assert_eq!(format!("{err}"), "address is not frame-aligned");
}

#[test]
fn a_frame_can_key_a_set() {
    let mut set = std::collections::HashSet::new();
    set.insert(PageFrame::from_physical_address(BASE));
    assert!(
        set.contains(&PageFrame::containing(PhysicalMemoryAddress::new(
            BASE.get() + 5
        )))
    );
}

#[test]
fn mark_free_and_mark_used_keep_the_top_frame() {
    let base = PhysicalMemoryAddress::new(0xFFFF_FFFF_FFFF_E000);
    let top = PageFrame::from_physical_address(PhysicalMemoryAddress::new(0xFFFF_FFFF_FFFF_F000));
    let mut bits = [0u8; 1];
    let mut a = PageFrameAllocator::new(base, 2, &mut bits);

    a.mark_free(base, 2 * FRAME_BYTES);
    assert_eq!(a.stats().free_frames(), 2);
    assert_eq!(a.is_used(top), Some(false));

    a.mark_used(top.physical_address(), FRAME_BYTES);
    assert_eq!(a.stats().used_frames(), 1);
    assert_eq!(a.is_used(top), Some(true));
    assert_eq!(
        a.is_used(PageFrame::from_physical_address(base)),
        Some(false)
    );
}

#[test]
#[should_panic(expected = "last frame is past u64::MAX")]
fn new_refuses_a_span_that_runs_past_the_address_space() {
    let base = PhysicalMemoryAddress::new(0xFFFF_FFFF_FFFF_E000);
    let mut bits = [0u8; 1];
    let _ = PageFrameAllocator::new(base, 3, &mut bits);
}

#[test]
fn a_contiguous_run_leaves_the_next_alloc_a_free_frame() {
    let mut bits = [0u8; 8];
    let mut a = allocator(&mut bits);
    let first = a.allocate().unwrap();
    let run = a.allocate_contiguous(4).unwrap();
    let next = a.allocate().unwrap();
    assert_eq!(first.physical_address(), BASE);
    assert_eq!(
        run.physical_address(),
        PhysicalMemoryAddress::new(BASE.get() + FRAME_BYTES)
    );
    assert_eq!(
        next.physical_address(),
        PhysicalMemoryAddress::new(BASE.get() + 5 * FRAME_BYTES),
        "the scan steps over the run"
    );
}
