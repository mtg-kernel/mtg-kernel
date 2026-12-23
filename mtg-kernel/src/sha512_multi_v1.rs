//! Multi-buffer SHA-512 for the tensorizer's digest features.
//!
//! The V2 tensorizer derives each 96-float digest tail from six SHA-512
//! digests of `namespace || counter_le32 || canonical_json`, counters 0 to 5.
//! Those messages share a length, so four of them can be compressed in
//! lockstep in the 64-bit lanes of one AVX2 compression. This module computes
//! exactly FIPS 180-4 SHA-512; the scalar path is the `sha2` crate the
//! tensorizer used before (its `compress512` for resumed or checkpointed
//! jobs), and differential tests pin the AVX2 path to it.
//!
//! Measured on the six-counter state shape (i7-13700K): four AVX2 lanes plus
//! two `sha2` jobs are about 1.4x faster than six `sha2` jobs, at one thread
//! and at 24. Interleaving two scalar lanes into the AVX2 round loop was
//! slower (1.2x) and was removed.
//!
//! A job may resume from a chaining state taken after its first
//! `start_block` blocks, and the caller may ask for the chaining state at
//! every `every`-th data-only block (a block holding no padding). SHA-512 is
//! Merkle-Damgard, so the state after block `k` depends only on the first
//! `k + 1` blocks: a resume is exact whenever those blocks are byte-identical,
//! which the caller must establish by comparing bytes.
//!
//! Scheduling: longest job first, and a lane takes the next job as soon as its
//! own ends. Once the queue is empty, a lane with no job left is masked (its
//! state kept by a blend) while at least three jobs still run; the last one or
//! two jobs finish through `sha2::compress512` from their chaining states.
//!
//! Shared-schedule groups: the six state messages of one decision differ only
//! in the four counter bytes, and they resume from one checkpoint at one block
//! index. Every other block (padding included, since the lengths match) is the
//! same 128 bytes in all six, and the message schedule (byte swap, W
//! expansion, `K + W`) depends only on the block. [`sha512_jobs_grouped_v1`]
//! computes it once per block (four consecutive blocks per AVX2 schedule
//! pass) and runs only the 80 rounds per stream: four streams in the AVX2
//! lanes and the last two in scalar registers inside the same round loop, so
//! their integer work issues beside the vector work. Blocks holding a counter
//! byte go through `sha2::compress512` per stream.
//!
//! Measured on six counters over a 30,000-byte body (i7-13700K P-core,
//! `shared_schedule_throughput_probe_v1`), in ns per block per stream: `sha2`
//! 139, the multi-buffer path 95.5, shared schedule 62.3 with the scalar
//! streams fused into the vector loop (1.53x), 71.6 with them in a half-empty
//! AVX2 group (1.33x), 73.4 in a separate scalar loop (1.30x). With both
//! hyperthreads of a core busy the fused tail is still 1.44x to 1.50x.
//!
//! AVX-512: with AVX-512F and AVX-512BW a shared-schedule group runs every
//! stream (up to eight) in the 64-bit lanes of one 512-bit round loop. No
//! stream is left to scalar registers, one schedule pass covers eight
//! consecutive blocks, and each rotate and each three-input function (Ch,
//! Maj, the XOR of three rotates) is one instruction. It hashes the same
//! blocks in the same order, so digests and checkpoints do not change.
//! Measured with the same probe on a Sapphire Rapids Xeon (one thread of a
//! shared cloud host), in ns per block per stream: `sha2` 222, the
//! multi-buffer path 156, the fused tail 104, AVX-512 45.5 (2.3x the fused
//! tail). `MTG_KERNEL_SHA512_NO_AVX512` (any value) keeps the AVX2 path, for
//! a comparison run or for a CPU that lowers its clock under 512-bit work.
//!
//! ARM: on AArch64 with the SHA-512 instructions every job runs in a group of
//! one to eight streams (named groups, runs of neighbours that pass
//! `shares_body_v1` such as each action's six messages, and single jobs). A
//! shared block gets one `SHA512SU0`/`SHA512SU1` schedule, and one loop runs
//! the rounds of every stream: most with `SHA512H`/`SHA512H2`, up to two in
//! scalar registers, whose integer work issues beside the one unit that runs
//! the SHA-512 instructions (four plus two for six streams). A block holding
//! counter bytes runs every stream with the SHA-512 instructions and expands
//! each stream's schedule inside its round loop. Vector streams with
//! `EOR3`/`XAR`, alone or mixed in, and a schedule of two blocks in vector
//! lanes measured slower. Measured on one core of an Apple M3 Ultra, six
//! counters, in ns per block per stream for 2, 8 and 160 blocks
//! (`grouped_block_count_throughput_probe_v1`): `sha2` 174.0, 175.5, 173.9,
//! with its `asm` feature 70.3, 76.4, 77.3; this path 52.4, 39.8, 35.5.
//! `MTG_KERNEL_SHA512_FORCE_SCALAR` (any value) keeps `sha2`.

use sha2::{Digest, Sha512};
use std::ops::Range;

/// Most jobs one shared-schedule group may hold (two AVX2 lane groups).
pub(crate) const SHARED_GROUP_MAX_V1: usize = 8;

/// One message `prefix || counter.to_le_bytes() || body`, optionally resumed
/// from `start_state` after its first `start_block` blocks.
#[derive(Clone, Copy)]
pub(crate) struct Sha512JobV1<'a> {
    pub(crate) prefix: &'a [u8],
    pub(crate) counter: u32,
    pub(crate) body: &'a [u8],
    pub(crate) start_block: usize,
    pub(crate) start_state: [u64; 8],
}

impl<'a> Sha512JobV1<'a> {
    pub(crate) fn new(prefix: &'a [u8], counter: u32, body: &'a [u8]) -> Self {
        Self {
            prefix,
            counter,
            body,
            start_block: 0,
            start_state: INITIAL_STATE_V1,
        }
    }

    /// Resumes after `start_block` blocks whose chaining state is `state`.
    /// Only data-only blocks may be skipped.
    pub(crate) fn resumed(mut self, start_block: usize, state: [u64; 8]) -> Self {
        assert!(start_block <= self.data_block_count());
        self.start_block = start_block;
        self.start_state = state;
        self
    }

    fn header_len(&self) -> usize {
        self.prefix.len() + 4
    }

    fn message_len(&self) -> usize {
        self.header_len() + self.body.len()
    }

    /// Padded block count: message, 0x80, zeros, 16-byte length.
    pub(crate) fn block_count(&self) -> usize {
        (self.message_len() + 1 + 16).div_ceil(128)
    }

    /// Leading blocks that hold only message bytes (no padding).
    pub(crate) fn data_block_count(&self) -> usize {
        self.message_len() / 128
    }

    fn remaining_blocks(&self) -> usize {
        self.block_count() - self.start_block
    }

    /// Writes padded block `index` into `out`.
    fn block(&self, index: usize, out: &mut [u8; 128]) {
        let start = index * 128;
        let header_len = self.header_len();
        let message_len = self.message_len();
        let blocks = self.block_count();
        // Fast path: the block lies entirely inside the body.
        if start >= header_len && start + 128 <= message_len {
            out.copy_from_slice(&self.body[start - header_len..start - header_len + 128]);
            return;
        }
        for (offset, byte) in out.iter_mut().enumerate() {
            let position = start + offset;
            *byte = if position < self.prefix.len() {
                self.prefix[position]
            } else if position < header_len {
                self.counter.to_le_bytes()[position - self.prefix.len()]
            } else if position < message_len {
                self.body[position - header_len]
            } else if position == message_len {
                0x80
            } else {
                0
            };
        }
        if index + 1 == blocks {
            let bits = (message_len as u128) * 8;
            out[112..128].copy_from_slice(&bits.to_be_bytes());
        }
    }
}

/// Chaining states a batch reports: for job `j`, `(blocks, state)` pairs
/// where `state` follows the first `blocks` blocks, for every multiple of
/// `every` above the job's start and at most its data-only block count.
pub(crate) struct Sha512CheckpointsV1 {
    pub(crate) every: usize,
    pub(crate) states: Vec<Vec<(usize, [u64; 8])>>,
}

impl Sha512CheckpointsV1 {
    fn prepare(&mut self, jobs: &[Sha512JobV1<'_>]) {
        assert!(self.every > 0);
        self.states.resize_with(jobs.len(), Vec::new);
        for (states, job) in self.states.iter_mut().zip(jobs) {
            // Exactly the multiples of every in (start_block, data_block_count].
            // Drop an outlier's allocation when the next job is much smaller,
            // including a full prefix hit that needs no new checkpoints.
            let blocks = job.data_block_count();
            let count = if blocks < self.every {
                0
            } else {
                blocks / self.every - job.start_block / self.every
            };
            if states.capacity() > 2 * count {
                *states = Vec::with_capacity(count);
            } else {
                states.clear();
                states.reserve_exact(count);
            }
        }
    }

    fn record(
        &mut self,
        job_index: usize,
        job: &Sha512JobV1<'_>,
        blocks_done: usize,
        state: [u64; 8],
    ) {
        if blocks_done > job.start_block
            && blocks_done.is_multiple_of(self.every)
            && blocks_done <= job.data_block_count()
        {
            self.states[job_index].push((blocks_done, state));
        }
    }
}

/// Reference digest through the `sha2` crate (the pre-existing path) for a
/// job that starts at block zero.
pub(crate) fn sha512_job_scalar_v1(job: &Sha512JobV1<'_>) -> [u8; 64] {
    assert_eq!(job.start_block, 0);
    let mut digest = Sha512::new();
    digest.update(job.prefix);
    digest.update(job.counter.to_le_bytes());
    digest.update(job.body);
    digest.finalize().into()
}

/// How a batch of jobs is scheduled. Every mode computes the same digests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sha512ModeV1 {
    /// The `sha2` crate one job at a time.
    #[cfg_attr(not(test), allow(dead_code))]
    Scalar,
    /// Groups of four jobs in the lanes of one AVX2 compression; groups of
    /// one or two go to the `sha2` crate. On AArch64 with the SHA-512
    /// instructions, the ARM path.
    Avx2,
}

