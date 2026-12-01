// Resident-update helpers for the batched arithmetic-v2 learner (E4 M1).
// A separate program from batched_v2.cu, so the learner program and its
// hashes are unchanged. No floating-point arithmetic: integer witnesses only.

typedef unsigned int u32;
typedef unsigned long long u64;

// splitmix64's finalizer.
__device__ __forceinline__ u64 m1_mix(u64 z) {
    z += 0x9E3779B97F4A7C15ull;
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
    return z ^ (z >> 31);
}

// Order-independent 64-bit witness of n words: the wrapping sum over i of
// mix(salt ^ (i << 32 | bits[i])). Integer addition is exact, so the
// reduction order cannot change the result.
extern "C" __global__ void m1_witness(const u32* bits, u64 n, u64 salt, u64* out) {
    u64 acc = 0;
    const u64 stride = (u64)gridDim.x * blockDim.x;
    for (u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x; i < n; i += stride) {
        acc += m1_mix(salt ^ ((i << 32) | (u64)bits[i]));
    }
    for (int offset = 16; offset > 0; offset >>= 1) {
        acc += __shfl_down_sync(0xffffffffu, acc, offset);
    }
    if ((threadIdx.x & 31u) == 0u) {
        atomicAdd(out, acc);
    }
}

// Fault cases (test builds): a device trap, which leaves the context with a
// sticky error that the next synchronization reports.
extern "C" __global__ void m1_trap() { __trap(); }
