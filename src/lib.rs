//! A physical frame allocator: hands out 4 KiB pages of physical memory from a bitmap, one bit per
//! frame. It is the bottom of the memory hierarchy; page tables, the kernel heap, direct memory
//! access (DMA) buffers and user pages all ask it, and nothing is underneath it to ask. Pure logic with no `unsafe`, so its
//! tests run on the host. It is a bitmap and not a free list because a device doing DMA needs
//! contiguous runs and because a bitmap tests on the host without an operating system.
//!
//! Name: ratified 2026-08-23. This name is settled. The crate is named `page_frames` rather than
//! `frames`, which collided with a compositor's own use of "frame" for a rendered screen update.
//! The page frame this crate hands out is also what a kernel names its capability for a page of
//! memory. This crate is the physical-page allocator that backs those page frames.
//!
//! The allocator owns every frame inside its span, and its bitmap records one bit per frame, used
//! or free, not how a frame became used. A frame an allocation returned reads used, and so does a
//! frame `new` left used because no `mark_free` named it RAM and a frame `mark_used` reserved.
//! [`PageFrameAllocator::free`] and [`PageFrameAllocator::free_contiguous`] check only that a
//! frame or run lies inside the span and is marked used, so a caller must free only frames an
//! allocation returned.
//!
//! # Examples
//!
//! ```
//! use memory_address_kinds::PhysicalMemoryAddress;
//! use page_frames::{FRAME_BYTES, PageFrameAllocator};
//! # fn main() { assert!(run().is_some()) }
//! # fn run() -> Option<()> {
//! let base = PhysicalMemoryAddress::new(0x4000_0000);
//! let mut bitmap = [0u8; PageFrameAllocator::bitmap_size_bytes(8)];
//! let mut allocator = PageFrameAllocator::new(base, 8, &mut bitmap);
//! allocator.mark_free(base, 8 * FRAME_BYTES);
//! allocator.mark_used(base, FRAME_BYTES);
//! let frame = allocator.allocate()?;
//! assert_eq!(allocator.stats().free_frames(), 6);
//! allocator.free(frame);
//! assert_eq!(allocator.stats().free_frames(), 7);
//! # Some(())
//! # }
//! ```

#![no_std]
#![forbid(unsafe_code)]

use memory_address_kinds::PhysicalMemoryAddress;

/// Runs the README's examples as doc tests, so the README cannot drift from the code.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;

// The casts between `u64` and `usize` below (a frame count, a bitmap index) are exact only where
// `usize` holds 64 bits; a narrower target would truncate them silently.
const _: () = assert!(usize::BITS >= 64, "page_frames needs a 64-bit usize");

/// 4 KiB. The unit the memory management unit (MMU) translates in, so it is the unit we
/// allocate in.
///
/// # Examples
///
/// ```
/// use page_frames::FRAME_BYTES;
///
/// assert_eq!(FRAME_BYTES, 4096);
/// ```
///
/// Name: ratified 2026-11-20. This name is settled.
pub const FRAME_BYTES: u64 = 4096;

/// The address is not frame-aligned, returned by [`PageFrame::try_aligned`].
///
/// # Examples
///
/// [`PageFrame::try_aligned`] returns it for an address that is not frame-aligned:
///
/// ```
/// use memory_address_kinds::PhysicalMemoryAddress;
/// use page_frames::PageFrame;
///
/// let error = match PageFrame::try_aligned(PhysicalMemoryAddress::new(1)) {
///     Err(error) => error,
///     Ok(_) => unreachable!("1 is not frame-aligned"),
/// };
/// assert_eq!(format!("{error}"), "address is not frame-aligned");
/// ```
///
/// Name: ratified 2026-12-27 (UTC). This name is settled.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalAddressError {}

impl core::fmt::Display for PhysicalAddressError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("address is not frame-aligned")
    }
}

impl core::error::Error for PhysicalAddressError {}

/// A physical address, guaranteed frame-aligned.
///
/// It adds alignment to [`PhysicalMemoryAddress`], whose kind keeps physical and virtual
/// addresses apart.
///
/// # Examples
///
/// A frame is an address that is known to be aligned, which is the point of the newtype:
///
/// ```
/// use memory_address_kinds::PhysicalMemoryAddress;
/// use page_frames::PageFrame;
///
/// // `containing` rounds down to the frame an arbitrary address falls in.
/// let inside = PageFrame::containing(PhysicalMemoryAddress::new(0x4000_0FFF));
/// assert_eq!(inside.physical_address(), PhysicalMemoryAddress::new(0x4000_0000));
/// let next = PageFrame::containing(PhysicalMemoryAddress::new(0x4000_1000));
/// assert_eq!(next.physical_address(), PhysicalMemoryAddress::new(0x4000_1000));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PageFrame(PhysicalMemoryAddress);

impl PageFrame {
    /// Name the frame at `physical_address`.
    ///
    /// Naming a frame is not the same as owning it. This type carries one invariant
    /// (the address is frame-aligned) and no claim about who the frame belongs to.
    /// A frame the allocator owns lies inside its span; the caller owns a frame from the
    /// moment an allocation returns it until it is freed. The bitmap records one bit per
    /// frame, used or free, and not whether an allocation returned the frame, so a caller
    /// must free only frames an allocation returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::PageFrame;
    ///
    /// let frame = PageFrame::from_physical_address(PhysicalMemoryAddress::new(0x4000_1000));
    /// assert_eq!(frame.physical_address(), PhysicalMemoryAddress::new(0x4000_1000));
    /// ```
    ///
    /// # Panics
    /// If `physical_address` is not frame-aligned.
    ///
    /// Name: ratified 2026-11-20. This name is settled.
    #[must_use]
    pub const fn from_physical_address(physical_address: PhysicalMemoryAddress) -> Self {
        assert!(
            physical_address.get().is_multiple_of(FRAME_BYTES),
            "address is not frame-aligned"
        );
        PageFrame(physical_address)
    }