/// Digests with an explicit mode (AVX2 modes fall back to scalar without
/// AVX2, or use the ARM path on AArch64 with the SHA-512 instructions).
pub(crate) fn sha512_jobs_with_mode_v1(
    mode: Sha512ModeV1,
    jobs: &[Sha512JobV1<'_>],
    out: &mut [[u8; 64]],
    mut checkpoints: Option<&mut Sha512CheckpointsV1>,
) {
    assert_eq!(jobs.len(), out.len());
    if let Some(checkpoints) = checkpoints.as_deref_mut() {
        checkpoints.prepare(jobs);
    }
    sha512_prepared_jobs_v1(mode, jobs, out, checkpoints);
}

/// The checkpoint lists, when requested, are empty and in job order.
fn sha512_prepared_jobs_v1(
    mode: Sha512ModeV1,
    jobs: &[Sha512JobV1<'_>],
    out: &mut [[u8; 64]],
    mut checkpoints: Option<&mut Sha512CheckpointsV1>,
) {
    debug_assert_eq!(jobs.len(), out.len());
    debug_assert!(checkpoints
        .as_ref()
        .is_none_or(|c| c.states.len() == jobs.len()));
    #[cfg(target_arch = "x86_64")]
    {
        if mode != Sha512ModeV1::Scalar && avx2_available_v1() {
            // SAFETY: AVX2 support was checked at runtime.
            unsafe { x86::sha512_jobs_avx2_v1(jobs, out, checkpoints) };
            return;
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if mode != Sha512ModeV1::Scalar && arm::available_v1() {
            // SAFETY: SHA-512 instruction support was checked at runtime.
            unsafe {
                arm::sha512_found_groups_v1(jobs, &vec![false; jobs.len()], out, checkpoints)
            };
            return;
        }
    }
    for (index, (job, digest)) in jobs.iter().zip(out.iter_mut()).enumerate() {
        *digest = scalar_job_v1(index, job, checkpoints.as_deref_mut());
    }
}

/// Digests every job into `out` (same order) with the fastest mode the CPU
/// supports. Each `groups` range names jobs that may share one message
/// schedule (see the module notes); ranges must not overlap. A group is taken
/// by the shared-schedule path only when its jobs have the same prefix bytes,
/// the same body slice (same address and length, hence the same bytes) and
/// the same `start_block`, and the CPU has AVX2 and BMI2; anything else, and
/// every job outside a group, goes through the multi-buffer path
/// ([`sha512_jobs_with_mode_v1`]). With AVX-512F and AVX-512BW as well, a
/// group's streams all run in one AVX-512 round loop. On AArch64 with the
/// SHA-512 instructions the ARM path takes such groups, and also groups
/// neighbouring jobs outside them that share a body. Digests and checkpoints
/// are the same either way.
pub(crate) fn sha512_jobs_grouped_v1(
    jobs: &[Sha512JobV1<'_>],
    groups: &[Range<usize>],
    out: &mut [[u8; 64]],
    checkpoints: Option<&mut Sha512CheckpointsV1>,
) {
    sha512_jobs_grouped_tail_v1(
        default_mode_v1(),
        SharedTailV1::Wide,
        jobs,
        groups,
        out,
        checkpoints,
    );
}

/// Where a shared-schedule group runs its streams: `Wide` puts them all in
/// AVX-512 lanes, and the others say where the streams left after the full
/// groups of four AVX2 lanes go. Every choice computes the same digests;
/// production uses `Wide`, which is `Fused` on a CPU without AVX-512, and the
/// others stay for the differential tests and the probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SharedTailV1 {
    /// One or two leftover streams in a separate scalar rounds-only loop
    /// (three in a masked AVX2 group).
    #[cfg_attr(not(test), allow(dead_code))]
    Scalar,
    /// Every leftover stream in a masked AVX2 group.
    #[cfg_attr(not(test), allow(dead_code))]
    Vector,
    /// One or two leftover streams in scalar registers inside the round loop
    /// of the last full AVX2 group (three in a masked AVX2 group).
    Fused,
    /// Every stream in a 64-bit lane of one AVX-512 round loop, with eight
    /// consecutive blocks per schedule pass. Without AVX-512F and AVX-512BW
    /// this is `Fused`.
    Wide,
}

fn sha512_jobs_grouped_tail_v1(
    mode: Sha512ModeV1,
    tail: SharedTailV1,
    jobs: &[Sha512JobV1<'_>],
    groups: &[Range<usize>],
    out: &mut [[u8; 64]],
    mut checkpoints: Option<&mut Sha512CheckpointsV1>,
) {
    assert_eq!(jobs.len(), out.len());
    #[cfg(target_arch = "x86_64")]
    {
        if mode != Sha512ModeV1::Scalar && shared_schedule_available_v1() {
            if let Some(checkpoints) = checkpoints.as_deref_mut() {
                checkpoints.prepare(jobs);
            }
            let mut grouped = vec![false; jobs.len()];
            for group in groups {
                if !take_shared_group_v1(jobs, group, &mut grouped) {
                    continue;
                }
                let members = &jobs[group.clone()];
                if tail == SharedTailV1::Wide && avx512_available_v1() {
                    // SAFETY: AVX-512F and AVX-512BW support was checked at
                    // runtime.
                    unsafe {
                        x86::sha512_shared_group_avx512_v1(
                            members,
                            group.start,
                            &mut out[group.clone()],
                            checkpoints.as_deref_mut(),
                        )
                    };
                    continue;
                }
                let tail = match tail {
                    SharedTailV1::Wide => SharedTailV1::Fused,
                    tail => tail,
                };
                // SAFETY: AVX2 and BMI2 support was checked at runtime.
                unsafe {
                    x86::sha512_shared_group_avx2_v1(
                        tail,
                        members,
                        group.start,
                        &mut out[group.clone()],
                        checkpoints.as_deref_mut(),
                    )
                };
            }
            let rest: Vec<usize> = (0..jobs.len()).filter(|&index| !grouped[index]).collect();
            if rest.is_empty() {
                return;
            }
            let rest_jobs: Vec<Sha512JobV1<'_>> = rest.iter().map(|&index| jobs[index]).collect();
            let mut rest_out = vec![[0u8; 64]; rest.len()];
            // Gather the prepared lists in the same order as rest_jobs. The
            // scatter below restores them to their original job indices.
            let mut rest_checkpoints =
                checkpoints
                    .as_deref_mut()
                    .map(|checkpoints| Sha512CheckpointsV1 {
                        every: checkpoints.every,
                        states: rest
                            .iter()
                            .map(|&index| std::mem::take(&mut checkpoints.states[index]))
                            .collect(),
                    });
            sha512_prepared_jobs_v1(mode, &rest_jobs, &mut rest_out, rest_checkpoints.as_mut());
            for (position, &index) in rest.iter().enumerate() {
                out[index] = rest_out[position];
            }
            if let (Some(checkpoints), Some(rest_checkpoints)) =
                (checkpoints.as_deref_mut(), rest_checkpoints.as_mut())
            {
                for (position, &index) in rest.iter().enumerate() {
                    checkpoints.states[index] =
                        std::mem::take(&mut rest_checkpoints.states[position]);
                }
            }
            return;
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if mode != Sha512ModeV1::Scalar && arm::available_v1() {
            if let Some(checkpoints) = checkpoints.as_deref_mut() {
                checkpoints.prepare(jobs);
            }
            // Every tail runs the same ARM kernels.
            let _ = tail;
            let mut grouped = vec![false; jobs.len()];
            for group in groups {
                if !take_shared_group_v1(jobs, group, &mut grouped) {
                    continue;
                }
                // SAFETY: SHA-512 instruction support was checked at runtime.
                unsafe {
                    arm::sha512_group_v1(
                        &jobs[group.clone()],
                        group.start,
                        &mut out[group.clone()],
                        checkpoints.as_deref_mut(),
                    )
                };
            }
            // SAFETY: as above.
            unsafe { arm::sha512_found_groups_v1(jobs, &grouped, out, checkpoints) };
            return;
        }
    }
    let _ = (tail, groups);
    sha512_jobs_with_mode_v1(mode, jobs, out, checkpoints);
}

/// Whether the named range `group` may share one schedule: it holds one to
/// [`SHARED_GROUP_MAX_V1`] jobs that pass [`shares_body_v1`]. If so, marks
/// its jobs in `grouped`, and panics if another group took one of them.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn take_shared_group_v1(
    jobs: &[Sha512JobV1<'_>],
    group: &Range<usize>,
    grouped: &mut [bool],
) -> bool {
    let members = &jobs[group.clone()];
    if !(1..=SHARED_GROUP_MAX_V1).contains(&members.len()) || !shares_body_v1(members) {
        return false;
    }
    assert!(
        grouped[group.clone()].iter().all(|taken| !taken),
        "overlapping shared-schedule groups"
    );
    grouped[group.clone()].fill(true);
    true
}

/// Groups for the jobs not marked in `grouped`: each run of neighbours that
/// share a body with the run's first job (as each action's six messages do)
/// is split into nearly equal groups of at most [`SHARED_GROUP_MAX_V1`]. A job
/// that shares nothing with its neighbours forms a group of one.
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
fn found_groups_v1(jobs: &[Sha512JobV1<'_>], grouped: &[bool]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut start = 0;
    while start < jobs.len() {
        if grouped[start] {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < jobs.len() && !grouped[end] && shares_body_v1(&[jobs[start], jobs[end]]) {
            end += 1;
        }
        let run = end - start;
        let parts = run.div_ceil(SHARED_GROUP_MAX_V1);
        found.extend(
            (0..parts).map(|part| start + run * part / parts..start + run * (part + 1) / parts),
        );
        start = end;
    }
    found
}

/// True when every job's padded blocks equal the first job's outside the
/// counter bytes: same prefix bytes, same body slice (address and length, so
/// no byte comparison is needed), same start block. Start states may differ.
#[cfg_attr(
    not(any(target_arch = "x86_64", target_arch = "aarch64")),
    allow(dead_code)
)]
fn shares_body_v1(jobs: &[Sha512JobV1<'_>]) -> bool {
    let lead = &jobs[0];
    jobs[1..].iter().all(|job| {
        job.prefix == lead.prefix
            && std::ptr::eq(job.body.as_ptr(), lead.body.as_ptr())
            && job.body.len() == lead.body.len()
            && job.start_block == lead.start_block
    })
}

fn default_mode_v1() -> Sha512ModeV1 {
    Sha512ModeV1::Avx2
}

#[cfg(target_arch = "x86_64")]
fn shared_schedule_available_v1() -> bool {
    use std::sync::OnceLock;
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| avx2_available_v1() && std::arch::is_x86_feature_detected!("bmi2"))
}

/// Whether shared-schedule groups take the AVX-512 path
/// (`SharedTailV1::Wide`): the CPU and the system support AVX-512F and
/// AVX-512BW, and `MTG_KERNEL_SHA512_NO_AVX512` is not set. The first call
/// that finds the path available checks it against `sha2`
/// ([`avx512_self_check_v1`]).
#[cfg(target_arch = "x86_64")]
fn avx512_available_v1() -> bool {
    use std::sync::OnceLock;
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let available = std::env::var_os("MTG_KERNEL_SHA512_NO_AVX512").is_none()
            && std::arch::is_x86_feature_detected!("avx512f")
            && std::arch::is_x86_feature_detected!("avx512bw");
        if available {
            // SAFETY: AVX-512F and AVX-512BW support was checked just above.
            unsafe { avx512_self_check_v1() };
        }
        available
    })
}

/// Hashes one fixed six-stream group (the state shape: a counter block, a
/// full schedule pass of eight blocks and a partial one that ends in the
/// padding) through the AVX-512 path and through `sha2`, and panics on any
/// difference. The differential tests cover the AVX-512 path only where the
/// test machine has AVX-512, which a CI runner may lack, and nothing
/// downstream would notice a wrong digest: it is a model input. So every
/// process checks the path once before first using it.
///
/// # Safety
///
/// The CPU and the system must support AVX-512F and AVX-512BW.
#[cfg(target_arch = "x86_64")]
unsafe fn avx512_self_check_v1() {
    let body: [u8; 1_500] = std::array::from_fn(|index| (index * 131 + 89) as u8);
    let jobs: [Sha512JobV1<'_>; 6] = std::array::from_fn(|counter| {
        Sha512JobV1::new(b"observation-state", counter as u32, &body)
    });
    let mut digests = [[0u8; 64]; 6];
    // SAFETY: the caller guarantees AVX-512F and AVX-512BW support.
    unsafe { x86::sha512_shared_group_avx512_v1(&jobs, 0, &mut digests, None) };
    for (job, digest) in jobs.iter().zip(&digests) {
        assert!(
            *digest == sha512_job_scalar_v1(job),
            "the AVX-512 SHA-512 path differs from sha2 on this machine; \
             MTG_KERNEL_SHA512_NO_AVX512=1 keeps the AVX2 path"
        );
    }
}

#[cfg(target_arch = "x86_64")]
fn avx2_available_v1() -> bool {
    use std::sync::OnceLock;
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        std::env::var_os("MTG_KERNEL_SHA512_FORCE_SCALAR").is_none()
            && std::arch::is_x86_feature_detected!("avx2")
    })
}

