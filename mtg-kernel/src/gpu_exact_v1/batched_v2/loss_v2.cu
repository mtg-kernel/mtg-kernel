// The device loss of the batched arithmetic-v2 learner (E4 M1, loss
// placement): per row, the log-softmax, the pass's loss-root coefficients
// and Torch's LogSoftmaxBackward, op for op as the host loss
// (batched_gpu_step_v1.rs host_loss_v2, selected_log_softmax_math_v1) under
// portable math. expf, logf and scalbnf are libm 0.2.16's (FreeBSD msun),
// ported with explicit round-to-nearest intrinsics. One thread per row, one
// writer per element, no atomics. A separate program from batched_v2.cu.

typedef unsigned int u32;
typedef unsigned long long u64;

__device__ __forceinline__ float m1_add(float a, float b) { return __fadd_rn(a, b); }
__device__ __forceinline__ float m1_sub(float a, float b) { return __fsub_rn(a, b); }
__device__ __forceinline__ float m1_mul(float a, float b) { return __fmul_rn(a, b); }
__device__ __forceinline__ float m1_div(float a, float b) { return __fdiv_rn(a, b); }
__device__ __forceinline__ float m1_bits(u32 b) { return __uint_as_float(b); }
__device__ __forceinline__ u32 m1_u32(float f) { return __float_as_uint(f); }

// libm generic scalbn for f32.
__device__ float m1_scalbnf(float x, int n) {
    const float exp_max = m1_bits(0x7f000000u);      // 2^127
    const float mul = m1_mul(m1_bits(0x00800000u), m1_bits(0x4b800000u));  // 2^-126 * 2^24
    if (n > 127) {
        x = m1_mul(x, exp_max);
        n -= 127;
        if (n > 127) {
            x = m1_mul(x, exp_max);
            n -= 127;
            if (n > 127) n = 127;
        }
    } else if (n < -126) {
        x = m1_mul(x, mul);
        n += 102;
        if (n < -126) {
            x = m1_mul(x, mul);
            n += 102;
            if (n < -126) n = -126;
        }
    }
    return m1_mul(x, m1_bits((u32)(127 + n) << 23));
}

// libm expf (msun e_expf.c).
__device__ float m1_expf(float x) {
    const float LN2_HI = m1_bits(0x3f317200u);
    const float LN2_LO = m1_bits(0x35bfbe8eu);
    const float INV_LN2 = m1_bits(0x3fb8aa3bu);
    const float P1 = m1_bits(0x3e2aaa8fu);
    const float P2 = m1_bits(0xbb355215u);
    const float x1p127 = m1_bits(0x7f000000u);
    u32 hx = m1_u32(x);
    const int sign = (int)(hx >> 31);
    hx &= 0x7fffffffu;
    if (hx >= 0x42aeac50u) {
        if (hx > 0x7f800000u) return x;
        if (hx >= 0x42b17218u && !sign) return m1_mul(x, x1p127);
        if (sign && hx >= 0x42cff1b5u) return 0.0f;
    }
    int k;
    float hi, lo;
    if (hx > 0x3eb17218u) {
        if (hx > 0x3f851592u) {
            const float half = sign ? -0.5f : 0.5f;
            k = __float2int_rz(m1_add(m1_mul(INV_LN2, x), half));
        } else {
            k = 1 - sign - sign;
        }
        const float kf = __int2float_rn(k);
        hi = m1_sub(x, m1_mul(kf, LN2_HI));
        lo = m1_mul(kf, LN2_LO);
        x = m1_sub(hi, lo);
    } else if (hx > 0x39000000u) {
        k = 0;
        hi = x;
        lo = 0.0f;
    } else {
        return m1_add(1.0f, x);
    }
    const float xx = m1_mul(x, x);
    const float c = m1_sub(x, m1_mul(xx, m1_add(P1, m1_mul(xx, P2))));
    const float y = m1_add(1.0f, m1_add(m1_sub(m1_div(m1_mul(x, c), m1_sub(2.0f, c)), lo), hi));
    return k == 0 ? y : m1_scalbnf(y, k);
}