    /// The frame at `physical_address`, or [`PhysicalAddressError`] when it is not frame-aligned:
    /// the fallible form of [`from_physical_address`](Self::from_physical_address), for a caller
    /// that holds an address it has not checked.
    ///
    /// # Errors
    /// Returns [`PhysicalAddressError`] when `physical_address` is not frame-aligned.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::PageFrame;
    ///
    /// fn main() -> Result<(), Box<dyn core::error::Error>> {
    ///     let frame = PageFrame::try_aligned(PhysicalMemoryAddress::new(0x4000_1000))?;
    ///     assert_eq!(frame.physical_address(), PhysicalMemoryAddress::new(0x4000_1000));
    ///     assert!(PageFrame::try_aligned(PhysicalMemoryAddress::new(0x4000_0001)).is_err());
    ///     Ok(())
    /// }
    /// ```
    ///
    /// Name: ratified 2026-11-20. This name is settled.
    pub const fn try_aligned(
        physical_address: PhysicalMemoryAddress,
    ) -> Result<Self, PhysicalAddressError> {
        if physical_address.get().is_multiple_of(FRAME_BYTES) {
            Ok(PageFrame(physical_address))
        } else {
            Err(PhysicalAddressError {})
        }
    }

    /// The frame containing `physical_address`, rounding down.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::PageFrame;
    ///
    /// let frame = PageFrame::containing(PhysicalMemoryAddress::new(0x4000_0FFF));
    /// assert_eq!(frame.physical_address(), PhysicalMemoryAddress::new(0x4000_0000));
    /// ```
    #[must_use]
    pub const fn containing(physical_address: PhysicalMemoryAddress) -> Self {
        PageFrame(PhysicalMemoryAddress::new(
            physical_address.get() - physical_address.get() % FRAME_BYTES,
        ))
    }

    /// The physical address of this frame's first byte.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::PageFrame;
    ///
    /// let frame = PageFrame::from_physical_address(PhysicalMemoryAddress::new(0x4000_1000));
    /// assert_eq!(frame.physical_address().get(), 0x4000_1000);
    /// ```
    ///
    /// Name: ratified 2026-11-20. This name is settled.
    #[must_use]
    pub const fn physical_address(self) -> PhysicalMemoryAddress {
        self.0
    }
}

/// A snapshot of an allocator's occupancy, from [`PageFrameAllocator::stats`]. The counts are
/// private and read through [`frames`](Self::frames), [`used_frames`](Self::used_frames) and
/// [`free_frames`](Self::free_frames).
///
/// # Examples
///
/// ```
/// use memory_address_kinds::PhysicalMemoryAddress;
/// use page_frames::PageFrameAllocator;
///
/// let mut bitmap = [0u8; 1];
/// let allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
/// let stats = allocator.stats();
/// assert_eq!(stats.frames(), 8);
/// assert_eq!(stats.used_frames(), 8);
/// assert_eq!(stats.free_frames(), 0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stats {
    frames: usize,
    used_frames: usize,
}

impl Stats {
    /// Frames the allocator tracks in total.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::PageFrameAllocator;
    ///
    /// let mut bitmap = [0u8; 1];
    /// let allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    /// assert_eq!(allocator.stats().frames(), 8);
    /// ```
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    #[must_use]
    pub const fn frames(&self) -> usize {
        self.frames
    }

    /// Frames currently marked used.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::PageFrameAllocator;
    ///
    /// let mut bitmap = [0u8; 1];
    /// let allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    /// assert_eq!(allocator.stats().used_frames(), 8);
    /// ```
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    #[must_use]
    pub const fn used_frames(&self) -> usize {
        self.used_frames
    }

    /// Frames currently available: `frames - used_frames`.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator};
    ///
    /// let mut bitmap = [0u8; 1];
    /// let mut allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    /// allocator.mark_free(PhysicalMemoryAddress::new(0), 8 * FRAME_BYTES);
    /// assert_eq!(allocator.stats().free_frames(), 8);
    /// ```
    ///
    /// Name: ratified 2026-11-20. This name is settled.
    #[must_use]
    pub fn free_frames(&self) -> usize {
        self.frames - self.used_frames
    }
}

/// A refused contiguous allocation, returned by [`PageFrameAllocator::allocate_contiguous`] and
/// [`PageFrameAllocator::allocate_contiguous_aligned`].
///
/// # Examples
///
/// ```
/// use memory_address_kinds::PhysicalMemoryAddress;
/// use page_frames::{AllocateError, PageFrameAllocator};
///
/// let mut bitmap = [0u8; 1];
/// let mut allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
/// assert_eq!(allocator.allocate_contiguous(2), Err(AllocateError::OutOfMemory));
/// assert_eq!(allocator.allocate_contiguous(0), Err(AllocateError::ZeroFrames));
/// ```
///
/// Name: ratified 2026-12-27 (UTC). This name is settled.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocateError {
    /// No free run of frames satisfies the request.
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    OutOfMemory,
    /// Zero frames were requested.
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    ZeroFrames,
    /// The request is larger than the frames the allocator manages.
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    RequestTooLarge,
    /// The alignment is not a power of two.
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    AlignmentNotPowerOfTwo,
    /// The alignment in bytes overflows.
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    AlignmentOverflow,
}

impl core::fmt::Display for AllocateError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self {
            Self::OutOfMemory => "no free run of frames satisfies the request",
            Self::ZeroFrames => "zero frames were requested",
            Self::RequestTooLarge => "the request is larger than the frames the allocator manages",
            Self::AlignmentNotPowerOfTwo => "the alignment is not a power of two",
            Self::AlignmentOverflow => "the alignment in bytes overflows",
        })
    }
}

impl core::error::Error for AllocateError {}