fn digest_bytes_v1(state: &[u64; 8]) -> [u8; 64] {
    let mut out = [0u8; 64];
    for (bytes, word) in out.chunks_exact_mut(8).zip(state) {
        bytes.copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// One job through the `sha2` crate: `Sha512` itself for a fresh job without
/// checkpoints, otherwise `sha2::compress512` (the compression `Sha512` uses)
/// over runs of blocks between checkpoints.
fn scalar_job_v1(
    index: usize,
    job: &Sha512JobV1<'_>,
    checkpoints: Option<&mut Sha512CheckpointsV1>,
) -> [u8; 64] {
    if job.start_block == 0 && checkpoints.is_none() {
        return sha512_job_scalar_v1(job);
    }
    scalar_job_v1_from(index, job, job.start_block, checkpoints)
}

/// Continues `job` from `job.start_block` (any block, padding included) and
/// records checkpoints as for a job that started at `original_start`.
fn scalar_job_v1_from(
    index: usize,
    job: &Sha512JobV1<'_>,
    original_start: usize,
    mut checkpoints: Option<&mut Sha512CheckpointsV1>,
) -> [u8; 64] {
    let recorded = Sha512JobV1 {
        start_block: original_start,
        ..*job
    };
    let total = job.block_count();
    let mut state = job.start_state;
    let mut next = job.start_block;
    while next < total {
        let boundary = match checkpoints.as_deref() {
            Some(checkpoints) => (next / checkpoints.every + 1) * checkpoints.every,
            None => total,
        }
        .min(total);
        compress_range_v1(job, &mut state, next, boundary);
        next = boundary;
        if let Some(checkpoints) = checkpoints.as_deref_mut() {
            checkpoints.record(index, &recorded, next, state);
        }
    }
    digest_bytes_v1(&state)
}

/// Compresses blocks `from..to` of `job` into `state` with `sha2::compress512`.
/// Blocks lying wholly inside the body are one contiguous body slice and are
/// passed without copying; the header block and padded blocks are assembled.
fn compress_range_v1(job: &Sha512JobV1<'_>, state: &mut [u64; 8], from: usize, to: usize) {
    use sha2::digest::generic_array::{typenum::U128, GenericArray};
    let header_len = job.header_len();
    let message_len = job.message_len();
    let mut block = [0u8; 128];
    let mut index = from;
    while index < to {
        let start = index * 128;
        if start >= header_len && start + 128 <= message_len {
            // Longest run of body-only blocks from here (the header block is
            // excluded by the check above, so every later block starts in
            // the body).
            let mut end = index;
            while end < to && end * 128 + 128 <= message_len {
                end += 1;
            }
            let bytes = &job.body[start - header_len..end * 128 - header_len];
            // SAFETY: GenericArray<u8, U128> is a [u8; 128] (align 1), and
            // `bytes` holds exactly `end - index` whole blocks; sha2 itself
            // casts the same way inside compress512.
            let blocks = unsafe {
                std::slice::from_raw_parts(
                    bytes.as_ptr().cast::<GenericArray<u8, U128>>(),
                    end - index,
                )
            };
            sha2::compress512(state, blocks);
            index = end;
        } else {
            job.block(index, &mut block);
            sha2::compress512(
                state,
                std::slice::from_ref(GenericArray::from_slice(&block)),
            );
            index += 1;
        }
    }
}

pub(crate) const INITIAL_STATE_V1: [u64; 8] = [
    0x6a09_e667_f3bc_c908,
    0xbb67_ae85_84ca_a73b,
    0x3c6e_f372_fe94_f82b,
    0xa54f_f53a_5f1d_36f1,
    0x510e_527f_ade6_82d1,
    0x9b05_688c_2b3e_6c1f,
    0x1f83_d9ab_fb41_bd6b,
    0x5be0_cd19_137e_2179,
];

const ROUND_CONSTANTS_V1: [u64; 80] = [
    0x428a_2f98_d728_ae22,
    0x7137_4491_23ef_65cd,
    0xb5c0_fbcf_ec4d_3b2f,
    0xe9b5_dba5_8189_dbbc,
    0x3956_c25b_f348_b538,
    0x59f1_11f1_b605_d019,
    0x923f_82a4_af19_4f9b,
    0xab1c_5ed5_da6d_8118,
    0xd807_aa98_a303_0242,
    0x1283_5b01_4570_6fbe,
    0x2431_85be_4ee4_b28c,
    0x550c_7dc3_d5ff_b4e2,
    0x72be_5d74_f27b_896f,
    0x80de_b1fe_3b16_96b1,
    0x9bdc_06a7_25c7_1235,
    0xc19b_f174_cf69_2694,
    0xe49b_69c1_9ef1_4ad2,
    0xefbe_4786_384f_25e3,
    0x0fc1_9dc6_8b8c_d5b5,
    0x240c_a1cc_77ac_9c65,
    0x2de9_2c6f_592b_0275,
    0x4a74_84aa_6ea6_e483,
    0x5cb0_a9dc_bd41_fbd4,
    0x76f9_88da_8311_53b5,
    0x983e_5152_ee66_dfab,
    0xa831_c66d_2db4_3210,
    0xb003_27c8_98fb_213f,
    0xbf59_7fc7_beef_0ee4,
    0xc6e0_0bf3_3da8_8fc2,
    0xd5a7_9147_930a_a725,
    0x06ca_6351_e003_826f,
    0x1429_2967_0a0e_6e70,
    0x27b7_0a85_46d2_2ffc,
    0x2e1b_2138_5c26_c926,
    0x4d2c_6dfc_5ac4_2aed,
    0x5338_0d13_9d95_b3df,
    0x650a_7354_8baf_63de,
    0x766a_0abb_3c77_b2a8,
    0x81c2_c92e_47ed_aee6,
    0x9272_2c85_1482_353b,
    0xa2bf_e8a1_4cf1_0364,
    0xa81a_664b_bc42_3001,
    0xc24b_8b70_d0f8_9791,
    0xc76c_51a3_0654_be30,
    0xd192_e819_d6ef_5218,
    0xd699_0624_5565_a910,
    0xf40e_3585_5771_202a,
    0x106a_a070_32bb_d1b8,
    0x19a4_c116_b8d2_d0c8,
    0x1e37_6c08_5141_ab53,
    0x2748_774c_df8e_eb99,
    0x34b0_bcb5_e19b_48a8,
    0x391c_0cb3_c5c9_5a63,
    0x4ed8_aa4a_e341_8acb,
    0x5b9c_ca4f_7763_e373,
    0x682e_6ff3_d6b2_b8a3,
    0x748f_82ee_5def_b2fc,
    0x78a5_636f_4317_2f60,
    0x84c8_7814_a1f0_ab72,
    0x8cc7_0208_1a64_39ec,
    0x90be_fffa_2363_1e28,
    0xa450_6ceb_de82_bde9,
    0xbef9_a3f7_b2c6_7915,
    0xc671_78f2_e372_532b,
    0xca27_3ece_ea26_619c,
    0xd186_b8c7_21c0_c207,
    0xeada_7dd6_cde0_eb1e,
    0xf57d_4f7f_ee6e_d178,
    0x06f0_67aa_7217_6fba,
    0x0a63_7dc5_a2c8_98a6,
    0x113f_9804_bef9_0dae,
    0x1b71_0b35_131c_471b,
    0x28db_77f5_2304_7d84,
    0x32ca_ab7b_40c7_2493,
    0x3c9e_be0a_15c9_bebc,
    0x431d_67c4_9c10_0d4c,
    0x4cc5_d4be_cb3e_42b6,
    0x597f_299c_fc65_7e2a,
    0x5fcb_6fab_3ad6_faec,
    0x6c44_198c_4a47_5817,
];

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::{
        digest_bytes_v1, Sha512CheckpointsV1, Sha512JobV1, SharedTailV1, ROUND_CONSTANTS_V1,
        SHARED_GROUP_MAX_V1,
    };
    use std::arch::x86_64::*;

    // Every helper carries the `avx2` target feature itself, so the AVX2
    // intrinsics can always be inlined into it.

    const LANES: usize = 4;

    macro_rules! rotr {
        ($x:expr, $n:literal, $m:literal) => {
            _mm256_or_si256(_mm256_srli_epi64::<$n>($x), _mm256_slli_epi64::<$m>($x))
        };
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn big_sigma0(x: __m256i) -> __m256i {
        _mm256_xor_si256(
            _mm256_xor_si256(rotr!(x, 28, 36), rotr!(x, 34, 30)),
            rotr!(x, 39, 25),
        )
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn big_sigma1(x: __m256i) -> __m256i {
        _mm256_xor_si256(
            _mm256_xor_si256(rotr!(x, 14, 50), rotr!(x, 18, 46)),
            rotr!(x, 41, 23),
        )
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn small_sigma0(x: __m256i) -> __m256i {
        _mm256_xor_si256(
            _mm256_xor_si256(rotr!(x, 1, 63), rotr!(x, 8, 56)),
            _mm256_srli_epi64::<7>(x),
        )
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn small_sigma1(x: __m256i) -> __m256i {
        _mm256_xor_si256(
            _mm256_xor_si256(rotr!(x, 19, 45), rotr!(x, 61, 3)),
            _mm256_srli_epi64::<6>(x),
        )
    }

    /// Loads the sixteen big-endian words of each lane's block, transposed so
    /// vector `i` holds word `i` of every lane.
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn load_words(blocks: &[[u8; 128]; LANES], w: &mut [__m256i; 16]) {
        // Byte swap within each 64-bit element.
        let swap = _mm256_setr_epi8(
            7, 6, 5, 4, 3, 2, 1, 0, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 15, 14,
            13, 12, 11, 10, 9, 8,
        );
        for quad in 0..4 {
            let offset = quad * 32;
            let r0 = _mm256_shuffle_epi8(
                _mm256_loadu_si256(blocks[0].as_ptr().add(offset).cast()),
                swap,
            );
            let r1 = _mm256_shuffle_epi8(
                _mm256_loadu_si256(blocks[1].as_ptr().add(offset).cast()),
                swap,
            );
            let r2 = _mm256_shuffle_epi8(
                _mm256_loadu_si256(blocks[2].as_ptr().add(offset).cast()),
                swap,
            );
            let r3 = _mm256_shuffle_epi8(
                _mm256_loadu_si256(blocks[3].as_ptr().add(offset).cast()),
                swap,
            );
            // Transpose 4x4 of 64-bit: row k = lane k's words [4q..4q+4).
            let t0 = _mm256_unpacklo_epi64(r0, r1); // l0w0 l1w0 | l0w2 l1w2
            let t1 = _mm256_unpackhi_epi64(r0, r1); // l0w1 l1w1 | l0w3 l1w3
            let t2 = _mm256_unpacklo_epi64(r2, r3); // l2w0 l3w0 | l2w2 l3w2
            let t3 = _mm256_unpackhi_epi64(r2, r3); // l2w1 l3w1 | l2w3 l3w3
            w[quad * 4] = _mm256_permute2x128_si256::<0x20>(t0, t2);
            w[quad * 4 + 1] = _mm256_permute2x128_si256::<0x20>(t1, t3);
            w[quad * 4 + 2] = _mm256_permute2x128_si256::<0x31>(t0, t2);
            w[quad * 4 + 3] = _mm256_permute2x128_si256::<0x31>(t1, t3);
        }
    }

    /// One compression of four lanes; lanes with `active` all-zero keep their
    /// previous state. (Computing the whole schedule first and unrolling the
    /// rounds measured slower on this kernel's target, an i7-13700K.)
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn compress(state: &mut [__m256i; 8], blocks: &[[u8; 128]; LANES], active: __m256i) {
        let mut w = [_mm256_setzero_si256(); 16];
        load_words(blocks, &mut w);
        let mut a = state[0];
        let mut b = state[1];
        let mut c = state[2];
        let mut d = state[3];
        let mut e = state[4];
        let mut f = state[5];
        let mut g = state[6];
        let mut h = state[7];
        for t in 0..80 {
            let wt = if t < 16 {
                w[t]
            } else {
                let next = _mm256_add_epi64(
                    _mm256_add_epi64(small_sigma1(w[(t - 2) & 15]), w[(t - 7) & 15]),
                    _mm256_add_epi64(small_sigma0(w[(t - 15) & 15]), w[(t - 16) & 15]),
                );
                w[t & 15] = next;
                next
            };
            let k = _mm256_set1_epi64x(ROUND_CONSTANTS_V1[t] as i64);
            let ch = _mm256_xor_si256(_mm256_and_si256(e, f), _mm256_andnot_si256(e, g));
            let t1 = _mm256_add_epi64(
                _mm256_add_epi64(_mm256_add_epi64(h, big_sigma1(e)), _mm256_add_epi64(ch, k)),
                wt,
            );
            let maj = _mm256_xor_si256(
                _mm256_and_si256(a, b),
                _mm256_and_si256(c, _mm256_xor_si256(a, b)),
            );
            let t2 = _mm256_add_epi64(big_sigma0(a), maj);
            h = g;
            g = f;
            f = e;
            e = _mm256_add_epi64(d, t1);
            d = c;
            c = b;
            b = a;
            a = _mm256_add_epi64(t1, t2);
        }
        let next = [a, b, c, d, e, f, g, h];
        for (slot, value) in state.iter_mut().zip(next) {
            let updated = _mm256_add_epi64(*slot, value);
            *slot = _mm256_blendv_epi8(*slot, updated, active);
        }
    }

    /// `K + W` for four blocks at once: lane `j` of `wk[t]` is round `t`'s
    /// `K[t] + W[t]` for `blocks[j]`. The same vector schedule as `compress`,
    /// with the lanes holding consecutive blocks of one message instead of
    /// one block of four messages.
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn shared_schedule(blocks: &[[u8; 128]; LANES], wk: &mut [[u64; LANES]; 80]) {
        let mut w = [_mm256_setzero_si256(); 16];
        load_words(blocks, &mut w);
        for (t, out) in wk.iter_mut().enumerate() {
            let wt = if t < 16 {
                w[t]
            } else {
                let next = _mm256_add_epi64(
                    _mm256_add_epi64(small_sigma1(w[(t - 2) & 15]), w[(t - 7) & 15]),
                    _mm256_add_epi64(small_sigma0(w[(t - 15) & 15]), w[(t - 16) & 15]),
                );
                w[t & 15] = next;
                next
            };
            let k = _mm256_set1_epi64x(ROUND_CONSTANTS_V1[t] as i64);
            _mm256_storeu_si256(out.as_mut_ptr().cast(), _mm256_add_epi64(wt, k));
        }
    }

    /// The 80 rounds of one compression of four lanes over one shared block,
    /// whose `K + W` words are lane `block` of `wk` (broadcast to every lane),
    /// plus the same rounds for `N` scalar streams in the same loop (their
    /// integer work can issue beside the vector work). Every lane is
    /// updated; a lane holding no stream carries junk.
    #[inline]
    #[target_feature(enable = "avx2,bmi2")]
    unsafe fn rounds_shared<const N: usize>(
        state: &mut [__m256i; 8],
        scalar: &mut [[u64; 8]; N],
        wk: &[[u64; LANES]; 80],
        block: usize,
    ) {
        let mut a = state[0];
        let mut b = state[1];
        let mut c = state[2];
        let mut d = state[3];
        let mut e = state[4];
        let mut f = state[5];
        let mut g = state[6];
        let mut h = state[7];
        // Maj(a, b, c) = b ^ ((a ^ b) & (b ^ c)), and this round's `b ^ c` is
        // the previous round's `a ^ b`.
        let mut bc = _mm256_xor_si256(b, c);
        let mut v = *scalar;
        for words in wk {
            let kw = _mm256_set1_epi64x(words[block] as i64);
            let ch = _mm256_xor_si256(_mm256_and_si256(e, f), _mm256_andnot_si256(e, g));
            let t1 = _mm256_add_epi64(_mm256_add_epi64(h, big_sigma1(e)), _mm256_add_epi64(ch, kw));
            let ab = _mm256_xor_si256(a, b);
            let maj = _mm256_xor_si256(b, _mm256_and_si256(ab, bc));
            bc = ab;
            let t2 = _mm256_add_epi64(big_sigma0(a), maj);
            h = g;
            g = f;
            f = e;
            e = _mm256_add_epi64(d, t1);
            d = c;
            c = b;
            b = a;
            a = _mm256_add_epi64(t1, t2);
            scalar_round(&mut v, words[block]);
        }
        let next = [a, b, c, d, e, f, g, h];
        for (slot, value) in state.iter_mut().zip(next) {
            *slot = _mm256_add_epi64(*slot, value);
        }
        add_scalar_states(scalar, &v);
    }

    /// One round for each scalar stream's working variables.
    #[inline]
    #[target_feature(enable = "bmi2")]
    unsafe fn scalar_round<const N: usize>(v: &mut [[u64; 8]; N], kw: u64) {
        for s in v.iter_mut() {
            let [a, b, c, d, e, f, g, h] = *s;
            let sigma1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let ch = (e & f) ^ (!e & g);
            let t1 = h.wrapping_add(sigma1).wrapping_add(ch).wrapping_add(kw);
            let sigma0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let maj = (a & b) ^ (c & (a ^ b));
            let t2 = sigma0.wrapping_add(maj);
            *s = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
        }
    }

    #[inline]
    fn add_scalar_states<const N: usize>(states: &mut [[u64; 8]; N], v: &[[u64; 8]; N]) {
        for (state, value) in states.iter_mut().zip(v) {
            for (word, add) in state.iter_mut().zip(value) {
                *word = word.wrapping_add(*add);
            }
        }
    }

    /// The 80 rounds over one shared block for `N` scalar streams, advanced
    /// together so their independent dependency chains overlap. `K + W` is
    /// lane `block` of `wk`.
    #[inline]
    #[target_feature(enable = "bmi2")]
    unsafe fn rounds_shared_scalar<const N: usize>(
        states: &mut [[u64; 8]; N],
        wk: &[[u64; LANES]; 80],
        block: usize,
    ) {
        let mut v = *states;
        for words in wk {
            scalar_round(&mut v, words[block]);
        }
        add_scalar_states(states, &v);
    }

    /// One shared-schedule group (see `super::sha512_jobs_grouped_v1`): the
    /// caller has checked that the jobs share prefix, body and start block,
    /// so their padded blocks are equal except where the counter lies. Full
    /// groups of four streams run in AVX2 lanes; per `tail`, one or two
    /// leftover streams run in the scalar rounds-only loop or a masked lane
    /// group. Chaining states stay in vectors across blocks and are
    /// extracted only at checkpoints, counter blocks and the end.
    #[target_feature(enable = "avx2,bmi2")]
    pub(super) unsafe fn sha512_shared_group_avx2_v1(
        tail: SharedTailV1,
        jobs: &[Sha512JobV1<'_>],
        first_index: usize,
        out: &mut [[u8; 64]],
        mut checkpoints: Option<&mut Sha512CheckpointsV1>,
    ) {
        use sha2::digest::generic_array::GenericArray;
        let count = jobs.len();
        assert!((1..=SHARED_GROUP_MAX_V1).contains(&count));
        assert_eq!(out.len(), count);
        let lead = &jobs[0];
        let total = lead.block_count();
        let data_blocks = lead.data_block_count();
        // Blocks holding a counter byte differ per stream.
        let counter_blocks = lead.prefix.len() / 128..=(lead.prefix.len() + 3) / 128;
        let leftover = count % LANES;
        let vector_groups = match tail {
            SharedTailV1::Scalar | SharedTailV1::Fused if leftover <= 2 => count / LANES,
            _ => count.div_ceil(LANES),
        };
        let scalar_streams = (vector_groups * LANES).min(count)..count;
        // Scalar streams ride in the last vector group's round loop.
        let fused = tail == SharedTailV1::Fused && vector_groups > 0;
        let plain_groups = vector_groups - usize::from(fused);
        // Chaining states; slots past `count` are padding lanes.
        let mut states = [[0u64; 8]; SHARED_GROUP_MAX_V1];
        for (state, job) in states.iter_mut().zip(jobs) {
            *state = job.start_state;
        }
        let mut vectors = [[_mm256_setzero_si256(); 8]; SHARED_GROUP_MAX_V1 / LANES];
        // True while `vectors` hold the current states of the vector streams.
        let mut loaded = false;
        let checkpoint_due = |blocks_done: usize, every: Option<usize>| {
            every.is_some_and(|every| {
                blocks_done.is_multiple_of(every) && blocks_done <= data_blocks
            })
        };
        let every = checkpoints.as_deref().map(|checkpoints| checkpoints.every);
        let mut blocks = [[0u8; 128]; LANES];
        let mut wk = [[0u64; LANES]; 80];
        let mut next = lead.start_block;
        while next < total {
            if counter_blocks.contains(&next) {
                if loaded {
                    extract_groups(&vectors, vector_groups, &mut states);
                    loaded = false;
                }
                for (state, job) in states.iter_mut().zip(jobs) {
                    job.block(next, &mut blocks[0]);
                    sha2::compress512(
                        state,
                        std::slice::from_ref(GenericArray::from_slice(&blocks[0])),
                    );
                }
                next += 1;
                if let Some(checkpoints) = checkpoints.as_deref_mut() {
                    for (offset, job) in jobs.iter().enumerate() {
                        checkpoints.record(first_index + offset, job, next, states[offset]);
                    }
                }
                continue;
            }
            // Up to four consecutive shared blocks; one schedule pass.
            let mut run = 0;
            while run < LANES && next + run < total && !counter_blocks.contains(&(next + run)) {
                lead.block(next + run, &mut blocks[run]);
                run += 1;
            }
            shared_schedule(&blocks, &mut wk);
            if !loaded {
                load_groups(&states, vector_groups, &mut vectors);
                loaded = true;
            }
            for block in 0..run {
                for vector in vectors.iter_mut().take(plain_groups) {
                    rounds_shared::<0>(vector, &mut [], &wk, block);
                }
                let scalar = &mut states[scalar_streams.clone()];
                let last = &mut vectors[plain_groups.min(vectors.len() - 1)];
                match (fused, scalar.len()) {
                    (false, 0) => {}
                    (true, 0) => rounds_shared::<0>(last, &mut [], &wk, block),
                    (true, 1) => rounds_shared::<1>(
                        last,
                        scalar.try_into().expect("one scalar stream"),
                        &wk,
                        block,
                    ),
                    (true, 2) => rounds_shared::<2>(
                        last,
                        scalar.try_into().expect("two scalar streams"),
                        &wk,
                        block,
                    ),
                    (false, 1) => rounds_shared_scalar::<1>(
                        scalar.try_into().expect("one scalar stream"),
                        &wk,
                        block,
                    ),
                    (false, 2) => rounds_shared_scalar::<2>(
                        scalar.try_into().expect("two scalar streams"),
                        &wk,
                        block,
                    ),
                    _ => unreachable!("at most two scalar streams"),
                }
                next += 1;
                if checkpoint_due(next, every) {
                    extract_groups(&vectors, vector_groups, &mut states);
                    if let Some(checkpoints) = checkpoints.as_deref_mut() {
                        for (offset, job) in jobs.iter().enumerate() {
                            checkpoints.record(first_index + offset, job, next, states[offset]);
                        }
                    }
                }
            }
        }
        if loaded {
            extract_groups(&vectors, vector_groups, &mut states);
        }
        for (digest, state) in out.iter_mut().zip(&states) {
            *digest = digest_bytes_v1(state);
        }
    }

    /// Copies the first `groups` lane groups' states out of `vectors`.
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn extract_groups(
        vectors: &[[__m256i; 8]; SHARED_GROUP_MAX_V1 / LANES],
        groups: usize,
        states: &mut [[u64; 8]; SHARED_GROUP_MAX_V1],
    ) {
        for (group, vector) in vectors.iter().enumerate().take(groups) {
            let lanes = vector_lane_states(vector);
            states[group * LANES..group * LANES + LANES].copy_from_slice(&lanes);
        }
    }

    /// Loads the first `groups` lane groups' states into `vectors`.
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn load_groups(
        states: &[[u64; 8]; SHARED_GROUP_MAX_V1],
        groups: usize,
        vectors: &mut [[__m256i; 8]; SHARED_GROUP_MAX_V1 / LANES],
    ) {
        for (group, vector) in vectors.iter_mut().enumerate().take(groups) {
            let lanes: &[[u64; 8]; LANES] = states[group * LANES..group * LANES + LANES]
                .try_into()
                .expect("four lane states");
            *vector = load_lane_states(lanes);
        }
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn vector_lane_states(state: &[__m256i; 8]) -> [[u64; 8]; LANES] {
        let mut words = [[0u64; LANES]; 8];
        for (row, value) in words.iter_mut().zip(state) {
            _mm256_storeu_si256(row.as_mut_ptr().cast(), *value);
        }
        let mut lanes = [[0u64; 8]; LANES];
        for (lane, lane_state) in lanes.iter_mut().enumerate() {
            for (word, row) in lane_state.iter_mut().zip(&words) {
                *word = row[lane];
            }
        }
        lanes
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn load_lane_states(lanes: &[[u64; 8]; LANES]) -> [__m256i; 8] {
        let mut state = [_mm256_setzero_si256(); 8];
        for (word, slot) in state.iter_mut().enumerate() {
            *slot = _mm256_setr_epi64x(
                lanes[0][word] as i64,
                lanes[1][word] as i64,
                lanes[2][word] as i64,
                lanes[3][word] as i64,
            );
        }
        state
    }

    /// Longest job first; each lane takes the next job the moment its own
    /// finishes, so lanes stay busy whatever the mix of lengths. Once the
    /// queue is empty and at most two jobs are still running, they finish
    /// through the `sha2` crate from their current chaining states (as fast
    /// as a half-empty vector group).
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn sha512_jobs_avx2_v1(
        jobs: &[Sha512JobV1<'_>],
        out: &mut [[u8; 64]],
        mut checkpoints: Option<&mut Sha512CheckpointsV1>,
    ) {
        let mut order: Vec<usize> = (0..jobs.len()).collect();
        order.sort_by_key(|&index| std::cmp::Reverse(jobs[index].remaining_blocks()));
        let mut queue = order.into_iter().peekable();
        // Per lane: the job and the index of its next block.
        let mut lanes: [Option<(usize, usize)>; LANES] = [None; LANES];
        let mut lane_states = [[0u64; 8]; LANES];
        let mut state = load_lane_states(&lane_states);
        let mut blocks = [[0u8; 128]; LANES];
        loop {
            let mut refilled = false;
            for lane in 0..LANES {
                if lanes[lane].is_none() {
                    if let Some(index) = queue.next() {
                        lanes[lane] = Some((index, jobs[index].start_block));
                        lane_states[lane] = jobs[index].start_state;
                        refilled = true;
                    }
                }
            }
            let running = lanes.iter().filter(|lane| lane.is_some()).count();
            if running == 0 {
                break;
            }
            if running <= 2 && queue.peek().is_none() {
                // Scalar tail: continue each job from its current state.
                for lane in 0..LANES {
                    if let Some((index, next_block)) = lanes[lane] {
                        let tail = Sha512JobV1 {
                            start_block: next_block,
                            start_state: lane_states[lane],
                            ..jobs[index]
                        };
                        out[index] = super::scalar_job_v1_from(
                            index,
                            &tail,
                            jobs[index].start_block,
                            checkpoints.as_deref_mut(),
                        );
                    }
                }
                break;
            }
            if refilled {
                state = load_lane_states(&lane_states);
            }
            let mut mask = [0i64; LANES];
            for lane in 0..LANES {
                if let Some((index, next_block)) = lanes[lane] {
                    jobs[index].block(next_block, &mut blocks[lane]);
                    mask[lane] = -1;
                }
            }
            let active = _mm256_setr_epi64x(mask[0], mask[1], mask[2], mask[3]);
            compress(&mut state, &blocks, active);
            // Advance every lane; extract lane states only when a job ends or
            // reaches a checkpoint.
            let mut extract = false;
            for lane in lanes.iter_mut().flatten() {
                lane.1 += 1;
                let job = &jobs[lane.0];
                if lane.1 == job.block_count() {
                    extract = true;
                }
                if let Some(checkpoints) = checkpoints.as_deref() {
                    if lane.1.is_multiple_of(checkpoints.every) && lane.1 <= job.data_block_count()
                    {
                        extract = true;
                    }
                }
            }
            if extract {
                lane_states = vector_lane_states(&state);
                for lane in 0..LANES {
                    if let Some((index, done)) = lanes[lane] {
                        let job = &jobs[index];
                        if let Some(checkpoints) = checkpoints.as_deref_mut() {
                            checkpoints.record(index, job, done, lane_states[lane]);
                        }
                        if done == job.block_count() {
                            out[index] = digest_bytes_v1(&lane_states[lane]);
                            lanes[lane] = None;
                        }
                    }
                }
            }
        }
    }

    // The AVX-512 group path: every stream of a group in a 64-bit lane of one
    // vector (no scalar streams), eight consecutive blocks per schedule pass,
    // rotates and three-input logic in one instruction each.

    const WIDE: usize = 8;
    const _: () = assert!(WIDE == SHARED_GROUP_MAX_V1);

    #[inline]
    #[target_feature(enable = "avx512f")]
    unsafe fn big_sigma0_wide(x: __m512i) -> __m512i {
        _mm512_ternarylogic_epi64::<0x96>(
            _mm512_ror_epi64::<28>(x),
            _mm512_ror_epi64::<34>(x),
            _mm512_ror_epi64::<39>(x),
        )
    }

    #[inline]
    #[target_feature(enable = "avx512f")]
    unsafe fn big_sigma1_wide(x: __m512i) -> __m512i {
        _mm512_ternarylogic_epi64::<0x96>(
            _mm512_ror_epi64::<14>(x),
            _mm512_ror_epi64::<18>(x),
            _mm512_ror_epi64::<41>(x),
        )
    }

    #[inline]
    #[target_feature(enable = "avx512f")]
    unsafe fn small_sigma0_wide(x: __m512i) -> __m512i {
        _mm512_ternarylogic_epi64::<0x96>(
            _mm512_ror_epi64::<1>(x),
            _mm512_ror_epi64::<8>(x),
            _mm512_srli_epi64::<7>(x),
        )
    }

    #[inline]
    #[target_feature(enable = "avx512f")]
    unsafe fn small_sigma1_wide(x: __m512i) -> __m512i {
        _mm512_ternarylogic_epi64::<0x96>(
            _mm512_ror_epi64::<19>(x),
            _mm512_ror_epi64::<61>(x),
            _mm512_srli_epi64::<6>(x),
        )
    }

    /// `K + W` for eight blocks at once: lane `j` of `wk[t]` is round `t`'s
    /// `K[t] + W[t]` for `blocks[j]` (as `shared_schedule`, twice as wide).
    #[inline]
    #[target_feature(enable = "avx512f,avx512bw")]
    unsafe fn shared_schedule_wide(blocks: &[[u8; 128]; WIDE], wk: &mut [[u64; WIDE]; 80]) {
        // Byte swap within each 64-bit element.
        let swap = _mm512_broadcast_i32x4(_mm_setr_epi8(
            7, 6, 5, 4, 3, 2, 1, 0, 15, 14, 13, 12, 11, 10, 9, 8,
        ));
        let mut w = [_mm512_setzero_si512(); 16];
        for half in 0..2 {
            // Row k: block k's words [8 * half..8 * half + 8).
            let mut r = [_mm512_setzero_si512(); WIDE];
            for (row, block) in r.iter_mut().zip(blocks) {
                *row = _mm512_shuffle_epi8(
                    _mm512_loadu_si512(block.as_ptr().add(half * 64).cast()),
                    swap,
                );
            }
            // Transpose 8x8 of 64-bit: pairs of rows, then 128-bit lanes
            // (0x88 takes lanes 0 and 2 of each operand, 0xdd lanes 1 and 3).
            let t0 = _mm512_unpacklo_epi64(r[0], r[1]);
            let t1 = _mm512_unpackhi_epi64(r[0], r[1]);
            let t2 = _mm512_unpacklo_epi64(r[2], r[3]);
            let t3 = _mm512_unpackhi_epi64(r[2], r[3]);
            let t4 = _mm512_unpacklo_epi64(r[4], r[5]);
            let t5 = _mm512_unpackhi_epi64(r[4], r[5]);
            let t6 = _mm512_unpacklo_epi64(r[6], r[7]);
            let t7 = _mm512_unpackhi_epi64(r[6], r[7]);
            let even = [
                _mm512_shuffle_i64x2::<0x88>(t0, t2),
                _mm512_shuffle_i64x2::<0xdd>(t0, t2),
                _mm512_shuffle_i64x2::<0x88>(t4, t6),
                _mm512_shuffle_i64x2::<0xdd>(t4, t6),
            ];
            let odd = [
                _mm512_shuffle_i64x2::<0x88>(t1, t3),
                _mm512_shuffle_i64x2::<0xdd>(t1, t3),
                _mm512_shuffle_i64x2::<0x88>(t5, t7),
                _mm512_shuffle_i64x2::<0xdd>(t5, t7),
            ];
            let base = half * 8;
            w[base] = _mm512_shuffle_i64x2::<0x88>(even[0], even[2]);
            w[base + 1] = _mm512_shuffle_i64x2::<0x88>(odd[0], odd[2]);
            w[base + 2] = _mm512_shuffle_i64x2::<0x88>(even[1], even[3]);
            w[base + 3] = _mm512_shuffle_i64x2::<0x88>(odd[1], odd[3]);
            w[base + 4] = _mm512_shuffle_i64x2::<0xdd>(even[0], even[2]);
            w[base + 5] = _mm512_shuffle_i64x2::<0xdd>(odd[0], odd[2]);
            w[base + 6] = _mm512_shuffle_i64x2::<0xdd>(even[1], even[3]);
            w[base + 7] = _mm512_shuffle_i64x2::<0xdd>(odd[1], odd[3]);
        }
        for (t, out) in wk.iter_mut().enumerate() {
            let wt = if t < 16 {
                w[t]
            } else {
                let next = _mm512_add_epi64(
                    _mm512_add_epi64(small_sigma1_wide(w[(t - 2) & 15]), w[(t - 7) & 15]),
                    _mm512_add_epi64(small_sigma0_wide(w[(t - 15) & 15]), w[(t - 16) & 15]),
                );
                w[t & 15] = next;
                next
            };
            let k = _mm512_set1_epi64(ROUND_CONSTANTS_V1[t] as i64);
            _mm512_storeu_si512(out.as_mut_ptr().cast(), _mm512_add_epi64(wt, k));
        }
    }

    /// The 80 rounds of one compression of eight lanes over one shared block,
    /// whose `K + W` words are lane `block` of `wk` (broadcast to every lane).
    /// Every lane is updated; a lane holding no stream carries junk. The sums
    /// are grouped so that a round's new `a` and `e` each follow the previous
    /// round's by four one-cycle steps (64-bit addition wraps, so any
    /// grouping gives the same words).
    #[inline]
    #[target_feature(enable = "avx512f")]
    unsafe fn rounds_shared_wide(state: &mut [__m512i; 8], wk: &[[u64; WIDE]; 80], block: usize) {
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for words in wk {
            let hk = _mm512_add_epi64(h, _mm512_set1_epi64(words[block] as i64));
            // T1 = hk + sc, with sc = Sigma1(e) + Ch(e, f, g).
            let sc = _mm512_add_epi64(
                big_sigma1_wide(e),
                _mm512_ternarylogic_epi64::<0xca>(e, f, g),
            );
            // hk + T2 = hk + Maj(a, b, c) + Sigma0(a).
            let maj = _mm512_ternarylogic_epi64::<0xe8>(a, b, c);
            let hk_t2 = _mm512_add_epi64(_mm512_add_epi64(hk, maj), big_sigma0_wide(a));
            h = g;
            g = f;
            f = e;
            e = _mm512_add_epi64(_mm512_add_epi64(d, hk), sc);
            d = c;
            c = b;
            b = a;
            a = _mm512_add_epi64(hk_t2, sc);
        }
        let next = [a, b, c, d, e, f, g, h];
        for (slot, value) in state.iter_mut().zip(next) {
            *slot = _mm512_add_epi64(*slot, value);
        }
    }

    #[inline]
    #[target_feature(enable = "avx512f")]
    unsafe fn load_wide_states(lanes: &[[u64; 8]; WIDE]) -> [__m512i; 8] {
        let mut words = [[0u64; WIDE]; 8];
        for (lane, lane_state) in lanes.iter().enumerate() {
            for (row, word) in words.iter_mut().zip(lane_state) {
                row[lane] = *word;
            }
        }
        let mut state = [_mm512_setzero_si512(); 8];
        for (slot, row) in state.iter_mut().zip(&words) {
            *slot = _mm512_loadu_si512(row.as_ptr().cast());
        }
        state
    }

    #[inline]
    #[target_feature(enable = "avx512f")]
    unsafe fn wide_lane_states(state: &[__m512i; 8]) -> [[u64; 8]; WIDE] {
        let mut words = [[0u64; WIDE]; 8];
        for (row, value) in words.iter_mut().zip(state) {
            _mm512_storeu_si512(row.as_mut_ptr().cast(), *value);
        }
        let mut lanes = [[0u64; 8]; WIDE];
        for (lane, lane_state) in lanes.iter_mut().enumerate() {
            for (word, row) in lane_state.iter_mut().zip(&words) {
                *word = row[lane];
            }
        }
        lanes
    }

    /// One shared-schedule group (see `super::sha512_jobs_grouped_v1`) with
    /// every stream in a lane of one AVX-512 vector: the same blocks, in the
    /// same order, as `sha512_shared_group_avx2_v1`, and so the same digests
    /// and checkpoints. Blocks holding a counter byte go through
    /// `sha2::compress512` per stream; every other block is scheduled once
    /// (eight consecutive blocks per pass) and its rounds run for all lanes
    /// together. Chaining states stay in vectors across blocks and are
    /// extracted only at checkpoints, counter blocks and the end.
    #[target_feature(enable = "avx512f,avx512bw")]
    pub(super) unsafe fn sha512_shared_group_avx512_v1(
        jobs: &[Sha512JobV1<'_>],
        first_index: usize,
        out: &mut [[u8; 64]],
        mut checkpoints: Option<&mut Sha512CheckpointsV1>,
    ) {
        use sha2::digest::generic_array::GenericArray;
        let count = jobs.len();
        assert!((1..=WIDE).contains(&count));
        assert_eq!(out.len(), count);
        let lead = &jobs[0];
        let total = lead.block_count();
        let data_blocks = lead.data_block_count();
        // Blocks holding a counter byte differ per stream.
        let counter_blocks = lead.prefix.len() / 128..=(lead.prefix.len() + 3) / 128;
        // Chaining states; slots past `count` are padding lanes.
        let mut states = [[0u64; 8]; WIDE];
        for (state, job) in states.iter_mut().zip(jobs) {
            *state = job.start_state;
        }
        let mut vector = [_mm512_setzero_si512(); 8];
        // True while `vector` holds the current states.
        let mut loaded = false;
        let every = checkpoints.as_deref().map(|checkpoints| checkpoints.every);
        let mut blocks = [[0u8; 128]; WIDE];
        let mut wk = [[0u64; WIDE]; 80];
        let mut next = lead.start_block;
        while next < total {
            if counter_blocks.contains(&next) {
                if loaded {
                    states = wide_lane_states(&vector);
                    loaded = false;
                }
                for (state, job) in states.iter_mut().zip(jobs) {
                    job.block(next, &mut blocks[0]);
                    sha2::compress512(
                        state,
                        std::slice::from_ref(GenericArray::from_slice(&blocks[0])),
                    );
                }
                next += 1;
                if let Some(checkpoints) = checkpoints.as_deref_mut() {
                    for (offset, job) in jobs.iter().enumerate() {
                        checkpoints.record(first_index + offset, job, next, states[offset]);
                    }
                }
                continue;
            }
            // Up to eight consecutive shared blocks; one schedule pass.
            let mut run = 0;
            while run < WIDE && next + run < total && !counter_blocks.contains(&(next + run)) {
                lead.block(next + run, &mut blocks[run]);
                run += 1;
            }
            shared_schedule_wide(&blocks, &mut wk);
            if !loaded {
                vector = load_wide_states(&states);
                loaded = true;
            }
            for block in 0..run {
                rounds_shared_wide(&mut vector, &wk, block);
                next += 1;
                let due =
                    every.is_some_and(|every| next.is_multiple_of(every) && next <= data_blocks);
                if due {
                    states = wide_lane_states(&vector);
                    if let Some(checkpoints) = checkpoints.as_deref_mut() {
                        for (offset, job) in jobs.iter().enumerate() {
                            checkpoints.record(first_index + offset, job, next, states[offset]);
                        }
                    }
                }
            }
        }
        if loaded {
            states = wide_lane_states(&vector);
        }
        for (digest, state) in out.iter_mut().zip(&states) {
            *digest = digest_bytes_v1(state);
        }
    }
}

/// The ARM path (AArch64 with the SHA-512 instructions). Every job runs in a
/// group of one to eight streams. A block that every stream shares gets one
/// message schedule (`SHA512SU0`/`SHA512SU1`), and its rounds run for all
/// streams in one loop: most streams with `SHA512H`/`SHA512H2`, up to two in
/// scalar registers, whose integer work issues beside the one unit that runs
/// the SHA-512 instructions. A block holding counter bytes runs every stream
/// with the SHA-512 instructions, each expanding its own schedule inside the
/// round loop.
#[cfg(target_arch = "aarch64")]
mod arm {
    use super::{
        digest_bytes_v1, sha512_job_scalar_v1, Sha512CheckpointsV1, Sha512JobV1, INITIAL_STATE_V1,
        ROUND_CONSTANTS_V1, SHARED_GROUP_MAX_V1,
    };
    use std::arch::aarch64::*;

    /// Whether the ARM path runs: the CPU has the SHA-512 instructions (the
    /// `sha3` feature covers SHA-512 and SHA-3) and
    /// `MTG_KERNEL_SHA512_FORCE_SCALAR` is not set. The first call that finds
    /// the path available checks it against `sha2` ([`self_check_v1`]).
    pub(super) fn available_v1() -> bool {
        use std::sync::OnceLock;
        static AVAILABLE: OnceLock<bool> = OnceLock::new();
        *AVAILABLE.get_or_init(|| {
            let available = std::env::var_os("MTG_KERNEL_SHA512_FORCE_SCALAR").is_none()
                && std::arch::is_aarch64_feature_detected!("sha3");
            if available {
                // SAFETY: SHA-512 instruction support was checked just above.
                unsafe { self_check_v1() };
            }
            available
        })
    }

    /// Hashes groups of every size, with the counter inside block 0 and
    /// across blocks 0 and 1, through the ARM path and through `sha2`, and
    /// panics on any difference. As for AVX-512, a test machine may lack the
    /// instructions and nothing downstream would notice a wrong digest, so
    /// every process checks the path once before first using it.
    ///
    /// # Safety
    ///
    /// The CPU must support the SHA-512 instructions (`sha3`).
    unsafe fn self_check_v1() {
        let body: [u8; 600] = std::array::from_fn(|index| (index * 131 + 89) as u8);
        let long_prefix = [0x5a_u8; 126];
        for prefix in [&b"observation-state"[..], &long_prefix[..]] {
            for count in 1..=SHARED_GROUP_MAX_V1 {
                let jobs: Vec<Sha512JobV1<'_>> = (0..count)
                    .map(|counter| Sha512JobV1::new(prefix, counter as u32, &body))
                    .collect();
                let mut digests = [[0u8; 64]; SHARED_GROUP_MAX_V1];
                // SAFETY: the caller guarantees SHA-512 instruction support.
                unsafe { sha512_group_v1(&jobs, 0, &mut digests[..count], None) };
                for (job, digest) in jobs.iter().zip(&digests) {
                    assert!(
                        *digest == sha512_job_scalar_v1(job),
                        "the ARM SHA-512 path differs from sha2 on this machine; \
                         MTG_KERNEL_SHA512_FORCE_SCALAR=1 keeps the sha2 path"
                    );
                }
            }
        }
    }

    /// Runs every job not marked in `grouped`, in the groups that
    /// [`super::found_groups_v1`] forms. Checkpoint lists, when requested,
    /// are prepared and indexed like `jobs`.
    ///
    /// # Safety
    ///
    /// The CPU must support the SHA-512 instructions (`sha3`).
    pub(super) unsafe fn sha512_found_groups_v1(
        jobs: &[Sha512JobV1<'_>],
        grouped: &[bool],
        out: &mut [[u8; 64]],
        mut checkpoints: Option<&mut Sha512CheckpointsV1>,
    ) {
        for group in super::found_groups_v1(jobs, grouped) {
            // SAFETY: the caller guarantees SHA-512 instruction support.
            unsafe {
                sha512_group_v1(
                    &jobs[group.clone()],
                    group.start,
                    &mut out[group.clone()],
                    checkpoints.as_deref_mut(),
                )
            };
        }
    }

    /// One group: jobs that share prefix, body and start block (checked by
    /// the caller with `shares_body_v1`), so their padded blocks are equal
    /// except where the counter lies. Records checkpoints for job `j` at
    /// index `first_index + j`, exactly as the scalar path does.
    #[target_feature(enable = "neon,sha3")]
    pub(super) unsafe fn sha512_group_v1(
        jobs: &[Sha512JobV1<'_>],
        first_index: usize,
        out: &mut [[u8; 64]],
        mut checkpoints: Option<&mut Sha512CheckpointsV1>,
    ) {
        let count = jobs.len();
        assert!((1..=SHARED_GROUP_MAX_V1).contains(&count));
        assert_eq!(out.len(), count);
        let lead = &jobs[0];
        let total = lead.block_count();
        let header_len = lead.header_len();
        let message_len = lead.message_len();
        // Blocks holding a counter byte differ per stream; a lone job has
        // nothing to differ from.
        let counter_blocks = if count > 1 {
            lead.prefix.len() / 128..(lead.prefix.len() + 3) / 128 + 1
        } else {
            0..0
        };
        let mut all_states = [[0u64; 8]; SHARED_GROUP_MAX_V1];
        let states = &mut all_states[..count];
        for (state, job) in states.iter_mut().zip(jobs) {
            // Without checkpoints a job at block 0 is a whole message, and
            // its start state is ignored, as in `scalar_job_v1`.
            *state = if job.start_block == 0 && checkpoints.is_none() {
                INITIAL_STATE_V1
            } else {
                job.start_state
            };
        }
        let every = checkpoints.as_deref().map(|checkpoints| checkpoints.every);
        let mut blocks = [[0u8; 128]; SHARED_GROUP_MAX_V1];
        let mut next = lead.start_block;
        while next < total {
            if counter_blocks.contains(&next) {
                // The lead's block, then a copy with its own counter bytes
                // for every other stream.
                let (first, rest) = blocks.split_at_mut(1);
                fill_block(lead, next, &mut first[0]);
                for (block, job) in rest.iter_mut().zip(&jobs[1..]) {
                    *block = first[0];
                    for (offset, byte) in job.counter.to_le_bytes().into_iter().enumerate() {
                        let position = lead.prefix.len() + offset;
                        if position / 128 == next {
                            block[position % 128] = byte;
                        }
                    }
                }
                compress_own(states, &blocks);
                next += 1;
            } else {
                // Shared blocks up to the next checkpoint, counter block or
                // end.
                let mut end = total;
                if let Some(every) = every {
                    end = end.min((next / every + 1) * every);
                }
                if next < counter_blocks.start {
                    end = end.min(counter_blocks.start);
                }
                let first_byte = next * 128;
                if first_byte >= header_len && first_byte + 128 <= message_len {
                    // Blocks inside the body are read in place.
                    end = end.min(next + (message_len - first_byte) / 128);
                    compress_shared(
                        states,
                        &lead.body[first_byte - header_len..end * 128 - header_len],
                    );
                } else {
                    fill_block(lead, next, &mut blocks[0]);
                    end = next + 1;
                    compress_shared(states, &blocks[0]);
                }
                next = end;
            }
            if let Some(checkpoints) = checkpoints.as_deref_mut() {
                for (offset, job) in jobs.iter().enumerate() {
                    checkpoints.record(first_index + offset, job, next, states[offset]);
                }
            }
        }
        for (digest, state) in out.iter_mut().zip(states.iter()) {
            *digest = digest_bytes_v1(state);
        }
    }

    /// Writes padded block `index` of `job` into `out`: the same bytes as
    /// `Sha512JobV1::block`, with slice copies instead of a loop per byte.
    fn fill_block(job: &Sha512JobV1<'_>, index: usize, out: &mut [u8; 128]) {
        let start = index * 128;
        let counter = job.counter.to_le_bytes();
        out.fill(0);
        // `offset` is the message offset of each part.
        let mut offset = 0;
        for part in [job.prefix, &counter[..], job.body] {
            let from = offset.max(start);
            let to = (offset + part.len()).min(start + 128);
            if from < to {
                out[from - start..to - start].copy_from_slice(&part[from - offset..to - offset]);
            }
            offset += part.len();
        }
        if (start..start + 128).contains(&offset) {
            out[offset - start] = 0x80;
        }
        if index + 1 == job.block_count() {
            out[112..].copy_from_slice(&(offset as u128 * 8).to_be_bytes());
        }
    }

    // How a group of each size splits into streams with the SHA-512
    // instructions and streams in scalar registers (at most two: each needs
    // eight general registers for its state), as measured best on an M3
    // Ultra (module notes). Counter blocks run every stream with the SHA-512
    // instructions: a scalar stream would also need a scalar schedule.

    /// Compresses the whole blocks in `data`, shared by every stream, into
    /// `states` (one per stream).
    #[target_feature(enable = "neon,sha3")]
    unsafe fn compress_shared(states: &mut [[u64; 8]], data: &[u8]) {
        match states.len() {
            1 => shared_blocks::<1, 0>(states, data),
            2 => shared_blocks::<2, 0>(states, data),
            3 => shared_blocks::<3, 0>(states, data),
            4 => shared_blocks::<3, 1>(states, data),
            5 => shared_blocks::<4, 1>(states, data),
            6 => shared_blocks::<4, 2>(states, data),
            7 => shared_blocks::<5, 2>(states, data),
            8 => shared_blocks::<6, 2>(states, data),
            _ => unreachable!("one to eight streams"),
        }
    }

    /// Compresses `blocks[j]` into `states[j]` for every stream `j`.
    #[target_feature(enable = "neon,sha3")]
    unsafe fn compress_own(states: &mut [[u64; 8]], blocks: &[[u8; 128]; SHARED_GROUP_MAX_V1]) {
        match states.len() {
            1 => own_blocks::<1>(states, blocks),
            2 => own_blocks::<2>(states, blocks),
            3 => own_blocks::<3>(states, blocks),
            4 => own_blocks::<4>(states, blocks),
            5 => own_blocks::<5>(states, blocks),
            6 => own_blocks::<6>(states, blocks),
            7 => own_blocks::<7>(states, blocks),
            8 => own_blocks::<8>(states, blocks),
            _ => unreachable!("one to eight streams"),
        }
    }

    /// `K + W` of one block for the 80 rounds, each pair of rounds swapped
    /// (round `t` at index `t ^ 1`), the order in which `SHA512H` takes them.
    type RoundWords = [u64; 80];

    /// The sixteen big-endian message words of `block`, two per vector.
    #[inline]
    #[target_feature(enable = "neon")]
    unsafe fn load_block(block: &[u8; 128]) -> [uint64x2_t; 8] {
        let mut w = [vdupq_n_u64(0); 8];
        for (slot, bytes) in w.iter_mut().zip(block.chunks_exact(16)) {
            // SAFETY: `bytes` holds the 16 bytes the load reads.
            *slot = vreinterpretq_u64_u8(vrev64q_u8(unsafe { vld1q_u8(bytes.as_ptr()) }));
        }
        w
    }

    /// Replaces the message words of pair `i` (of the window `w` of the last
    /// eight pairs) with those eight pairs later.
    #[inline]
    #[target_feature(enable = "neon,sha3")]
    unsafe fn schedule_step(w: &mut [uint64x2_t; 8], i: usize) {
        w[i] = vsha512su1q_u64(
            vsha512su0q_u64(w[i], w[(i + 1) & 7]),
            w[(i + 7) & 7],
            vextq_u64(w[(i + 4) & 7], w[(i + 5) & 7], 1),
        );
    }

    /// `K + W` for rounds `2 * pair` and `2 * pair + 1` from their message
    /// words `w`, swapped.
    #[inline]
    #[target_feature(enable = "neon")]
    unsafe fn plus_constants(w: uint64x2_t, pair: usize) -> uint64x2_t {
        let constants = &ROUND_CONSTANTS_V1[2 * pair..2 * pair + 2];
        // SAFETY: `constants` holds the two words the load reads.
        let sum = vaddq_u64(w, unsafe { vld1q_u64(constants.as_ptr()) });
        vextq_u64(sum, sum, 1)
    }

    /// The round words of one block. The loops have fixed bounds so that
    /// the window of eight vectors stays in registers.
    #[inline]
    #[target_feature(enable = "neon,sha3")]
    unsafe fn schedule(block: &[u8; 128]) -> RoundWords {
        let mut words = [0u64; 80];
        let mut w = load_block(block);
        for window in 0..5 {
            for i in 0..8 {
                if window > 0 {
                    schedule_step(&mut w, i);
                }
                let pair = 8 * window + i;
                let out = &mut words[2 * pair..2 * pair + 2];
                // SAFETY: `out` holds the two words the store writes.
                unsafe { vst1q_u64(out.as_mut_ptr(), plus_constants(w[i], pair)) };
            }
        }
        words
    }

    /// Two rounds of one SHA-instruction stream. Its state is four vectors
    /// `[a, b], [c, d], [e, f], [g, h]`; the literals name the vectors that
    /// currently hold `ab`, `cd`, `ef` and `gh` (they rotate every two
    /// rounds, as in the `sha2` crate's AArch64 code).
    macro_rules! sha_rounds {
        ($v:expr, $kw:expr, $ab:literal, $cd:literal, $ef:literal, $gh:literal) => {{
            let v = &mut $v;
            let sum = vaddq_u64($kw, v[$gh]);
            let x = vsha512hq_u64(
                sum,
                vextq_u64(v[$ef], v[$gh], 1),
                vextq_u64(v[$cd], v[$ef], 1),
            );
            v[$gh] = vsha512h2q_u64(x, v[$cd], v[$ab]);
            v[$cd] = vaddq_u64(v[$cd], x);
        }};
    }

    /// One round of one scalar stream. The literals name the state slots
    /// that currently hold `a` to `h`; the round writes only `d` (the next
    /// `e`) and `h` (the next `a`). `bc` carries `b ^ c` from round to round:
    /// `Maj(a, b, c) = b ^ ((a ^ b) & (b ^ c))`, and this round's `a ^ b` is
    /// the next round's `b ^ c`. `K + W` is added first, so that the late
    /// `Sigma1(e)` term comes last.
    macro_rules! scalar_round {
        ($v:expr, $bc:expr, $kw:expr, $a:literal, $b:literal, $c:literal, $d:literal,
         $e:literal, $f:literal, $g:literal, $h:literal) => {{
            let v = &mut $v;
            let hk = v[$h].wrapping_add($kw);
            let e = v[$e];
            let ch = (e & v[$f]) ^ (!e & v[$g]);
            let sigma1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let t1 = hk.wrapping_add(ch).wrapping_add(sigma1);
            let a = v[$a];
            let ab = a ^ v[$b];
            let maj = v[$b] ^ (ab & $bc);
            let sigma0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            $bc = ab;
            v[$d] = v[$d].wrapping_add(t1);
            v[$h] = t1.wrapping_add(maj).wrapping_add(sigma0);
        }};
    }

    /// The 80 rounds and the feed-forward of a shared block for `S`
    /// SHA-instruction streams and `C` scalar streams in one loop, so that
    /// the out-of-order core overlaps the integer work with the SHA-512
    /// unit's. (A loop of 16 rounds, as in `rounds_own`, measured 10% slower
    /// here.)
    #[inline]
    #[target_feature(enable = "neon,sha3")]
    unsafe fn rounds_shared<const S: usize, const C: usize>(
        sha: &mut [[uint64x2_t; 4]; S],
        scalar: &mut [[u64; 8]; C],
        words: &RoundWords,
    ) {
        let (sha_before, scalar_before) = (*sha, *scalar);
        let mut bc = scalar.map(|v| v[1] ^ v[2]);
        // Rounds `t` and `t + 1` of every stream. The scalar slots rotate by
        // one per round, the SHA vectors by one per two rounds.
        macro_rules! two_rounds {
            ($t:expr, [$($sha:literal),*], [$($first:literal),*], [$($second:literal),*]) => {{
                let t = $t;
                let pair = &words[t..t + 2];
                // SAFETY: `pair` holds the two words the load reads.
                let kw = unsafe { vld1q_u64(pair.as_ptr()) };
                for v in sha.iter_mut() {
                    sha_rounds!(*v, kw, $($sha),*);
                }
                for (v, bc) in scalar.iter_mut().zip(bc.iter_mut()) {
                    scalar_round!(*v, *bc, pair[1], $($first),*);
                    scalar_round!(*v, *bc, pair[0], $($second),*);
                }
            }};
        }
        for eight in 0..10 {
            let t = 8 * eight;
            two_rounds!(
                t,
                [0, 1, 2, 3],
                [0, 1, 2, 3, 4, 5, 6, 7],
                [7, 0, 1, 2, 3, 4, 5, 6]
            );
            two_rounds!(
                t + 2,
                [3, 0, 1, 2],
                [6, 7, 0, 1, 2, 3, 4, 5],
                [5, 6, 7, 0, 1, 2, 3, 4]
            );
            two_rounds!(
                t + 4,
                [2, 3, 0, 1],
                [4, 5, 6, 7, 0, 1, 2, 3],
                [3, 4, 5, 6, 7, 0, 1, 2]
            );
            two_rounds!(
                t + 6,
                [1, 2, 3, 0],
                [2, 3, 4, 5, 6, 7, 0, 1],
                [1, 2, 3, 4, 5, 6, 7, 0]
            );
        }
        add_states(sha, &sha_before);
        for (v, before) in scalar.iter_mut().zip(&scalar_before) {
            for (word, add) in v.iter_mut().zip(before) {
                *word = word.wrapping_add(*add);
            }
        }
    }

    /// The 80 rounds and the feed-forward of a block per stream for `S`
    /// SHA-instruction streams. `w[s]` holds stream `s`'s last eight pairs
    /// of message words; the schedule expands inside the loop of 16 rounds
    /// (eight pairs, so the window slots are fixed), which lets the
    /// out-of-order core overlap every stream's schedule with the rounds
    /// (measured 18% faster for six streams than the schedules first).
    #[inline]
    #[target_feature(enable = "neon,sha3")]
    unsafe fn rounds_own<const S: usize>(
        sha: &mut [[uint64x2_t; 4]; S],
        w: &mut [[uint64x2_t; 8]; S],
    ) {
        let sha_before = *sha;
        // Rounds `16 * window + 2q` and `+ 1` of every stream.
        macro_rules! two_rounds {
            ($window:expr, $q:literal, [$($sha:literal),*]) => {{
                for (v, w) in sha.iter_mut().zip(w.iter_mut()) {
                    if $window > 0 {
                        schedule_step(w, $q);
                    }
                    let kw = plus_constants(w[$q], 8 * $window + $q);
                    sha_rounds!(*v, kw, $($sha),*);
                }
            }};
        }
        for window in 0..5 {
            two_rounds!(window, 0, [0, 1, 2, 3]);
            two_rounds!(window, 1, [3, 0, 1, 2]);
            two_rounds!(window, 2, [2, 3, 0, 1]);
            two_rounds!(window, 3, [1, 2, 3, 0]);
            two_rounds!(window, 4, [0, 1, 2, 3]);
            two_rounds!(window, 5, [3, 0, 1, 2]);
            two_rounds!(window, 6, [2, 3, 0, 1]);
            two_rounds!(window, 7, [1, 2, 3, 0]);
        }
        add_states(sha, &sha_before);
    }

    /// The feed-forward of the SHA-instruction streams.
    #[inline]
    #[target_feature(enable = "neon")]
    unsafe fn add_states<const S: usize>(
        sha: &mut [[uint64x2_t; 4]; S],
        before: &[[uint64x2_t; 4]; S],
    ) {
        for (v, before) in sha.iter_mut().zip(before) {
            for (word, add) in v.iter_mut().zip(before) {
                *word = vaddq_u64(*word, *add);
            }
        }
    }

    /// Loads the first `S` states into SHA-instruction form and the next `C`
    /// as scalar states.
    #[inline]
    #[target_feature(enable = "neon")]
    unsafe fn load_states<const S: usize, const C: usize>(
        states: &[[u64; 8]],
    ) -> ([[uint64x2_t; 4]; S], [[u64; 8]; C]) {
        let mut sha = [[vdupq_n_u64(0); 4]; S];
        for (v, state) in sha.iter_mut().zip(states) {
            for (half, words) in v.iter_mut().zip(state.chunks_exact(2)) {
                // SAFETY: `words` holds the two words the load reads.
                *half = unsafe { vld1q_u64(words.as_ptr()) };
            }
        }
        let mut scalar = [[0u64; 8]; C];
        scalar.copy_from_slice(&states[S..S + C]);
        (sha, scalar)
    }

    #[inline]
    #[target_feature(enable = "neon")]
    unsafe fn store_states<const S: usize, const C: usize>(
        sha: &[[uint64x2_t; 4]; S],
        scalar: &[[u64; 8]; C],
        states: &mut [[u64; 8]],
    ) {
        for (v, state) in sha.iter().zip(states.iter_mut()) {
            for (half, words) in v.iter().zip(state.chunks_exact_mut(2)) {
                // SAFETY: `words` holds the two words the store writes.
                unsafe { vst1q_u64(words.as_mut_ptr(), *half) };
            }
        }
        states[S..S + C].copy_from_slice(scalar);
    }

    /// `compress_shared` for `S + C` streams: one schedule per block, then
    /// the rounds of every stream.
    #[target_feature(enable = "neon,sha3")]
    unsafe fn shared_blocks<const S: usize, const C: usize>(states: &mut [[u64; 8]], data: &[u8]) {
        assert_eq!(states.len(), S + C);
        let (mut sha, mut scalar) = load_states::<S, C>(states);
        for block in data.chunks_exact(128) {
            let words = schedule(block.try_into().expect("one block"));
            rounds_shared(&mut sha, &mut scalar, &words);
        }
        store_states(&sha, &scalar, states);
    }

    /// `compress_own` for `S` streams, all with the SHA-512 instructions.
    #[target_feature(enable = "neon,sha3")]
    unsafe fn own_blocks<const S: usize>(
        states: &mut [[u64; 8]],
        blocks: &[[u8; 128]; SHARED_GROUP_MAX_V1],
    ) {
        assert_eq!(states.len(), S);
        let (mut sha, _) = load_states::<S, 0>(states);
        let mut w = [[vdupq_n_u64(0); 8]; S];
        for (w, block) in w.iter_mut().zip(blocks) {
            *w = load_block(block);
        }
        rounds_own(&mut sha, &mut w);
        store_states(&sha, &[], states);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [Sha512ModeV1; 2] = [Sha512ModeV1::Scalar, Sha512ModeV1::Avx2];

    fn next(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = *state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    #[test]
    fn every_mode_matches_sha2_on_every_length_boundary() {
        let mut random = 0x5eed_u64;
        let body: Vec<u8> = (0..4_096).map(|_| next(&mut random) as u8).collect();
        let prefixes: [&[u8]; 3] = [b"observation-state", b"legal-action", b""];
        // Every body length 0..=600 (all padding boundaries for each prefix)
        // plus longer ones, mixed into groups of unequal lengths.
        let mut lengths: Vec<usize> = (0..=600).collect();
        lengths.extend([1_000, 2_047, 2_048, 2_049, 4_096]);
        for prefix in prefixes {
            let jobs: Vec<Sha512JobV1<'_>> = lengths
                .iter()
                .enumerate()
                .map(|(index, &len)| Sha512JobV1::new(prefix, (index % 7) as u32, &body[..len]))
                .collect();
            for mode in MODES {
                let mut actual = vec![[0u8; 64]; jobs.len()];
                sha512_jobs_with_mode_v1(mode, &jobs, &mut actual, None);
                for (job, digest) in jobs.iter().zip(&actual) {
                    assert_eq!(
                        *digest,
                        sha512_job_scalar_v1(job),
                        "{mode:?} len {}",
                        job.body.len()
                    );
                }
            }
        }
    }

    #[test]
    fn every_mode_handles_partial_groups() {
        let body = b"{\"semantic\":{\"action_kind\":\"pass\",\"actor\":\"self\"}}";
        for count in 0..=13 {
            let jobs: Vec<Sha512JobV1<'_>> = (0..count)
                .map(|counter| Sha512JobV1::new(b"legal-action", counter, body))
                .collect();
            for mode in MODES {
                let mut actual = vec![[0u8; 64]; jobs.len()];
                sha512_jobs_with_mode_v1(mode, &jobs, &mut actual, None);
                for (job, digest) in jobs.iter().zip(&actual) {
                    assert_eq!(*digest, sha512_job_scalar_v1(job), "{mode:?} count {count}");
                }
            }
        }
    }

    /// Checkpoints taken in one mode resume exactly in every mode, from every
    /// checkpoint, including jobs whose messages differ after the resume
    /// point.
    #[test]
    fn checkpoints_resume_exactly_in_every_mode() {
        let mut random = 0x0c0f_fee0_u64;
        let base: Vec<u8> = (0..3_000).map(|_| next(&mut random) as u8).collect();
        let mut variant = base.clone();
        variant[2_000] ^= 0x5a;
        variant.truncate(2_700);
        let prefix = b"observation-state";
        for record_mode in MODES {
            let jobs: Vec<Sha512JobV1<'_>> = (0..6)
                .map(|counter| Sha512JobV1::new(prefix, counter, &base))
                .collect();
            let mut digests = vec![[0u8; 64]; 6];
            let mut checkpoints = Sha512CheckpointsV1 {
                every: 2,
                states: Vec::new(),
            };
            sha512_jobs_with_mode_v1(record_mode, &jobs, &mut digests, Some(&mut checkpoints));
            let data_blocks = jobs[0].data_block_count();
            for (job, digest) in jobs.iter().zip(&digests) {
                assert_eq!(*digest, sha512_job_scalar_v1(job));
            }
            for states in &checkpoints.states {
                let expected: Vec<usize> = (1..=data_blocks / 2).map(|k| k * 2).collect();
                assert_eq!(
                    states.iter().map(|(blocks, _)| *blocks).collect::<Vec<_>>(),
                    expected
                );
            }
            for resume_mode in MODES {
                for checkpoint in 0..checkpoints.states[0].len() {
                    for body in [&base[..], &variant[..]] {
                        // The variant differs at body byte 2,000 (message
                        // byte 2,021, block 15), so only resumes after at
                        // most 15 blocks apply to it.
                        let blocks = checkpoints.states[0][checkpoint].0;
                        if body.len() != base.len() && blocks * 128 > 21 + 2_000 {
                            continue;
                        }
                        let resumed: Vec<Sha512JobV1<'_>> = (0..6)
                            .map(|counter| {
                                let (blocks, state) =
                                    checkpoints.states[counter as usize][checkpoint];
                                Sha512JobV1::new(prefix, counter, body).resumed(blocks, state)
                            })
                            .collect();
                        let mut actual = vec![[0u8; 64]; 6];
                        sha512_jobs_with_mode_v1(resume_mode, &resumed, &mut actual, None);
                        for (counter, digest) in actual.iter().enumerate() {
                            let fresh = Sha512JobV1::new(prefix, counter as u32, body);
                            assert_eq!(
                                *digest,
                                sha512_job_scalar_v1(&fresh),
                                "record {record_mode:?} resume {resume_mode:?} checkpoint {checkpoint}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn known_answer_matches_fips_vector() {
        // Every mode against sha2 on a message made only of the four counter
        // bytes ("abcd"), and sha2 itself against the FIPS 180-2 "abc" vector.
        let expected: [u8; 64] = Sha512::digest(b"abcd").into();
        let job = Sha512JobV1::new(b"", u32::from_le_bytes(*b"abcd"), b"");
        for mode in MODES {
            let jobs = [job; 6];
            let mut out = [[0u8; 64]; 6];
            sha512_jobs_with_mode_v1(mode, &jobs, &mut out, None);
            assert!(out.iter().all(|digest| *digest == expected), "{mode:?}");
        }
        let abc: [u8; 64] = Sha512::digest(b"abc").into();
        assert_eq!(abc[..4], [0xdd, 0xaf, 0x35, 0xa1]);
    }

    const TAILS: [SharedTailV1; 4] = [
        SharedTailV1::Scalar,
        SharedTailV1::Vector,
        SharedTailV1::Fused,
        SharedTailV1::Wide,
    ];

    #[test]
    fn checkpoint_lists_follow_jobs_across_reuse_and_regrouping() {
        let body = [0x47; 11 * 128];
        let full: [_; 6] = std::array::from_fn(|i| Sha512JobV1::new(b"state", i as u32, &body));
        let mut mixed = full;
        mixed[0] = full[0].resumed(11, [17; 8]);
        mixed[2].body = &body[..128];
        mixed[3] = full[3].resumed(3, [23; 8]);
        // The nonsharing pair goes through the compact remainder alongside
        // job zero. The two singleton groups stay at original indices 4 and 1.
        let groups = [4..5, 1..2, 2..4, 0..0];
        let together = [0..4, 4..6];
        for mode in MODES {
            for tail in TAILS {
                let mut stored = Sha512CheckpointsV1 {
                    every: 2,
                    states: (0..6).map(|_| Vec::with_capacity(7)).collect(),
                };
                let grouped = stored.states[1].as_ptr();
                let remainder = stored.states[3].as_ptr();
                for (jobs, ranges, every) in [
                    (&full[..], &together[..], 2),
                    (&mixed[..5], &groups[..], 2),
                    (&mixed[..5], &groups[..], 5),
                    (&[][..], &[][..], 1),
                    (&mixed[..5], &groups[..], 3),
                ] {
                    let mut fresh = Sha512CheckpointsV1 {
                        every,
                        states: vec![Vec::new(); jobs.len()],
                    };
                    let expected: Vec<_> = jobs
                        .iter()
                        .enumerate()
                        .map(|(i, job)| scalar_job_v1(i, job, Some(&mut fresh)))
                        .collect();
                    stored.every = every;
                    let mut actual = vec![[0; 64]; jobs.len()];
                    sha512_jobs_grouped_tail_v1(
                        mode,
                        tail,
                        jobs,
                        ranges,
                        &mut actual,
                        Some(&mut stored),
                    );
                    assert_eq!(actual, expected, "{mode:?} {tail:?} every {every}");
                    assert_eq!(stored.states, fresh.states);
                    for states in &stored.states {
                        assert!(states.capacity() <= 2 * states.len());
                    }
                    if every == 2 {
                        assert_eq!(stored.states[1].as_ptr(), grouped);
                        assert_eq!(stored.states[3].as_ptr(), remainder);
                        assert_eq!(stored.states[3].capacity(), 7);
                    }
                }
            }
        }
    }

    /// Whether `SharedTailV1::Wide` is the AVX-512 path on this machine.
    fn wide_is_avx512_v1() -> bool {
        #[cfg(target_arch = "x86_64")]
        {
            avx512_available_v1()
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            false
        }
    }

    /// Hashes `jobs` as one shared-schedule group in every mode and tail and
    /// checks every digest against the scalar `sha2` path on the same jobs.
    fn assert_group_matches_scalar(jobs: &[Sha512JobV1<'_>], label: &str) {
        let mut expected = vec![[0u8; 64]; jobs.len()];
        sha512_jobs_with_mode_v1(Sha512ModeV1::Scalar, jobs, &mut expected, None);
        for mode in MODES {
            for tail in TAILS {
                let mut actual = vec![[0u8; 64]; jobs.len()];
                sha512_jobs_grouped_tail_v1(
                    mode,
                    tail,
                    jobs,
                    std::slice::from_ref(&(0..jobs.len())),
                    &mut actual,
                    None,
                );
                assert_eq!(actual, expected, "{mode:?} {tail:?} {label}");
            }
        }
    }

    /// Every body length from 0 through four blocks and beyond (so every
    /// position of the 0x80 byte and the length field, including messages of
    /// 111, 112, 127 and 128 bytes), every group size, random counters, and
    /// prefixes that put the counter in block 0, across blocks 0 and 1, and
    /// in block 1.
    #[test]
    fn shared_groups_match_sha2_on_every_length_boundary() {
        let mut random = 0x5ca1_ab1e_u64;
        let body: Vec<u8> = (0..2_048).map(|_| next(&mut random) as u8).collect();
        let long_prefix: Vec<u8> = (0..200).map(|_| next(&mut random) as u8).collect();
        let prefixes: [&[u8]; 5] = [
            b"observation-state",
            b"legal-action",
            b"",
            &long_prefix[..125],
            &long_prefix,
        ];
        let mut lengths: Vec<usize> = (0..=4 * 128 + 64).collect();
        lengths.extend([1_000, 1_023, 1_024, 1_025, 2_048]);
        for prefix in prefixes {
            for &len in &lengths {
                for size in 1..=SHARED_GROUP_MAX_V1 {
                    let jobs: Vec<Sha512JobV1<'_>> = (0..size)
                        .map(|_| Sha512JobV1::new(prefix, next(&mut random) as u32, &body[..len]))
                        .collect();
                    assert_group_matches_scalar(
                        &jobs,
                        &format!("prefix {} len {len} size {size}", prefix.len()),
                    );
                    // The `Sha512` reference for fresh jobs, not only
                    // compress512.
                    let mut actual = vec![[0u8; 64]; size];
                    sha512_jobs_grouped_v1(
                        &jobs,
                        std::slice::from_ref(&(0..size)),
                        &mut actual,
                        None,
                    );
                    for (job, digest) in jobs.iter().zip(&actual) {
                        assert_eq!(*digest, sha512_job_scalar_v1(job));
                    }
                }
            }
        }
    }

    /// Resumes from arbitrary chaining states (one per stream) at every
    /// data-only block of several lengths, with the tensorizer's namespace.
    #[test]
    fn shared_groups_resume_from_arbitrary_states() {
        let mut random = 0x00de_cade_u64;
        let body: Vec<u8> = (0..3_000).map(|_| next(&mut random) as u8).collect();
        for len in [
            0, 90, 106, 107, 111, 112, 127, 128, 235, 236, 1_000, 2_999, 3_000,
        ] {
            let lead = Sha512JobV1::new(b"observation-state", 0, &body[..len]);
            for start in 0..=lead.data_block_count() {
                for size in 1..=SHARED_GROUP_MAX_V1 as u32 {
                    let jobs: Vec<Sha512JobV1<'_>> = (0..size)
                        .map(|counter| {
                            // A job at block 0 always starts from the IV
                            // (the scalar path ignores its start state).
                            let state: [u64; 8] = if start == 0 {
                                INITIAL_STATE_V1
                            } else {
                                std::array::from_fn(|_| next(&mut random))
                            };
                            Sha512JobV1::new(b"observation-state", counter, &body[..len])
                                .resumed(start, state)
                        })
                        .collect();
                    assert_group_matches_scalar(&jobs, &format!("len {len} start {start}"));
                }
            }
        }
    }

    /// Checkpoints recorded by the grouped path equal the scalar path's, for
    /// groups and the ungrouped jobs around them.
    #[test]
    fn shared_groups_record_the_same_checkpoints() {
        let mut random = 0x0b10_c0de_u64;
        let state_body: Vec<u8> = (0..30_000).map(|_| next(&mut random) as u8).collect();
        let other_body = state_body[..5_000].to_vec();
        let action = br#"{"semantic":{"action_kind":"pass"}}"#.repeat(40);
        for every in [1, 2, 8] {
            for start in [0, 8, 32] {
                let mut jobs = Vec::new();
                let mut groups = Vec::new();
                for body in [&state_body[..], &other_body[..]] {
                    groups.push(jobs.len()..jobs.len() + 6);
                    for counter in 0..6 {
                        let state: [u64; 8] = std::array::from_fn(|_| next(&mut random));
                        let job = Sha512JobV1::new(b"observation-state", counter, body);
                        jobs.push(if start == 0 {
                            job
                        } else {
                            job.resumed(start, state)
                        });
                    }
                    for counter in 0..6 {
                        jobs.push(Sha512JobV1::new(b"legal-action", counter, &action));
                    }
                }
                // Equal bytes at different addresses: not a shared group, so
                // these take the general path.
                groups.push(jobs.len()..jobs.len() + 2);
                jobs.push(Sha512JobV1::new(
                    b"observation-state",
                    0,
                    &state_body[..5_000],
                ));
                jobs.push(Sha512JobV1::new(b"observation-state", 1, &other_body));
                let mut expected = vec![[0u8; 64]; jobs.len()];
                let mut expected_checkpoints = Sha512CheckpointsV1 {
                    every,
                    states: Vec::new(),
                };
                sha512_jobs_with_mode_v1(
                    Sha512ModeV1::Scalar,
                    &jobs,
                    &mut expected,
                    Some(&mut expected_checkpoints),
                );
                assert!(expected_checkpoints.states[0].len() >= 3_000 / every / 128);
                for tail in TAILS {
                    let mut actual = vec![[0u8; 64]; jobs.len()];
                    let mut checkpoints = Sha512CheckpointsV1 {
                        every,
                        states: vec![vec![(0, [0; 8])]; 3],
                    };
                    sha512_jobs_grouped_tail_v1(
                        Sha512ModeV1::Avx2,
                        tail,
                        &jobs,
                        &groups,
                        &mut actual,
                        Some(&mut checkpoints),
                    );
                    assert_eq!(actual, expected, "every {every} start {start} {tail:?}");
                    assert!(
                        checkpoints.states == expected_checkpoints.states,
                        "every {every} start {start} {tail:?}"
                    );
                }
            }
        }
    }

    /// Throughput of the six-counter state shape (one body of
    /// `MTG_KERNEL_SHA512_BENCH_BYTES`, default 30,000) through `sha2`, the
    /// multi-buffer path and the shared-schedule group (both tails), fresh
    /// and resumed after eight blocks (a prefix-cache hit). Prints ns per
    /// block per stream; trials alternate paths and the minimum is kept.
    #[test]
    #[ignore = "timing probe: run explicitly"]
    fn shared_schedule_throughput_probe_v1() {
        let bytes: usize = std::env::var("MTG_KERNEL_SHA512_BENCH_BYTES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(30_000);
        let mut random = 11_u64;
        let body: Vec<u8> = (0..bytes).map(|_| next(&mut random) as u8).collect();
        let fresh: Vec<Sha512JobV1<'_>> = (0..6)
            .map(|counter| Sha512JobV1::new(b"observation-state", counter, &body))
            .collect();
        let resumed: Vec<Sha512JobV1<'_>> = fresh
            .iter()
            .map(|job| {
                let state: [u64; 8] = std::array::from_fn(|_| next(&mut random));
                job.resumed(8, state)
            })
            .collect();
        let threads: usize = std::env::var("MTG_KERNEL_SHA512_BENCH_THREADS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(1);
        let repetitions = 400;
        let trials = 7;
        for (shape, jobs) in [("fresh", &fresh), ("resumed8", &resumed)] {
            let block_streams =
                (jobs.iter().map(|job| job.remaining_blocks()).sum::<usize>() * repetitions) as f64;
            let hash_repeatedly = |path: usize| {
                let mut out = vec![[0u8; 64]; 6];
                for _ in 0..repetitions {
                    let jobs = std::hint::black_box(&jobs[..]);
                    match path {
                        0 => sha512_jobs_with_mode_v1(Sha512ModeV1::Scalar, jobs, &mut out, None),
                        1 => sha512_jobs_with_mode_v1(Sha512ModeV1::Avx2, jobs, &mut out, None),
                        _ => sha512_jobs_grouped_tail_v1(
                            Sha512ModeV1::Avx2,
                            TAILS[path - 2],
                            jobs,
                            std::slice::from_ref(&(0..6)),
                            &mut out,
                            None,
                        ),
                    }
                    std::hint::black_box(&out);
                }
            };
            // Every thread hashes the same jobs; the time is per thread's
            // block-stream.
            let run = |path: usize| -> f64 {
                let barrier = std::sync::Barrier::new(threads);
                let start = std::time::Instant::now();
                std::thread::scope(|scope| {
                    for _ in 0..threads {
                        scope.spawn(|| {
                            barrier.wait();
                            hash_repeatedly(path);
                        });
                    }
                });
                start.elapsed().as_nanos() as f64 / block_streams
            };
            let mut best = [f64::INFINITY; 6];
            for _ in 0..trials {
                for (path, slot) in best.iter_mut().enumerate() {
                    *slot = slot.min(run(path));
                }
            }
            let [sha2, multi, scalar_tail, vector_tail, fused_tail, wide] = best;
            println!(
                "sha512 shared-schedule {shape} body={bytes} threads={threads} ns/block-stream: \
                 sha2={sha2:.2} multi_buffer={multi:.2} scalar_tail={scalar_tail:.2} \
                 vector_tail={vector_tail:.2} fused_tail={fused_tail:.2} wide={wide:.2} \
                 (avx512={}) speedup vs multi_buffer: scalar_tail={:.3} vector_tail={:.3} \
                 fused_tail={:.3} wide={:.3}; wide vs fused_tail={:.3}",
                wide_is_avx512_v1(),
                multi / scalar_tail,
                multi / vector_tail,
                multi / fused_tail,
                multi / wide,
                fused_tail / wide
            );
        }
    }

    /// The grouped path against `Sha512` for every body length from 0 to 400
    /// bytes and some long ones, prefix lengths 1 to 140 (the counter in
    /// block 0, across blocks 0 and 1, and in block 1), and group sizes 1 to
    /// 8, with each group named by the caller and found without a name.
    #[test]
    fn grouped_path_matches_sha2_across_counter_positions() {
        let mut random = 0x0c07_e45a_u64;
        let body: Vec<u8> = (0..30_000).map(|_| next(&mut random) as u8).collect();
        let prefix_bytes: Vec<u8> = (0..140).map(|_| next(&mut random) as u8).collect();
        let mut cases = Vec::new();
        for body_len in 0..=400 {
            for prefix_len in [1, 17, 108, 123, 124, 125, 126, 127, 128, 140] {
                cases.push((prefix_len, body_len));
            }
        }
        for prefix_len in 1..=140 {
            for body_len in [0, 1, 90, 107, 108, 111, 112, 128, 236, 1_000, 4_097, 30_000] {
                cases.push((prefix_len, body_len));
            }
        }
        for (index, &(prefix_len, body_len)) in cases.iter().enumerate() {
            let size = index % SHARED_GROUP_MAX_V1 + 1;
            let prefix = &prefix_bytes[..prefix_len];
            let jobs: Vec<Sha512JobV1<'_>> = (0..size)
                .map(|_| Sha512JobV1::new(prefix, next(&mut random) as u32, &body[..body_len]))
                .collect();
            let expected: Vec<[u8; 64]> = jobs.iter().map(sha512_job_scalar_v1).collect();
            let named = 0..size;
            for groups in [std::slice::from_ref(&named), &[]] {
                let mut actual = vec![[0u8; 64]; size];
                sha512_jobs_grouped_v1(&jobs, groups, &mut actual, None);
                assert_eq!(
                    actual,
                    expected,
                    "prefix {prefix_len} body {body_len} size {size} named {}",
                    !groups.is_empty()
                );
            }
        }
    }

    /// Start blocks above zero with arbitrary start states, and checkpoints
    /// every 1, 2, 3 and 8 blocks, against the scalar `sha2` path, for every
    /// group size, named and found, with the counter in block 0, across
    /// blocks 0 and 1, and in block 1.
    #[test]
    fn grouped_path_resumes_and_records_checkpoints_like_sha2() {
        let mut random = 0x5eed_c0de_u64;
        let body: Vec<u8> = (0..3_000).map(|_| next(&mut random) as u8).collect();
        let prefix_bytes: Vec<u8> = (0..140).map(|_| next(&mut random) as u8).collect();
        for prefix_len in [17, 126, 127, 140] {
            let prefix = &prefix_bytes[..prefix_len];
            for body_len in [0, 200, 1_000, 3_000] {
                let body = &body[..body_len];
                let data_blocks = Sha512JobV1::new(prefix, 0, body).data_block_count();
                let mut starts = vec![0, 1, 2, 3, data_blocks];
                starts.retain(|&start| start <= data_blocks);
                starts.dedup();
                for start in starts {
                    for size in 1..=SHARED_GROUP_MAX_V1 {
                        let jobs: Vec<Sha512JobV1<'_>> = (0..size)
                            .map(|_| {
                                // A job at block 0 always starts from the IV.
                                let state: [u64; 8] = if start == 0 {
                                    INITIAL_STATE_V1
                                } else {
                                    std::array::from_fn(|_| next(&mut random))
                                };
                                Sha512JobV1::new(prefix, next(&mut random) as u32, body)
                                    .resumed(start, state)
                            })
                            .collect();
                        for every in [1, 2, 3, 8] {
                            let mut expected = vec![[0u8; 64]; size];
                            let mut expected_checkpoints = Sha512CheckpointsV1 {
                                every,
                                states: Vec::new(),
                            };
                            sha512_jobs_with_mode_v1(
                                Sha512ModeV1::Scalar,
                                &jobs,
                                &mut expected,
                                Some(&mut expected_checkpoints),
                            );
                            let named = 0..size;
                            for groups in [std::slice::from_ref(&named), &[]] {
                                let label = format!(
                                    "prefix {prefix_len} body {body_len} start {start} \
                                     size {size} every {every} named {}",
                                    !groups.is_empty()
                                );
                                let mut actual = vec![[0u8; 64]; size];
                                let mut checkpoints = Sha512CheckpointsV1 {
                                    every,
                                    states: vec![vec![(0, [0; 8])]; 2],
                                };
                                sha512_jobs_grouped_v1(
                                    &jobs,
                                    groups,
                                    &mut actual,
                                    Some(&mut checkpoints),
                                );
                                assert_eq!(actual, expected, "{label}");
                                assert!(
                                    checkpoints.states == expected_checkpoints.states,
                                    "{label}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// Runs of neighbours outside the named groups that share a body form
    /// groups of at most eight (long runs split evenly); anything that
    /// differs in prefix bytes, body address, body length or start block
    /// stands alone.
    #[test]
    fn found_groups_follow_runs_of_shared_bodies() {
        let body = [7u8; 300];
        let copy = body;
        let action = |counter| Sha512JobV1::new(b"legal-action", counter, &body);
        let mut jobs = vec![
            action(0),
            action(1),
            action(2),
            Sha512JobV1::new(b"legal-action", 3, &copy),
            action(4),
            action(5),
            Sha512JobV1::new(b"legal-action", 6, &body[..299]),
            action(7).resumed(1, [1; 8]),
            Sha512JobV1::new(b"legal-actioN", 8, &body),
        ];
        jobs.extend((0..27).map(action));
        // Job 8 differs only in its prefix, so the 27 jobs after it form one
        // run, split into groups of 6, 7, 7 and 7.
        let mut grouped = vec![false; jobs.len()];
        grouped[5] = true;
        assert_eq!(
            found_groups_v1(&jobs, &grouped),
            [
                0..3,
                3..4,
                4..5,
                6..7,
                7..8,
                8..9,
                9..15,
                15..22,
                22..29,
                29..36
            ]
        );
        assert!(found_groups_v1(&[], &[]).is_empty());
    }

    /// One call with named groups (one of them not sharing a body), groups
    /// found without a name, lone jobs and a resumed group, with checkpoints
    /// every three blocks, against the scalar `sha2` path and `Sha512`.
    #[test]
    fn grouped_path_mixes_named_found_and_lone_jobs() {
        let mut random = 0x00f0_07ed_u64;
        let state_body: Vec<u8> = (0..5_000).map(|_| next(&mut random) as u8).collect();
        let action_a: Vec<u8> = (0..300).map(|_| next(&mut random) as u8).collect();
        let action_b: Vec<u8> = (0..420).map(|_| next(&mut random) as u8).collect();
        let mut jobs = Vec::new();
        let mut groups = Vec::new();
        // Named: six state messages.
        groups.push(jobs.len()..jobs.len() + 6);
        jobs.extend((0..6).map(|c| Sha512JobV1::new(b"observation-state", c, &state_body)));
        // Found: two actions of six messages each, then a lone job.
        jobs.extend((0..6).map(|c| Sha512JobV1::new(b"legal-action", c, &action_a)));
        jobs.extend((0..6).map(|c| Sha512JobV1::new(b"legal-action", c, &action_b)));
        jobs.push(Sha512JobV1::new(b"other", 9, &action_b[..77]));
        // Named but not sharing a body: these two take the general path.
        groups.push(jobs.len()..jobs.len() + 2);
        jobs.push(Sha512JobV1::new(b"legal-action", 0, &action_a[..299]));
        jobs.push(Sha512JobV1::new(b"legal-action", 1, &action_a[..298]));
        // Named: one job, and eight resumed messages.
        groups.push(jobs.len()..jobs.len() + 1);
        jobs.push(Sha512JobV1::new(b"legal-action", 5, &action_b));
        groups.push(jobs.len()..jobs.len() + 8);
        for counter in 0..8 {
            let state: [u64; 8] = std::array::from_fn(|_| next(&mut random));
            jobs.push(
                Sha512JobV1::new(b"observation-state", counter, &state_body).resumed(9, state),
            );
        }
        // Found: the same action again after the named groups.
        jobs.extend((6..9).map(|c| Sha512JobV1::new(b"legal-action", c, &action_a)));
        let mut expected = vec![[0u8; 64]; jobs.len()];
        let mut expected_checkpoints = Sha512CheckpointsV1 {
            every: 3,
            states: Vec::new(),
        };
        sha512_jobs_with_mode_v1(
            Sha512ModeV1::Scalar,
            &jobs,
            &mut expected,
            Some(&mut expected_checkpoints),
        );
        for (job, digest) in jobs.iter().zip(&expected) {
            if job.start_block == 0 {
                assert_eq!(*digest, sha512_job_scalar_v1(job));
            }
        }
        for mode in MODES {
            for tail in TAILS {
                let mut actual = vec![[0u8; 64]; jobs.len()];
                let mut checkpoints = Sha512CheckpointsV1 {
                    every: 3,
                    states: Vec::new(),
                };
                sha512_jobs_grouped_tail_v1(
                    mode,
                    tail,
                    &jobs,
                    &groups,
                    &mut actual,
                    Some(&mut checkpoints),
                );
                assert_eq!(actual, expected, "{mode:?} {tail:?}");
                assert!(
                    checkpoints.states == expected_checkpoints.states,
                    "{mode:?} {tail:?}"
                );
            }
        }
    }

    /// A start state given for block 0 counts only with checkpoints, exactly
    /// as in the scalar path. (The x86 vector paths use it in both cases. No
    /// caller resumes at block 0: every checkpoint lies after a block.)
    #[cfg(target_arch = "aarch64")]
    #[test]
    fn arm_path_treats_a_start_state_at_block_zero_like_sha2() {
        let mut random = 0x0b10_c000_u64;
        let body: Vec<u8> = (0..700).map(|_| next(&mut random) as u8).collect();
        for len in [0, 90, 300, 700] {
            for size in 1..=SHARED_GROUP_MAX_V1 {
                let jobs: Vec<Sha512JobV1<'_>> = (0..size)
                    .map(|counter| {
                        let state: [u64; 8] = std::array::from_fn(|_| next(&mut random));
                        Sha512JobV1::new(b"", counter as u32, &body[..len]).resumed(0, state)
                    })
                    .collect();
                assert_group_matches_scalar(&jobs, &format!("len {len} size {size}"));
                let hash = |mode| {
                    let mut out = vec![[0u8; 64]; size];
                    let mut checkpoints = Sha512CheckpointsV1 {
                        every: 2,
                        states: Vec::new(),
                    };
                    sha512_jobs_with_mode_v1(mode, &jobs, &mut out, Some(&mut checkpoints));
                    (out, checkpoints.states)
                };
                assert!(
                    hash(Sha512ModeV1::Avx2) == hash(Sha512ModeV1::Scalar),
                    "len {len} size {size} with checkpoints"
                );
            }
        }
    }

    /// The ARM path must run (and pass its self check) on Apple silicon, and
    /// wherever `MTG_CI_REQUIRE_ARM_SHA512` is set. Otherwise the tests above
    /// would only compare `sha2` with itself.
    #[cfg(target_arch = "aarch64")]
    #[test]
    fn arm_path_runs_where_it_must() {
        let apple = cfg!(target_os = "macos")
            && std::env::var_os("MTG_KERNEL_SHA512_FORCE_SCALAR").is_none();
        if apple || std::env::var_os("MTG_CI_REQUIRE_ARM_SHA512").is_some() {
            assert!(arm::available_v1());
        }
    }

    /// Throughput of six-counter groups of 2, 3, 4, 8, 40 and 160 blocks
    /// (counter in block 0) and of 3 blocks with a 126-byte prefix (counter
    /// across blocks 0 and 1), through `sha2` one message after the other
    /// (the scalar mode) and through `sha512_jobs_grouped_v1`. Prints ns per
    /// block per stream; trials alternate paths and the minimum of seven is
    /// kept.
    #[test]
    #[ignore = "timing probe: run explicitly"]
    fn grouped_block_count_throughput_probe_v1() {
        let mut random = 13_u64;
        let bytes: Vec<u8> = (0..160 * 128).map(|_| next(&mut random) as u8).collect();
        let long_prefix = [0x5a_u8; 126];
        let mut shapes: Vec<(&[u8], usize)> = [2, 3, 4, 8, 40, 160]
            .map(|blocks| (&b"observation-state"[..], blocks))
            .to_vec();
        shapes.push((&long_prefix[..], 3));
        for (prefix, blocks) in shapes {
            // The longest body that still fits `blocks` padded blocks.
            let body = &bytes[..blocks * 128 - prefix.len() - 4 - 17];
            let jobs: Vec<Sha512JobV1<'_>> = (0..6)
                .map(|counter| Sha512JobV1::new(prefix, counter, body))
                .collect();
            assert_eq!(jobs[0].block_count(), blocks);
            let repetitions = 200_000 / blocks;
            let named = 0..6;
            let run = |grouped: bool| -> f64 {
                let mut out = vec![[0u8; 64]; 6];
                let start = std::time::Instant::now();
                for _ in 0..repetitions {
                    let jobs = std::hint::black_box(&jobs[..]);
                    if grouped {
                        sha512_jobs_grouped_v1(jobs, std::slice::from_ref(&named), &mut out, None);
                    } else {
                        sha512_jobs_with_mode_v1(Sha512ModeV1::Scalar, jobs, &mut out, None);
                    }
                    std::hint::black_box(&out);
                }
                start.elapsed().as_nanos() as f64 / (repetitions * blocks * 6) as f64
            };
            let mut best = [f64::INFINITY; 2];
            for _ in 0..7 {
                best[0] = best[0].min(run(false));
                best[1] = best[1].min(run(true));
            }
            println!(
                "sha512 six-counter prefix={} blocks={blocks} ns/block-stream: sha2={:.1} \
                 grouped={:.1} speedup={:.2}",
                prefix.len(),
                best[0],
                best[1],
                best[0] / best[1]
            );
        }
    }

    /// Throughput of each mode on the tensorizer's state shape: six counters
    /// over one body of `MTG_KERNEL_SHA512_BENCH_BYTES` (default 21,544, the
    /// D5 corpus mean state JSON), on `MTG_KERNEL_SHA512_BENCH_THREADS`
    /// threads at once.
    #[test]
    #[ignore = "timing probe: run explicitly"]
    fn multi_buffer_throughput_probe_v1() {
        let bytes: usize = std::env::var("MTG_KERNEL_SHA512_BENCH_BYTES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(21_544);
        let mut random = 7_u64;
        let body: Vec<u8> = (0..bytes).map(|_| next(&mut random) as u8).collect();
        let jobs: Vec<Sha512JobV1<'_>> = (0..6)
            .map(|counter| Sha512JobV1::new(b"observation-state", counter, &body))
            .collect();
        let threads: usize = std::env::var("MTG_KERNEL_SHA512_BENCH_THREADS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(1);
        let rounds = 2_000;
        let timed = |mode: Sha512ModeV1| -> f64 {
            let barrier = std::sync::Barrier::new(threads);
            let start = std::time::Instant::now();
            std::thread::scope(|scope| {
                for _ in 0..threads {
                    scope.spawn(|| {
                        let mut out = vec![[0u8; 64]; 6];
                        barrier.wait();
                        for _ in 0..rounds {
                            sha512_jobs_with_mode_v1(
                                mode,
                                std::hint::black_box(&jobs),
                                &mut out,
                                None,
                            );
                            std::hint::black_box(&out);
                        }
                    });
                }
            });
            start.elapsed().as_nanos() as f64 / rounds as f64 / 1_000.0
        };
        let scalar = timed(Sha512ModeV1::Scalar);
        let avx2 = timed(Sha512ModeV1::Avx2);
        println!(
            "sha512 six-counter body={bytes} threads={threads} scalar_us={scalar:.2} \
             avx2_us={avx2:.2} avx2_speedup={:.2}",
            scalar / avx2
        );
    }
}