// libm logf (msun e_logf.c).
__device__ float m1_logf(float x) {
    const float LN2_HI = m1_bits(0x3f317180u);
    const float LN2_LO = m1_bits(0x3717f7d1u);
    const float LG1 = m1_bits(0x3f2aaaaau);
    const float LG2 = m1_bits(0x3eccce13u);
    const float LG3 = m1_bits(0x3e91e9eeu);
    const float LG4 = m1_bits(0x3e789e26u);
    const float x1p25 = m1_bits(0x4c000000u);
    u32 ix = m1_u32(x);
    int k = 0;
    if (ix < 0x00800000u || (ix >> 31) != 0) {
        if ((ix << 1) == 0) return m1_div(-1.0f, m1_mul(x, x));
        if ((ix >> 31) != 0) return m1_div(m1_sub(x, x), 0.0f);
        k -= 25;
        x = m1_mul(x, x1p25);
        ix = m1_u32(x);
    } else if (ix >= 0x7f800000u) {
        return x;
    } else if (ix == 0x3f800000u) {
        return 0.0f;
    }
    ix += 0x3f800000u - 0x3f3504f3u;
    k += (int)(ix >> 23) - 0x7f;
    ix = (ix & 0x007fffffu) + 0x3f3504f3u;
    x = m1_bits(ix);
    const float f = m1_sub(x, 1.0f);
    const float s = m1_div(f, m1_add(2.0f, f));
    const float z = m1_mul(s, s);
    const float w = m1_mul(z, z);
    const float t1 = m1_mul(w, m1_add(LG2, m1_mul(w, LG4)));
    const float t2 = m1_mul(z, m1_add(LG1, m1_mul(w, LG3)));
    const float r = m1_add(t2, t1);
    const float hfsq = m1_mul(m1_mul(0.5f, f), f);
    const float dk = __int2float_rn(k);
    return m1_add(m1_add(m1_sub(m1_add(m1_mul(s, m1_add(hfsq, r)), m1_mul(dk, LN2_LO)), hfsq), f),
                  m1_mul(dk, LN2_HI));
}

__device__ __forceinline__ bool m1_finite(float v) { return (m1_u32(v) & 0x7f800000u) != 0x7f800000u; }

// Status per row: 0 ok, 1 non-finite forward, 2 selected out of range,
// 3 non-finite log-probability. The host reads statuses in visiting order.
extern "C" __global__ void m1_loss(const float* logits, const float* values, const u32* bad, const int* act_off,
                                   u64 rows, u64 first_row, const int* sel, const float* djoint,
                                   const float* target, const u32* dv_on, float vc, float group_count,
                                   float* dlogits, float* dvalues, float* sel_logp, u32* status) {
    const u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= rows) return;
    const u64 row = first_row + i;
    const int a0 = act_off[i], a1 = act_off[i + 1];
    const int n = a1 - a0;
    const int s = sel[row];
    if (bad[i] != 0u) { status[i] = 1u; return; }
    if (s < 0 || s >= n) { status[i] = 2u; return; }
    // fold(-inf, f32::max): keep the accumulator unless the logit is greater.
    float maximum = m1_bits(0xff800000u);
    for (int a = a0; a < a1; ++a) {
        const float l = logits[a];
        if (l > maximum) maximum = l;
    }
    float sum = 0.0f;
    for (int a = a0; a < a1; ++a) sum = m1_add(sum, m1_expf(m1_sub(logits[a], maximum)));
    const float log_sum = m1_logf(sum);
    bool finite = true;
    for (int a = a0; a < a1; ++a) finite = finite && m1_finite(m1_sub(m1_sub(logits[a], maximum), log_sum));
    if (!finite) { status[i] = 3u; return; }
    const float d = djoint[row];
    const float grad_sum = m1_add(0.0f, d);
    for (int a = a0; a < a1; ++a) {
        const float lp = m1_sub(m1_sub(logits[a], maximum), log_sum);
        const float g = (a - a0 == s) ? d : 0.0f;
        dlogits[a] = m1_sub(g, m1_mul(m1_expf(lp), grad_sum));
    }
    sel_logp[i] = m1_sub(m1_sub(logits[a0 + s], maximum), log_sum);
    dvalues[i] = dv_on[row] ? m1_mul(m1_div(vc, group_count), m1_mul(2.0f, m1_sub(values[i], target[row]))) : 0.0f;
    status[i] = 0u;
}

__device__ __forceinline__ u64 m1_mix_loss(u64 z) {
    z += 0x9E3779B97F4A7C15ull;
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
    return z ^ (z >> 31);
}

// Exhaustive check of the ports: the order-independent witness over inputs
// first..first+count of expf (func 0) or logf (func 1), compared on the host
// with libm's own outputs.
extern "C" __global__ void m1_math_witness(int func, u64 first, u64 count, u64* out) {
    u64 acc = 0;
    const u64 stride = (u64)gridDim.x * blockDim.x;
    for (u64 j = (u64)blockIdx.x * blockDim.x + threadIdx.x; j < count; j += stride) {
        const u64 i = first + j;
        const float x = m1_bits((u32)i);
        const float y = func == 0 ? m1_expf(x) : m1_logf(x);
        // NaN payloads are platform conventions (x86 and CUDA differ for
        // 0/0); the loss never produces one from finite logits. Canonical.
        u32 yb = m1_u32(y);
        if ((yb & 0x7fffffffu) > 0x7f800000u) yb = 0x7fc00000u;
        acc += m1_mix_loss((i << 32) | (u64)yb);
    }
    for (int offset = 16; offset > 0; offset >>= 1) acc += __shfl_down_sync(0xffffffffu, acc, offset);
    if ((threadIdx.x & 31u) == 0u) atomicAdd(out, acc);
}