/// One bit per frame. `1` means used.
///
/// **Everything starts used**: a frame becomes allocatable after [`mark_free`](Self::mark_free)
/// names its range as RAM, so an unknown address (a memory-mapped input and output (MMIO) hole) is
/// not allocated while the caller frees only frames an allocation returned. A frame claimed free by
/// mistake is memory some other owner holds, and the allocator cannot detect that mistake.
///
/// # Examples
///
/// The wiring an early boot does: name the span, hand it a bitmap, then declare what is real RAM
/// and what inside it is already spoken for.
///
/// ```
/// use memory_address_kinds::PhysicalMemoryAddress;
/// use page_frames::{PageFrameAllocator, PageFrame, FRAME_BYTES};
/// # fn main() { assert!(run().is_some()) }
/// # fn run() -> Option<()> {
///
/// const BASE: PhysicalMemoryAddress = PhysicalMemoryAddress::new(0x4000_0000);
/// const TOTAL: usize = 64;                      // 64 frames of address space
/// let mut bitmap = [0u8; PageFrameAllocator::bitmap_size_bytes(TOTAL)];
/// let mut allocator = PageFrameAllocator::new(BASE, TOTAL, &mut bitmap);
///
/// // Nothing is free until someone says so: every frame starts used.
/// assert_eq!(allocator.stats().free_frames(), 0);
///
/// allocator.mark_free(BASE, TOTAL as u64 * FRAME_BYTES);        // all of it is real RAM
/// allocator.mark_used(BASE, 4 * FRAME_BYTES);                   // ... but the first four hold the kernel
/// assert_eq!(allocator.stats().free_frames(), TOTAL - 4);
///
/// let f = allocator.allocate()?;
/// assert!(f.physical_address().get() >= BASE.get() + 4 * FRAME_BYTES, "never hands back the kernel's own frames");
/// assert_eq!(allocator.stats().free_frames(), TOTAL - 5);
///
/// allocator.free(f);
/// assert_eq!(allocator.stats().free_frames(), TOTAL - 4);
/// # Some(())
/// # }
/// ```
pub struct PageFrameAllocator<'a> {
    bitmap: &'a mut [u8],
    /// Physical address of frame 0.
    base: PhysicalMemoryAddress,
    /// How many frames we track. May be less than `bitmap.len() * 8`.
    total: usize,
    used: usize,
    /// Where the next linear scan starts. Purely an optimization; correctness does not
    /// depend on it.
    hint: usize,
}

impl core::fmt::Debug for PageFrameAllocator<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("PageFrameAllocator")
            .field("base", &self.base)
            .field("total", &self.total)
            .field("used", &self.used)
            .field("hint", &self.hint)
            .finish()
    }
}

impl<'a> PageFrameAllocator<'a> {
    /// Bytes of bitmap needed to track `frames` frames.
    ///
    /// # Examples
    ///
    /// Nine frames need two bytes:
    ///
    /// ```
    /// use page_frames::PageFrameAllocator;
    ///
    /// assert_eq!(PageFrameAllocator::bitmap_size_bytes(9), 2);
    /// ```
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    #[must_use]
    pub const fn bitmap_size_bytes(frames: usize) -> usize {
        frames.div_ceil(8)
    }

    /// How many **whole** frames fit in `span_size_bytes`, truncating a partial frame at the end. For
    /// the frames a span must reach, partial ones included, use
    /// [`page_frames_covering`](Self::page_frames_covering).
    ///
    /// # Examples
    ///
    /// ```
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator};
    ///
    /// assert_eq!(PageFrameAllocator::page_frames_in(FRAME_BYTES + 1), 1);
    /// ```
    #[must_use]
    pub const fn page_frames_in(span_size_bytes: u64) -> usize {
        (span_size_bytes / FRAME_BYTES) as usize
    }

    /// How many frames `span_size_bytes` touch, rounding a partial frame at the end up: the count a
    /// bitmap must track to reach the end of the span.
    ///
    /// # Examples
    ///
    /// ```
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator};
    ///
    /// assert_eq!(PageFrameAllocator::page_frames_covering(FRAME_BYTES + 1), 2);
    /// ```
    ///
    /// Name: ratified 2026-11-20. This name is settled.
    #[must_use]
    pub const fn page_frames_covering(span_size_bytes: u64) -> usize {
        span_size_bytes.div_ceil(FRAME_BYTES) as usize
    }

    /// Create an allocator covering `total` frames starting at `base`, with **every
    /// frame marked used**.
    ///
    /// Call [`mark_free`](Self::mark_free) for each region of real RAM, then
    /// [`mark_used`](Self::mark_used) for everything inside it that is already spoken
    /// for: the kernel image, the device tree, and the bitmap itself.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::PageFrameAllocator;
    ///
    /// let base = PhysicalMemoryAddress::new(0x4000_0000);
    /// let mut bitmap = [0u8; PageFrameAllocator::bitmap_size_bytes(8)];
    /// let allocator = PageFrameAllocator::new(base, 8, &mut bitmap);
    /// assert_eq!(allocator.stats().used_frames(), 8);
    /// ```
    ///
    /// # Panics
    /// If `base` is not frame-aligned, if the span's last frame is past `u64::MAX`
    /// (`base + total * FRAME_BYTES` exceeds `2^64`), or if `bitmap` is too small.
    pub fn new(base: PhysicalMemoryAddress, total: usize, bitmap: &'a mut [u8]) -> Self {
        assert!(
            base.get().is_multiple_of(FRAME_BYTES),
            "base must be frame-aligned"
        );
        let span_end = u128::from(base.get()) + (total as u128) * u128::from(FRAME_BYTES);
        assert!(span_end <= 1u128 << 64, "last frame is past u64::MAX");
        assert!(
            bitmap.len() >= Self::bitmap_size_bytes(total),
            "bitmap too small: {} bytes for {} frames",
            bitmap.len(),
            total
        );

        bitmap.fill(0xff);

        Self {
            bitmap,
            base,
            total,
            used: total,
            hint: 0,
        }
    }

    /// The allocator's current occupancy.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::PageFrameAllocator;
    ///
    /// let mut bitmap = [0u8; 1];
    /// let allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    /// let stats = allocator.stats();
    /// assert_eq!(stats.frames(), 8);
    /// ```
    #[must_use]
    pub fn stats(&self) -> Stats {
        Stats {
            frames: self.total,
            used_frames: self.used,
        }
    }

    /// Mark every frame **wholly inside** `[start, start+size_bytes)` as free.
    ///
    /// The start rounds **up** and the end **down**, the opposite of
    /// [`mark_used`](Self::mark_used): a frame only partly inside the region also holds bytes the
    /// caller never said were RAM, so it stays used. A region that holds no whole frame frees
    /// nothing. Under-freeing wastes at most 4 KiB at each end of a region. Frames outside what
    /// the allocator manages are ignored. Usable memory rounds in and reserved memory rounds out,
    /// so a mistake at the edge of a region wastes a frame and never hands out a held one.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator};
    ///
    /// let mut bitmap = [0u8; 1];
    /// let mut allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    /// allocator.mark_free(PhysicalMemoryAddress::new(0), 8 * FRAME_BYTES);
    /// assert_eq!(allocator.stats().free_frames(), 8);
    /// ```
    pub fn mark_free(&mut self, start: PhysicalMemoryAddress, size_bytes: u64) {
        for i in self.whole_frames_in(start, size_bytes) {
            if self.is_index_used(i) {
                self.set(i, false);
                self.used -= 1;
            }
        }
        self.hint = 0;
    }

    /// Mark every frame **touched by** `[start, start+size_bytes)` as used.
    ///
    /// The start rounds **down** and the end **up**, the opposite of
    /// [`mark_free`](Self::mark_free): a region ending mid-frame (a kernel image ending at
    /// `0x4009_7010`) still owns that frame, and rounding down would hand out the tail of the
    /// kernel. Over-reserving wastes at most 4 KiB at each end of a region. Frames outside what the
    /// allocator manages are ignored. Usable memory rounds in and reserved memory rounds out,
    /// so a mistake at the edge of a region wastes a frame and never hands out a held one.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator};
    ///
    /// let mut bitmap = [0u8; 1];
    /// let mut allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    /// allocator.mark_free(PhysicalMemoryAddress::new(0), 8 * FRAME_BYTES);
    /// allocator.mark_used(PhysicalMemoryAddress::new(0), 1);
    /// assert_eq!(allocator.stats().used_frames(), 1);
    /// ```
    pub fn mark_used(&mut self, start: PhysicalMemoryAddress, size_bytes: u64) {
        for i in self.page_frame_range(start, size_bytes) {
            if !self.is_index_used(i) {
                self.set(i, true);
                self.used += 1;
            }
        }
    }

    /// Allocate one frame.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator};
    /// # fn main() { assert!(run().is_some()) }
    /// # fn run() -> Option<()> {
    /// let mut bitmap = [0u8; 1];
    /// let mut allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    /// allocator.mark_free(PhysicalMemoryAddress::new(0), 8 * FRAME_BYTES);
    /// let frame = allocator.allocate()?;
    /// assert_eq!(frame.physical_address(), PhysicalMemoryAddress::new(0));
    /// assert_eq!(allocator.stats().used_frames(), 1);
    /// # Some(())
    /// # }
    /// ```
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    #[must_use = "a dropped frame stays marked used and is leaked"]
    pub fn allocate(&mut self) -> Option<PageFrame> {
        let i = (self.hint..self.total)
            .chain(0..self.hint)
            .find(|&i| !self.is_index_used(i))?;

        self.set(i, true);
        self.used += 1;
        self.hint = i + 1;
        Some(self.frame_at(i))
    }

    /// Allocate `count` **physically contiguous** frames, and return the first.
    ///
    /// This is the reason we are a bitmap and not a free list. A device doing DMA reads
    /// physical addresses directly, with no MMU in the way to paper over a scattered
    /// buffer, so a virtio ring needs its frames genuinely adjacent.
    ///
    /// The scan is O(total) and dumb. It is called rarely and never in a hot path. The scan hint
    /// that [`allocate`](Self::allocate) advances stays where it was: the hint is only a place to start
    /// looking, and the next `allocate` skips over the run's now-used frames and still answers a free
    /// frame.
    ///
    /// The run has no alignment beyond one frame; [`allocate_contiguous_aligned`](Self::allocate_contiguous_aligned)
    /// is the call for hardware that needs more.
    ///
    /// # Errors
    /// Returns [`AllocateError::ZeroFrames`] when `count` is zero,
    /// [`AllocateError::RequestTooLarge`] when `count` is greater than the frames the allocator
    /// manages, and [`AllocateError::OutOfMemory`] when no free run of `count` frames exists.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator};
    ///
    /// fn main() -> Result<(), Box<dyn core::error::Error>> {
    ///     let mut bitmap = [0u8; 1];
    ///     let mut allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    ///     allocator.mark_free(PhysicalMemoryAddress::new(0), 8 * FRAME_BYTES);
    ///     let run = allocator.allocate_contiguous(4)?;
    ///     assert_eq!(run.physical_address(), PhysicalMemoryAddress::new(0));
    ///     Ok(())
    /// }
    /// ```
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    #[must_use = "a dropped run stays marked used and is leaked"]
    pub fn allocate_contiguous(&mut self, count: usize) -> Result<PageFrame, AllocateError> {
        if count == 0 {
            return Err(AllocateError::ZeroFrames);
        }
        if count > self.total {
            return Err(AllocateError::RequestTooLarge);
        }

        let mut run_start = 0;
        let mut run = 0;

        for i in 0..self.total {
            if self.is_index_used(i) {
                run = 0;
                run_start = i + 1;
                continue;
            }

            run += 1;
            if run == count {
                for j in run_start..run_start + count {
                    self.set(j, true);
                }
                self.used += count;
                return Ok(self.frame_at(run_start));
            }
        }

        Err(AllocateError::OutOfMemory)
    }

    /// Allocate `count` **physically contiguous** frames whose first frame's physical address is a
    /// multiple of `align_frames` frames, and return the first.
    ///
    /// For hardware whose table base register drops the low address bits: a Generic Interrupt
    /// Controller version 3 (`GICv3`) redistributor's `GICR_PENDBASER` keeps bits 51:16, so its pending table starts on a 64 KiB
    /// boundary, sixteen frames. The alignment is of the physical address, not of the frame's
    /// index, since the allocator's own base need not be aligned. The scan is O(total), as
    /// [`allocate_contiguous`](Self::allocate_contiguous)'s is, and leaves the hint where it was for
    /// the same reason.
    ///
    /// The Kani proof covers an eight-frame allocator at the fixed base `0x4000_1000`, for every
    /// bitmap, every count and alignments of 1, 2, 4 and 8 frames; the sixteen-frame `GICv3`
    /// pending table above is outside it.
    ///
    /// # Errors
    /// Returns [`AllocateError::ZeroFrames`] when `count` is zero,
    /// [`AllocateError::RequestTooLarge`] when `count` is greater than the frames the allocator
    /// manages, [`AllocateError::AlignmentNotPowerOfTwo`] when `align_frames` is not a power of two,
    /// [`AllocateError::AlignmentOverflow`] when the alignment in bytes overflows, and
    /// [`AllocateError::OutOfMemory`] when no free run of `count` frames starts on the alignment
    /// (`OutOfMemory` also covers a span with no run that starts on the alignment).
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator};
    ///
    /// fn main() -> Result<(), Box<dyn core::error::Error>> {
    ///     let mut bitmap = [0u8; 1];
    ///     let mut allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    ///     allocator.mark_free(PhysicalMemoryAddress::new(0), 8 * FRAME_BYTES);
    ///     let run = allocator.allocate_contiguous_aligned(2, 2)?;
    ///     assert_eq!(run.physical_address(), PhysicalMemoryAddress::new(0));
    ///     Ok(())
    /// }
    /// ```
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    #[must_use = "a dropped run stays marked used and is leaked"]
    pub fn allocate_contiguous_aligned(
        &mut self,
        count: usize,
        align_frames: usize,
    ) -> Result<PageFrame, AllocateError> {
        if count == 0 {
            return Err(AllocateError::ZeroFrames);
        }
        if count > self.total {
            return Err(AllocateError::RequestTooLarge);
        }
        if !align_frames.is_power_of_two() {
            return Err(AllocateError::AlignmentNotPowerOfTwo);
        }
        let align_bytes = (align_frames as u64)
            .checked_mul(FRAME_BYTES)
            .ok_or(AllocateError::AlignmentOverflow)?;

        let mut run_start = 0;
        let mut run = 0;

        for i in 0..self.total {
            if self.is_index_used(i) {
                run = 0;
                continue;
            }
            if run == 0 {
                let physical_address = self.frame_at(i).physical_address();
                if !physical_address.get().is_multiple_of(align_bytes) {
                    continue;
                }
                run_start = i;
            }

            run += 1;
            if run == count {
                for j in run_start..run_start + count {
                    self.set(j, true);
                }
                self.used += count;
                return Ok(self.frame_at(run_start));
            }
        }

        Err(AllocateError::OutOfMemory)
    }

    /// **The longest run of free frames, in frames.** The number
    /// [`allocate_contiguous`](Self::allocate_contiguous) can still satisfy, which is not the same
    /// question as [`Stats::free_frames`] and is the one that actually fails a boot: a boot can hold
    /// 137 frames free and no run of 128, and the failure then surfaces far from its cause, as a
    /// program that cannot be loaded.
    ///
    /// Same O(total) scan as `allocate_contiguous` and for the same reason: it is an instrument, called
    /// between tests, never in a hot path.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator};
    ///
    /// let mut bitmap = [0u8; 1];
    /// let mut allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    /// allocator.mark_free(PhysicalMemoryAddress::new(0), 8 * FRAME_BYTES);
    /// assert_eq!(allocator.largest_free_run(), 8);
    /// ```
    #[must_use]
    pub fn largest_free_run(&self) -> usize {
        let mut best = 0;
        let mut run = 0;
        for i in 0..self.total {
            if self.is_index_used(i) {
                run = 0;
            } else {
                run += 1;
                if run > best {
                    best = run;
                }
            }
        }
        best
    }

    /// Return a frame to the pool.
    ///
    /// The allocator owns every frame inside its span. A caller owns a frame only once an
    /// allocation ([`allocate`](Self::allocate), [`allocate_contiguous`](Self::allocate_contiguous) or
    /// [`allocate_contiguous_aligned`](Self::allocate_contiguous_aligned)) has returned it, and must
    /// free only frames an allocation returned, once each. The bitmap records one bit per frame,
    /// used or free, and not how a frame became used, so `free` cannot tell an allocated frame
    /// from one [`mark_used`](Self::mark_used) reserved or [`new`](Self::new) left used; freeing
    /// either marks it free.
    ///
    /// The frames of a contiguous run may be freed one at a time with `free`, each once, instead of
    /// together with [`free_contiguous`](Self::free_contiguous).
    ///
    /// # Panics
    /// On a frame outside the allocator's span, which the allocator does not own, and on a frame
    /// that is already free (a double free). Both are kernel bugs, and a kernel that keeps
    /// running after one is a kernel that corrupts memory somewhere far away and blames innocent
    /// code. Fail loudly and immediately.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator};
    /// # fn main() { assert!(run().is_some()) }
    /// # fn run() -> Option<()> {
    /// let mut bitmap = [0u8; 1];
    /// let mut allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    /// allocator.mark_free(PhysicalMemoryAddress::new(0), 8 * FRAME_BYTES);
    /// let frame = allocator.allocate()?;
    /// allocator.free(frame);
    /// assert_eq!(allocator.stats().free_frames(), 8);
    /// # Some(())
    /// # }
    /// ```
    pub fn free(&mut self, frame: PageFrame) {
        let i = self.index_of(frame).expect("freeing a frame we do not own");
        assert!(
            self.is_index_used(i),
            "double free of frame {:#x}",
            frame.physical_address().get()
        );

        self.set(i, false);
        self.used -= 1;
        self.hint = self.hint.min(i);
    }

    /// Return `count` frames from `first`, a run that [`allocate_contiguous`](Self::allocate_contiguous)
    /// or [`allocate_contiguous_aligned`](Self::allocate_contiguous_aligned) of the same `count`
    /// returned. A `count` of zero frees nothing.
    ///
    /// Every frame of the run is checked before any is freed, so a bad call panics with the
    /// bitmap unchanged.
    ///
    /// A caller owns a run only once an allocation has returned it and must free only runs an
    /// allocation returned, with the same `count`. Like [`free`](Self::free), `free_contiguous`
    /// checks only that the run lies inside the allocator's span and that every frame of it is
    /// marked used. The bitmap records one bit per frame, used or free, and not how a frame
    /// became used, so it cannot tell a run an allocation returned from frames
    /// [`mark_used`](Self::mark_used) reserved or [`new`](Self::new) left used; freeing such a
    /// run marks it free.
    ///
    /// # Panics
    /// When `first` is outside the allocator's span (a frame the allocator does not own), when
    /// the run reaches past the frames the allocator owns, and when any frame of it is already
    /// free. All are the same kernel bugs [`free`](Self::free) refuses.
    ///
    /// The partner of `allocate_contiguous`, as `free` is of `allocate`.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator};
    ///
    /// fn main() -> Result<(), Box<dyn core::error::Error>> {
    ///     let mut bitmap = [0u8; 1];
    ///     let mut allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    ///     allocator.mark_free(PhysicalMemoryAddress::new(0), 8 * FRAME_BYTES);
    ///     let run = allocator.allocate_contiguous(4)?;
    ///     allocator.free_contiguous(run, 4);
    ///     assert_eq!(allocator.stats().free_frames(), 8);
    ///     Ok(())
    /// }
    /// ```
    ///
    /// Name: ratified 2026-12-27 (UTC). This name is settled.
    pub fn free_contiguous(&mut self, first: PageFrame, count: usize) {
        if count == 0 {
            return;
        }
        let start = self.index_of(first).expect("freeing a run we do not own");
        let end = start
            .checked_add(count)
            .filter(|&end| end <= self.total)
            .expect("freeing a run that reaches past the frames we own");
        if let Some(i) = (start..end).find(|&i| !self.is_index_used(i)) {
            panic!(
                "double free of frame {:#x} in a run",
                self.frame_at(i).physical_address().get()
            );
        }

        for i in start..end {
            self.set(i, false);
        }
        self.used -= count;
        self.hint = self.hint.min(start);
    }

    /// Is this frame marked used? `None` for a frame outside the allocator's span. A used frame is
    /// one an allocation returned, one [`mark_used`](Self::mark_used) reserved or one
    /// [`new`](Self::new) left used. Test-support, and useful in assertions.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_address_kinds::PhysicalMemoryAddress;
    /// use page_frames::{FRAME_BYTES, PageFrameAllocator, PageFrame};
    /// # fn main() { assert!(run().is_some()) }
    /// # fn run() -> Option<()> {
    /// let mut bitmap = [0u8; 1];
    /// let allocator = PageFrameAllocator::new(PhysicalMemoryAddress::new(0), 8, &mut bitmap);
    /// let inside = PageFrame::from_physical_address(PhysicalMemoryAddress::new(0));
    /// assert!(allocator.is_used(inside)?);
    /// let outside = PageFrame::from_physical_address(PhysicalMemoryAddress::new(8 * FRAME_BYTES));
    /// assert_eq!(allocator.is_used(outside), None);
    /// # Some(())
    /// # }
    /// ```
    #[must_use]
    pub fn is_used(&self, frame: PageFrame) -> Option<bool> {
        Some(self.is_index_used(self.index_of(frame)?))
    }

    /// The frame at bitmap index `i`.
    fn frame_at(&self, i: usize) -> PageFrame {
        PageFrame(PhysicalMemoryAddress::new(
            self.base.get() + i as u64 * FRAME_BYTES,
        ))
    }

    fn index_of(&self, frame: PageFrame) -> Option<usize> {
        let physical_address = frame.physical_address().get();
        let base = self.base.get();
        if physical_address < base {
            return None;
        }
        let i = ((physical_address - base) / FRAME_BYTES) as usize;
        (i < self.total).then_some(i)
    }

    /// Every frame index wholly inside `[start, start+bytes)`, clamped to what we manage.
    ///
    /// Start rounds **up**, end rounds **down**, and a range holding no whole frame is empty. See
    /// [`mark_free`](Self::mark_free). `base` is frame-aligned, so rounding an offset from it
    /// rounds the address.
    fn whole_frames_in(&self, start: PhysicalMemoryAddress, bytes: u64) -> core::ops::Range<usize> {
        let base = u128::from(self.base.get());
        let start = start.get();
        let end = u128::from(start) + u128::from(bytes);
        if end <= base {
            return 0..0;
        }

        let first = u128::from(start).max(base) - base;
        let last = end - base;

        let lo = first.div_ceil(u128::from(FRAME_BYTES));
        let hi = (last / u128::from(FRAME_BYTES)).min(self.total as u128);

        if lo >= hi {
            0..0
        } else {
            lo as usize..hi as usize
        }
    }

    /// Every frame index touched by `[start, start+bytes)`, clamped to what we manage.
    ///
    /// Start rounds **down**, end rounds **up**. See [`mark_used`](Self::mark_used).
    fn page_frame_range(
        &self,
        start: PhysicalMemoryAddress,
        bytes: u64,
    ) -> core::ops::Range<usize> {
        let base = u128::from(self.base.get());
        let start = start.get();
        let end = u128::from(start) + u128::from(bytes);
        if bytes == 0 || end <= base {
            return 0..0;
        }

        let first = u128::from(start).max(base) - base;
        let last = end - base;

        let lo = (first / u128::from(FRAME_BYTES)) as usize;
        let hi = last
            .div_ceil(u128::from(FRAME_BYTES))
            .min(self.total as u128) as usize;

        if lo >= hi { 0..0 } else { lo..hi }
    }

    fn is_index_used(&self, i: usize) -> bool {
        self.bitmap[i / 8] & (1 << (i % 8)) != 0
    }

    fn set(&mut self, i: usize, used: bool) {
        let byte = &mut self.bitmap[i / 8];
        let mask = 1 << (i % 8);
        if used {
            *byte |= mask;
        } else {
            *byte &= !mask;
        }
    }
}

/// Machine-checked proofs of the frame allocator (a bounded model checker proves each property for every input within its bounds).
///
/// The allocator is the bottom of the memory hierarchy, so its correctness is the floor everything
/// above it stands on. The flagship property is the one address-space isolation ultimately rests on:
/// **`allocate` never hands the same physical frame out twice.** Because these harnesses live inside the
/// crate, they build a small allocator over a *symbolic* bitmap directly, rather than through `new`
/// (which fills the bitmap all-used).
#[cfg(kani)]
mod verification {
    use super::*;

    /// Falsification: replayable `falsifications/verification.containing_rounds_down_within_a_frame.patch`
    /// **`containing` rounds down to an aligned frame that holds the address.** For every address,
    /// the frame it names is aligned, sits at or below the address, and the address is within the
    /// 4 KiB it covers.
    #[kani::proof]
    fn containing_rounds_down_within_a_frame() {
        let physical_address: u64 = kani::any();
        let f = PageFrame::containing(PhysicalMemoryAddress::new(physical_address));
        assert!(f.physical_address().get().is_multiple_of(FRAME_BYTES));
        assert!(f.physical_address().get() <= physical_address);
        assert!(physical_address - f.physical_address().get() < FRAME_BYTES);
    }

    /// Falsification: replayable `falsifications/verification.bitmap_bytes_covers_every_frame.patch`
    /// **The bitmap is always big enough.** `bitmap_size_bytes(n)` gives enough bytes to hold one bit per
    /// frame, for every frame count. An undersized bitmap would index out of bounds in `get`/`set`.
    #[kani::proof]
    fn bitmap_bytes_covers_every_frame() {
        let frames: usize = kani::any();
        kani::assume(frames <= 1 << 40); // a real RAM frame count; keeps the `* 8` below in range
        assert!(PageFrameAllocator::bitmap_size_bytes(frames) * 8 >= frames);
    }

    /// Falsification: replayable `falsifications/verification.index_of_inverts_frame_addressing.patch`
    /// **`PageFrame` address and bitmap index are inverses.** A frame at `base + i * FRAME_BYTES`, for any
    /// in-range `i`, maps back to index `i`. This is what makes the allocator's naming unambiguous:
    /// no two indices share an address and no address is misfiled.
    #[kani::proof]
    fn index_of_inverts_frame_addressing() {
        let base: u64 = kani::any();
        let total: usize = kani::any();
        kani::assume(base.is_multiple_of(FRAME_BYTES));
        kani::assume(total <= 1 << 20);
        kani::assume(base.checked_add(total as u64 * FRAME_BYTES).is_some());
        let i: usize = kani::any();
        kani::assume(i < total);

        let mut bitmap = [0u8; 1]; // index_of reads only base and total, never the bitmap
        let allocator = PageFrameAllocator {
            bitmap: &mut bitmap,
            base: PhysicalMemoryAddress::new(base),
            total,
            used: 0,
            hint: 0,
        };
        let frame = PageFrame(PhysicalMemoryAddress::new(base + i as u64 * FRAME_BYTES));
        assert_eq!(allocator.index_of(frame), Some(i));
    }

    /// Falsification: replayable `falsifications/verification.two_allocations_are_distinct.patch`
    /// **Two allocations are never the same frame.** Over any bitmap state, if two back-to-back
    /// `allocate` calls both succeed they return distinct physical frames. This is the property the whole
    /// isolation story rests on: the allocator cannot hand one physical page to two owners.
    #[kani::proof]
    #[kani::unwind(9)]
    fn two_allocations_are_distinct() {
        let mut bitmap: [u8; 1] = kani::any(); // eight frames, arbitrary used/free pattern
        let mut allocator = PageFrameAllocator {
            bitmap: &mut bitmap,
            base: PhysicalMemoryAddress::new(0),
            total: 8,
            used: 0,
            hint: 0,
        };
        let a = allocator.allocate();
        let b = allocator.allocate();
        if let (Some(first), Some(other)) = (a, b) {
            assert_ne!(first.physical_address(), other.physical_address());
        }
    }

    /// Falsification: replayable `falsifications/verification.mark_free_frees_only_whole_frames_inside_the_range.patch`
    /// **`mark_free` frees only frames wholly inside the range.** From an all-used bitmap, over any
    /// aligned base and any `start` and `bytes`, every frame `mark_free` leaves free lies entirely
    /// within `[start, start + bytes)`. A frame only partly inside a usable region also holds bytes
    /// nobody said were RAM, and handing it out would put a page table or a heap block over them.
    /// The end is compared in `u128`, so a range that wraps the address space is held to its true
    /// end and not a saturated one.
    #[kani::proof]
    #[kani::unwind(9)]
    fn mark_free_frees_only_whole_frames_inside_the_range() {
        let base: u64 = kani::any();
        kani::assume(base.is_multiple_of(FRAME_BYTES));
        kani::assume(base.checked_add(8 * FRAME_BYTES).is_some());
        let start: u64 = kani::any();
        let bytes: u64 = kani::any();

        let mut bitmap = [0xffu8; 1]; // eight frames, all used, as `new` leaves them
        let mut allocator = PageFrameAllocator {
            bitmap: &mut bitmap,
            base: PhysicalMemoryAddress::new(base),
            total: 8,
            used: 8,
            hint: 0,
        };
        allocator.mark_free(PhysicalMemoryAddress::new(start), bytes);

        let i: usize = kani::any();
        kani::assume(i < 8);
        if !allocator.is_index_used(i) {
            let frame_start = u128::from(base) + i as u128 * u128::from(FRAME_BYTES);
            let frame_end = frame_start + u128::from(FRAME_BYTES);
            assert!(frame_start >= u128::from(start));
            assert!(frame_end <= u128::from(start) + u128::from(bytes));
        }
    }

    /// Falsification: replayable `falsifications/verification.an_allocated_frame_is_aligned_and_in_range.patch`
    /// **An allocated frame is aligned and in range.** Whatever the bitmap holds, a frame `allocate`
    /// returns is frame-aligned and lies within `[base, base + total * FRAME_BYTES)`.
    #[kani::proof]
    #[kani::unwind(9)]
    fn an_allocated_frame_is_aligned_and_in_range() {
        let mut bitmap: [u8; 1] = kani::any();
        let base = 0x4000_0000u64; // an arbitrary aligned base
        let mut allocator = PageFrameAllocator {
            bitmap: &mut bitmap,
            base: PhysicalMemoryAddress::new(base),
            total: 8,
            used: 0,
            hint: 0,
        };
        if let Some(f) = allocator.allocate() {
            assert!(f.physical_address().get().is_multiple_of(FRAME_BYTES));
            assert!(f.physical_address().get() >= base);
            assert!(f.physical_address().get() < base + 8 * FRAME_BYTES);
        }
    }

    /// Falsification: replayable `falsifications/verification.mark_used_claims_exactly_the_frames_the_range_touches.patch`
    /// **`mark_used` claims exactly the frames the range touches.** From an all-free bitmap, over
    /// any aligned base and any `start` and `bytes`, a frame is used afterwards when and only when
    /// it overlaps `[start, start + bytes)`: a region that ends mid-frame still owns that frame, and
    /// no frame it does not touch is claimed. The end is compared in `u128`, so a range that wraps
    /// the address space is held to its true end.
    #[kani::proof]
    #[kani::unwind(9)]
    fn mark_used_claims_exactly_the_frames_the_range_touches() {
        let base: u64 = kani::any();
        kani::assume(base.is_multiple_of(FRAME_BYTES));
        kani::assume(base.checked_add(8 * FRAME_BYTES).is_some());
        let start: u64 = kani::any();
        let bytes: u64 = kani::any();

        let mut bitmap = [0u8; 1]; // eight frames, all free
        let mut allocator = PageFrameAllocator {
            bitmap: &mut bitmap,
            base: PhysicalMemoryAddress::new(base),
            total: 8,
            used: 0,
            hint: 0,
        };
        allocator.mark_used(PhysicalMemoryAddress::new(start), bytes);

        let i: usize = kani::any();
        kani::assume(i < 8);
        let frame_start = u128::from(base) + i as u128 * u128::from(FRAME_BYTES);
        let frame_end = frame_start + u128::from(FRAME_BYTES);
        let end = u128::from(start) + u128::from(bytes);
        let touched = bytes > 0 && frame_start < end && frame_end > u128::from(start);
        assert_eq!(allocator.is_index_used(i), touched);
    }

    /// Falsification: replayable `falsifications/verification.the_top_frame_is_freed_and_claimed.patch`
    /// **The top frame of the 64-bit address space is freed and claimed.** Over the last two
    /// frames, `mark_free` of the whole span frees both, and `mark_used` of the last frame claims
    /// it. The range ends are compared in `u128`, so a span ending at `2^64` keeps its last frame.
    #[kani::proof]
    #[kani::unwind(9)]
    fn the_top_frame_is_freed_and_claimed() {
        let base = 0xFFFF_FFFF_FFFF_E000u64;
        let top = PhysicalMemoryAddress::new(0xFFFF_FFFF_FFFF_F000);
        let mut bitmap = [0xffu8; 1]; // two frames, all used
        let mut allocator = PageFrameAllocator {
            bitmap: &mut bitmap,
            base: PhysicalMemoryAddress::new(base),
            total: 2,
            used: 2,
            hint: 0,
        };
        allocator.mark_free(PhysicalMemoryAddress::new(base), 2 * FRAME_BYTES);
        assert!(!allocator.is_index_used(0));
        assert!(!allocator.is_index_used(1));
        allocator.mark_used(top, FRAME_BYTES);
        assert!(!allocator.is_index_used(0));
        assert!(allocator.is_index_used(1));
        assert_eq!(allocator.used, 1);
    }

    /// Falsification: replayable `falsifications/verification.the_used_count_is_the_number_of_set_bits.patch`
    /// **The `used` counter is the number of set bits, after any one operation.** From any bitmap
    /// whose counter agrees, `mark_free`, `mark_used`, `allocate`, `allocate_contiguous` or `free` of a
    /// used frame leaves the counter equal to the popcount, which is what `Stats::free_frames` reports.
    #[kani::proof]
    #[kani::unwind(9)]
    fn the_used_count_is_the_number_of_set_bits() {
        let mut bitmap: [u8; 1] = kani::any();
        let used = bitmap[0].count_ones() as usize;
        let mut allocator = PageFrameAllocator {
            bitmap: &mut bitmap,
            base: PhysicalMemoryAddress::new(0),
            total: 8,
            used,
            hint: kani::any(),
        };
        kani::assume(allocator.hint <= 8);
        match kani::any::<u8>() % 5 {
            0 => allocator.mark_free(PhysicalMemoryAddress::new(kani::any()), kani::any()),
            1 => allocator.mark_used(PhysicalMemoryAddress::new(kani::any()), kani::any()),
            2 => {
                let _ = allocator.allocate();
            }
            3 => {
                let _ = allocator.allocate_contiguous(kani::any());
            }
            _ => {
                let i: usize = kani::any();
                kani::assume(i < 8 && allocator.is_index_used(i));
                allocator.free(PageFrame(PhysicalMemoryAddress::new(
                    i as u64 * FRAME_BYTES,
                )));
            }
        }
        let set_bits: usize = allocator.bitmap[0].count_ones() as usize;
        assert_eq!(allocator.used, set_bits);
    }

    /// Falsification: replayable `falsifications/verification.a_contiguous_run_was_free_and_is_now_used.patch`
    /// **A successful `allocate_contiguous` returns a run that was all free and is now all used.**
    /// For every bitmap and every count, the `count` frames from the one returned were each free
    /// before the call and are each used after it.
    #[kani::proof]
    #[kani::unwind(9)]
    fn a_contiguous_run_was_free_and_is_now_used() {
        let mut bitmap: [u8; 1] = kani::any();
        let before = bitmap[0];
        let mut allocator = PageFrameAllocator {
            bitmap: &mut bitmap,
            base: PhysicalMemoryAddress::new(0),
            total: 8,
            used: 0,
            hint: 0,
        };
        let count: usize = kani::any();
        if let Ok(first) = allocator.allocate_contiguous(count) {
            let first = (first.physical_address().get() / FRAME_BYTES) as usize;
            assert!(count >= 1 && first + count <= 8);
            for j in first..first + count {
                assert!(before & (1 << j) == 0, "a frame of the run was not free");
                assert!(
                    allocator.is_index_used(j),
                    "a frame of the run was left free"
                );
            }
        }
    }

    /// Falsification: replayable `falsifications/verification.an_aligned_run_is_aligned_was_free_and_is_now_used.patch`
    /// **A successful `allocate_contiguous_aligned` returns an aligned run that was all free and is
    /// now all used.** For every eight-frame bitmap, every count and alignments of 1, 2, 4 and 8
    /// frames (`kani::assume(shift <= 3)`), over the fixed base `0x4000_1000`, one frame past an
    /// aligned boundary (so a frame's index and its address disagree), the first frame's physical
    /// address is a multiple of the alignment and each of the `count` frames was free before the
    /// call and is used after it. A sixteen-frame alignment, such as the `GICv3` pending table's,
    /// is outside this proof.
    #[kani::proof]
    #[kani::unwind(10)]
    fn an_aligned_run_is_aligned_was_free_and_is_now_used() {
        let mut bitmap: [u8; 1] = kani::any();
        let before = bitmap[0];
        let base = 0x4000_0000u64 + FRAME_BYTES;
        let mut allocator = PageFrameAllocator {
            bitmap: &mut bitmap,
            base: PhysicalMemoryAddress::new(base),
            total: 8,
            used: 0,
            hint: 0,
        };
        let count: usize = kani::any();
        let shift: u32 = kani::any();
        kani::assume(shift <= 3);
        let align_frames = 1usize << shift;
        if let Ok(first) = allocator.allocate_contiguous_aligned(count, align_frames) {
            assert!(
                first
                    .physical_address()
                    .get()
                    .is_multiple_of(align_frames as u64 * FRAME_BYTES)
            );
            let first = ((first.physical_address().get() - base) / FRAME_BYTES) as usize;
            assert!(count >= 1 && first + count <= 8);
            for j in first..first + count {
                assert!(before & (1 << j) == 0, "a frame of the run was not free");
                assert!(
                    allocator.is_index_used(j),
                    "a frame of the run was left free"
                );
            }
        }
    }
}
