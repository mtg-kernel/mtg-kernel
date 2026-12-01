// Batched strict arithmetic-v2 learner kernels (E4 M0): forward with its tape,
// per-layer backward, per-leaf parameter-gradient chains, the level-wise tree,
// the sparse card-embedding tree and Adam, for whole chunks of 2^m leaves of
// 64 substeps. Ported from the E4 probe's strict arm (speed-eng/e4/e4probe.cu).
//
// Compiled by NVRTC with --fmad=false --ftz=false --prec-div=true
// --prec-sqrt=true and -DHD=<64|128> -DEMB_DIM=<16|32>. Every floating-point
// operation is an explicit round-to-nearest intrinsic, so no compiler setting
// can contract or reassociate it. Every output element has exactly one writer
// and computes its value as one sequential chain in the CPU v2 order
// (docs: CPU-V2-ORDER-SPEC.md). There are no floating-point atomics; the only
// atomics are integer OR/ADD/MIN on failure flags and proof counters.
//
// Parameter layout (device only; the host permutes at the boundary): layer L
// at off[L], weight [k][o] (input-major), bias as row k == K; the card
// embedding [token][EMB] follows the 16 layers.

typedef unsigned int u32;
typedef unsigned long long u64;
typedef long long i64;

#ifndef HD
#error "HD (hidden width) must be defined"
#endif
#ifndef EMB_DIM
#error "EMB_DIM (card embedding width) must be defined"
#endif
#define EMB EMB_DIM
#define GROUPS 20
#define LEAF 64
#define MAXCL 512
#define DW_OT (HD < 128 ? HD : 128)
static_assert(HD % 64 == 0, "hidden width must be a multiple of the 64-wide tile");
static_assert(HD % DW_OT == 0 && DW_OT % 64 == 0, "dW o-tile");

// ------------------------------------------------------------- arithmetic
__device__ __forceinline__ float f_add(float a, float b) { return __fadd_rn(a, b); }
__device__ __forceinline__ float f_sub(float a, float b) { return __fsub_rn(a, b); }
__device__ __forceinline__ float f_mul(float a, float b) { return __fmul_rn(a, b); }
__device__ __forceinline__ float f_div(float a, float b) { return __fdiv_rn(a, b); }
__device__ __forceinline__ float f_sqrt(float a) { return __fsqrt_rn(a); }
__device__ __forceinline__ double d_add(double a, double b) { return __dadd_rn(a, b); }
__device__ __forceinline__ double d_sub(double a, double b) { return __dsub_rn(a, b); }
__device__ __forceinline__ double d_mul(double a, double b) { return __dmul_rn(a, b); }
__device__ __forceinline__ double d_div(double a, double b) { return __ddiv_rn(a, b); }
__device__ __forceinline__ float bits_f(u32 u) { return __uint_as_float(u); }
__device__ __forceinline__ u32 f_bits(float f) { return __float_as_uint(f); }
__device__ __forceinline__ double bits_d(i64 u) { return __longlong_as_double(u); }
__device__ __forceinline__ float d_to_f(double d) { return __double2float_rn(d); }
__device__ __forceinline__ bool nonfinite(float f) { return (f_bits(f) & 0x7f800000u) == 0x7f800000u; }

// training_math portable tanh (deterministic_math_v1::tanh_f32_v1): binary64
// Horner, one rounding to binary32. Every operation explicitly rounded.
__device__ float tanh_portable(float x) {
    const u32 bits = f_bits(x);
    const u32 ax = bits & 0x7fffffffu;
    if (ax > 0x7f800000u) return bits_f(0x7fc00000u);
    if (ax <= 0x39800000u) return x;
    if (ax >= 0x41102cb4u) return bits_f((bits & 0x80000000u) | 0x3f800000u);
    const double t = d_mul(2.0, (double)bits_f(ax));
    const double q = d_mul(t, bits_d(0x3ff71547652b82feLL));
    int k = (int)q;  // q > 0: truncation toward zero
    if (d_sub(q, (double)k) >= 0.5) ++k;
    const double r = d_sub(t, d_mul((double)k, bits_d(0x3fe62e42fefa39efLL)));
    double v = bits_d(0x3f2a01a01a01a01aLL);
    v = d_add(d_mul(v, r), bits_d(0x3f56c16c16c16c17LL));
    v = d_add(d_mul(v, r), bits_d(0x3f81111111111111LL));
    v = d_add(d_mul(v, r), bits_d(0x3fa5555555555555LL));
    v = d_add(d_mul(v, r), bits_d(0x3fc5555555555555LL));
    v = d_add(d_mul(v, r), 0.5);
    const double residual = d_mul(d_add(d_mul(v, r), 1.0), r);
    const double scale = bits_d((i64)(k + 1023) << 52);
    const double em1 = d_add(d_sub(scale, 1.0), d_mul(scale, residual));
    const float y = d_to_f(d_div(em1, d_add(em1, 2.0)));
    return bits_f(f_bits(y) | (bits & 0x80000000u));
}

// ------------------------------------------------- fast exact tanh
// From the lead-approved fast exact tanh (speed-eng/e4/tanh/tanh_fast.cu, sha
// 2e58bec8..., as integrated in e4probe.cu sha 1f1c9647...): identical bits to
// tanh_portable for all 2^32 inputs. A float-float fast path built from
// explicit-FMA error-free transforms, with a binary64 fallback whenever the
// binary32 rounding is not provably determined. The host checks every
// constant against its binary64 source, and the device proves fast ==
// reference over all 2^32 inputs before the first update.
#define K_C7H 0x39500d01u
#define K_C6H 0x3ab60b61u
#define K_C6L 0xae13e93fu
#define K_C5H 0x3c088889u
#define K_C5L 0xafeeeeefu
#define K_C4H 0x3d2aaaabu
#define K_C4L 0xb0aaaaabu
#define K_C3H 0x3e2aaaabu
#define K_C3L 0xb1aaaaabu
#define K_2INVLN2 0x4038aa3bu
#define K_LA 0x3f317200u
#define K_LB 0x35bfbe80u
#define K_LC 0x2be7bc00u
#define K_MAGIC 0x4b400000u
#define K_KTOL 0x3effffe0u
#define K_MARGIN ((u32)(127 - 42) << 23)
#define BAND_LO 0x39800001u
#define BAND_N (0x41102cb4u - 0x39800001u)
#define FC(b) __uint_as_float(b)

__device__ __forceinline__ void hstep(float r, float& S, float& L, float ch, float cl) {
    const float Sn = __fmaf_rn(r, S, ch);
    const float E = __fmaf_rn(r, S, __fsub_rn(ch, Sn));
    L = __fmaf_rn(r, L, __fadd_rn(E, cl));
    S = Sn;
}
__device__ __forceinline__ void hstep_exact_c(float r, float& S, float& L, float c) {
    const float Sn = __fmaf_rn(r, S, c);
    const float E = __fmaf_rn(r, S, __fsub_rn(c, Sn));
    L = __fmaf_rn(r, L, E);
    S = Sn;
}

// Band core: ax in (2^-12, 0x41102cb4). amb/rnd are the two fallback reasons.
__device__ __forceinline__ float fast_band(float ax, bool& amb, bool& rnd) {
    const float t = __fadd_rn(ax, ax);
    const float km = __fmaf_rn(ax, FC(K_2INVLN2), FC(K_MAGIC));
    const float kf = __fsub_rn(km, FC(K_MAGIC));
    const float fr = __fmaf_rn(ax, FC(K_2INVLN2), -kf);
    amb = fabsf(fr) > FC(K_KTOL);
    const float u = __fmaf_rn(-kf, FC(K_LA), t);
    const float w = __fmul_rn(kf, FC(K_LB));
    const float rh = __fsub_rn(u, w);
    const float rl = __fmaf_rn(-kf, FC(K_LC), __fsub_rn(__fsub_rn(u, rh), w));
    float S = __fmaf_rn(rh, FC(K_C7H), FC(K_C6H));
    float L = __fadd_rn(__fmaf_rn(rh, FC(K_C7H), __fsub_rn(FC(K_C6H), S)), FC(K_C6L));
    hstep(rh, S, L, FC(K_C5H), FC(K_C5L));
    hstep(rh, S, L, FC(K_C4H), FC(K_C4L));
    hstep(rh, S, L, FC(K_C3H), FC(K_C3L));
    hstep_exact_c(rh, S, L, 0.5f);
    hstep_exact_c(rh, S, L, 1.0f);
    const float Ph = __fmul_rn(rh, S);
    float Pl = __fmaf_rn(rh, L, __fmaf_rn(rh, S, -Ph));
    Pl = __fadd_rn(Pl, __fmaf_rn(rl, Ph, rl));
    const float sc = __uint_as_float((__float_as_uint(km) + 127u) << 23);
    const float a = __fsub_rn(sc, 1.0f);
    const float bh = __fmul_rn(sc, Ph), bl = __fmul_rn(sc, Pl);
    const float Nh = __fadd_rn(a, bh);
    const float Nl = __fadd_rn(__fadd_rn(__fsub_rn(a, Nh), bh), bl);
    const float mx = fmaxf(Nh, 2.0f), mn = fminf(Nh, 2.0f);
    const float Dh = __fadd_rn(mx, mn);
    const float Dl = __fadd_rn(__fadd_rn(__fsub_rn(mx, Dh), mn), Nl);
    const float rc = __frcp_rn(Dh);
    const float yh = __fmul_rn(Nh, rc);
    const float R = __fadd_rn(__fmaf_rn(-yh, Dh, Nh), __fmaf_rn(-yh, Dl, Nl));
    const float yl = __fmul_rn(R, rc);
    const float B = __fmul_rn(yh, FC(K_MARGIN));
    const float c1 = __fadd_rn(yh, __fsub_rn(yl, B));
    const float c2 = __fadd_rn(yh, __fadd_rn(yl, B));
    rnd = c1 != c2;
    return c2;
}

__device__ __noinline__ u32 tanh_fallback_bits(u32 bits) {
    return f_bits(tanh_portable(bits_f(bits)));
}

__device__ __forceinline__ float tanh_fast_exact(float x) {
    const u32 bits = __float_as_uint(x);
    const u32 axb = bits & 0x7fffffffu;
    const u32 sign = bits & 0x80000000u;
    bool amb, rnd;
    const float c = fast_band(__uint_as_float(axb), amb, rnd);
    const bool band = (axb - BAND_LO) < BAND_N;
    u32 out = axb > 0x7f800000u ? 0x7fc00000u : axb <= 0x39800000u ? bits : sign | 0x3f800000u;
    if (band) out = __float_as_uint(c) | sign;
    if (band && (amb || rnd)) out = tanh_fallback_bits(bits);
    return __uint_as_float(out);
}

// act: 0 identity, 1 binary64 portable tanh, 3 fast exact tanh (same bits).
__device__ __forceinline__ float activate(float x, int act) {
    return act == 1 ? tanh_portable(x) : act == 3 ? tanh_fast_exact(x) : x;
}

// The fast path against the binary64 reference on [first, first + count).
extern "C" __global__ void b2_tanh_proof(u32 first, u32 count, u32* mismatches, u32* first_bad) {
    const u64 stride = (u64)gridDim.x * blockDim.x;
    for (u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x; i < count; i += stride) {
        const u32 bits = first + (u32)i;
        const u32 fast = f_bits(tanh_fast_exact(bits_f(bits)));
        const u32 reference = f_bits(tanh_portable(bits_f(bits)));
        if (fast != reference) {
            atomicAdd(mismatches, 1u);
            atomicMin(first_bad, bits);
        }
    }
}

// ------------------------------------------------------------- gathers
// X[r][dcol + c] = src[map ? map[r] : r][c]: pure copies.
extern "C" __global__ void b2_gather(float* X, int ldX, int dcol, const float* src, int ldS, const int* map, int len,
                                     int rows) {
    const u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= (u64)rows * len) return;
    const int r = (int)(i / len), c = (int)(i % len);
    const int sr = map ? map[r] : r;
    X[(u64)r * ldX + dcol + c] = src[(u64)sr * ldS + c];
}

// ------------------------------------------------------------- forward
// Y[r][o] = act(B[o] + X[r][0]*W[0][o] + ... + X[r][K-1]*W[K-1][o]), k ascending,
// every product added. 64x64 tile, 4x4 outputs per thread. A non-finite
// pre-activation flags its substep (rowSub maps a row to its chunk substep).
extern "C" __global__ void __launch_bounds__(256) b2_fwd_tile(const float* __restrict__ X, int rows, int K,
                                                              const float* __restrict__ W,
                                                              const float* __restrict__ B, float* __restrict__ Y,
                                                              int act, const int* __restrict__ rowSub,
                                                              u32* __restrict__ bad) {
    __shared__ float xs[16][65];
    __shared__ float ws[16][64];
    const int tid = threadIdx.x, tx = tid & 15, ty = tid >> 4;
    const int r0 = blockIdx.x * 64, c0 = blockIdx.y * 64;
    float acc[4][4];
#pragma unroll
    for (int j = 0; j < 4; ++j) {
        const float b = B[c0 + tx + 16 * j];
#pragma unroll
        for (int i = 0; i < 4; ++i) acc[i][j] = b;
    }
    for (int k0 = 0; k0 < K; k0 += 16) {
        const int klen = min(16, K - k0);
        for (int e = tid; e < 1024; e += 256) {
            const int r = e >> 4, kk = e & 15, gr = r0 + r;
            xs[kk][r] = (gr < rows && kk < klen) ? X[(u64)gr * K + k0 + kk] : 0.0f;
            const int wk = e >> 6, wc = e & 63;
            ws[wk][wc] = wk < klen ? W[(u64)(k0 + wk) * HD + c0 + wc] : 0.0f;
        }
        __syncthreads();
        if (klen == 16) {
#pragma unroll
            for (int kk = 0; kk < 16; ++kk) {
                float xv[4], wv[4];
#pragma unroll
                for (int i = 0; i < 4; ++i) xv[i] = xs[kk][ty + 16 * i];
#pragma unroll
                for (int j = 0; j < 4; ++j) wv[j] = ws[kk][tx + 16 * j];
#pragma unroll
                for (int i = 0; i < 4; ++i)
#pragma unroll
                    for (int j = 0; j < 4; ++j) acc[i][j] = f_add(acc[i][j], f_mul(xv[i], wv[j]));
            }
        } else {
            for (int kk = 0; kk < klen; ++kk) {
                float xv[4], wv[4];
#pragma unroll
                for (int i = 0; i < 4; ++i) xv[i] = xs[kk][ty + 16 * i];
#pragma unroll
                for (int j = 0; j < 4; ++j) wv[j] = ws[kk][tx + 16 * j];
#pragma unroll
                for (int i = 0; i < 4; ++i)
#pragma unroll
                    for (int j = 0; j < 4; ++j) acc[i][j] = f_add(acc[i][j], f_mul(xv[i], wv[j]));
            }
        }
        __syncthreads();
    }
#pragma unroll
    for (int i = 0; i < 4; ++i) {
        const int r = r0 + ty + 16 * i;
        if (r < rows) {
            bool flag = false;
#pragma unroll
            for (int j = 0; j < 4; ++j) {
                flag |= nonfinite(acc[i][j]);
                Y[(u64)r * HD + c0 + tx + 16 * j] = activate(acc[i][j], act);
            }
            if (flag) atomicOr(&bad[rowSub ? rowSub[r] : r], 1u);
        }
    }
}

// One output column (N = 1): y[r] = b + X[r][0]*w[0] + ... + X[r][K-1]*w[K-1].
extern "C" __global__ void b2_fwd_col(const float* X, int rows, int K, const float* w, const float* b, float* y,
                                      const int* rowSub, u32* bad) {
    const int r = blockIdx.x * blockDim.x + threadIdx.x;
    if (r >= rows) return;
    float acc = b[0];
    for (int k = 0; k < K; ++k) acc = f_add(acc, f_mul(X[(u64)r * K + k], w[k]));
    y[r] = acc;
    if (nonfinite(acc)) atomicOr(&bad[rowSub ? rowSub[r] : r], 1u);
}

// ------------------------------------------------------------- backward
// dZ = dY * (1 - Y*Y) after tanh; dZ = dY otherwise (N = 1 heads).
extern "C" __global__ void b2_dz(const float* dY, int ldY, const float* Y, float* dZ, int rows, int N, int tanh_) {
    const u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= (u64)rows * N) return;
    const u64 r = i / N;
    const int o = (int)(i % N);
    const float d = dY[r * ldY + o];
    if (tanh_) {
        const float y = Y[i];
        dZ[i] = f_mul(d, f_sub(1.0f, f_mul(y, y)));
    } else {
        dZ[i] = d;
    }
}

// dX[r][k - kbeg] = +0 + dZ[r][0]*W[k][0] + ... + dZ[r][HD-1]*W[k][HD-1], o ascending, k in [kbeg, K).
extern "C" __global__ void __launch_bounds__(256) b2_dx_tile(const float* __restrict__ dZ, int rows,
                                                             const float* __restrict__ W, int K, int kbeg,
                                                             float* __restrict__ dX) {
    __shared__ float dzs[16][65];
    __shared__ float wts[16][65];
    const int tid = threadIdx.x, tx = tid & 15, ty = tid >> 4;
    const int r0 = blockIdx.x * 64, k0 = kbeg + blockIdx.y * 64;
    const int ldX = K - kbeg;
    float acc[4][4];
#pragma unroll
    for (int i = 0; i < 4; ++i)
#pragma unroll
        for (int j = 0; j < 4; ++j) acc[i][j] = 0.0f;
    for (int o0 = 0; o0 < HD; o0 += 16) {
        for (int e = tid; e < 1024; e += 256) {
            const int a = e >> 4, oo = e & 15;
            const int gr = r0 + a, gk = k0 + a;
            dzs[oo][a] = gr < rows ? dZ[(u64)gr * HD + o0 + oo] : 0.0f;
            wts[oo][a] = gk < K ? W[(u64)gk * HD + o0 + oo] : 0.0f;
        }
        __syncthreads();
#pragma unroll
        for (int oo = 0; oo < 16; ++oo) {
            float dv[4], wv[4];
#pragma unroll
            for (int i = 0; i < 4; ++i) dv[i] = dzs[oo][ty + 16 * i];
#pragma unroll
            for (int j = 0; j < 4; ++j) wv[j] = wts[oo][tx + 16 * j];
#pragma unroll
            for (int i = 0; i < 4; ++i)
#pragma unroll
                for (int j = 0; j < 4; ++j) acc[i][j] = f_add(acc[i][j], f_mul(dv[i], wv[j]));
        }
        __syncthreads();
    }
#pragma unroll
    for (int i = 0; i < 4; ++i) {
        const int r = r0 + ty + 16 * i;
        if (r >= rows) continue;
#pragma unroll
        for (int j = 0; j < 4; ++j) {
            const int k = k0 + tx + 16 * j;
            if (k < K) dX[(u64)r * ldX + (k - kbeg)] = acc[i][j];
        }
    }
}

// N = 1 heads: dX[r][k] = +0 + dz[r] * w[k] (w already offset to kbeg).
extern "C" __global__ void b2_dx_col(const float* dz, int rows, const float* w, int K, float* dX) {
    const u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= (u64)rows * K) return;
    dX[i] = f_add(0.0f, f_mul(dz[i / K], w[i % K]));
}

// Per-leaf weight partials: partial[l][off + k*HD + o] = +0 + sum over the
// leaf's rows, in order, of dZ[r][o] * X[r][k]. One block per (64 k, DW_OT o,
// leaf); tiling decides only which thread owns an element.
extern "C" __global__ void __launch_bounds__(256) b2_dw_leaf_tile(const float* __restrict__ X, int K,
                                                                  const float* __restrict__ dZ,
                                                                  const int* __restrict__ leafStart, u64 dw,
                                                                  u64 off, float* __restrict__ partial) {
    const int QN = DW_OT / 16;
    __shared__ float xs[16][64];
    __shared__ float dzs[16][DW_OT];
    const int tid = threadIdx.x, tx = tid & 15, ty = tid >> 4;
    const int l = blockIdx.y, kt0 = blockIdx.x * 64, oz = blockIdx.z * DW_OT;
    const int rs = leafStart[l], re = leafStart[l + 1];
    float acc[4][DW_OT / 16];
#pragma unroll
    for (int i = 0; i < 4; ++i)
#pragma unroll
        for (int q = 0; q < QN; ++q) acc[i][q] = 0.0f;
    for (int rt = rs; rt < re; rt += 16) {
        const int rlen = min(16, re - rt);
        for (int e = tid; e < 16 * 64; e += 256) {
            const int rr = e >> 6, cc = e & 63, k = kt0 + cc;
            xs[rr][cc] = (rr < rlen && k < K) ? X[(u64)(rt + rr) * K + k] : 0.0f;
        }
        for (int e = tid; e < 16 * DW_OT; e += 256) {
            const int rr = e / DW_OT, cc = e % DW_OT;
            dzs[rr][cc] = rr < rlen ? dZ[(u64)(rt + rr) * HD + oz + cc] : 0.0f;
        }
        __syncthreads();
        if (rlen == 16) {
#pragma unroll
            for (int rr = 0; rr < 16; ++rr) {
                float xv[4], dv[DW_OT / 16];
#pragma unroll
                for (int i = 0; i < 4; ++i) xv[i] = xs[rr][ty + 16 * i];
#pragma unroll
                for (int q = 0; q < QN; ++q) dv[q] = dzs[rr][tx + 16 * q];
#pragma unroll
                for (int i = 0; i < 4; ++i)
#pragma unroll
                    for (int q = 0; q < QN; ++q) acc[i][q] = f_add(acc[i][q], f_mul(dv[q], xv[i]));
            }
        } else {
            for (int rr = 0; rr < rlen; ++rr) {
                float xv[4], dv[DW_OT / 16];
#pragma unroll
                for (int i = 0; i < 4; ++i) xv[i] = xs[rr][ty + 16 * i];
#pragma unroll
                for (int q = 0; q < QN; ++q) dv[q] = dzs[rr][tx + 16 * q];
#pragma unroll
                for (int i = 0; i < 4; ++i)
#pragma unroll
                    for (int q = 0; q < QN; ++q) acc[i][q] = f_add(acc[i][q], f_mul(dv[q], xv[i]));
            }
        }
        __syncthreads();
    }
#pragma unroll
    for (int i = 0; i < 4; ++i) {
        const int k = kt0 + ty + 16 * i;
        if (k >= K) continue;
#pragma unroll
        for (int q = 0; q < QN; ++q) partial[(u64)l * dw + off + (u64)k * HD + oz + tx + 16 * q] = acc[i][q];
    }
}

// Bias row (k == K) of an N = HD layer: +0, then dZ[r][o] for the leaf's rows in order.
extern "C" __global__ void b2_dw_bias_leaf(const float* dZ, const int* leafStart, int L, int K, u64 dw, u64 off,
                                           float* partial) {
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= L * HD) return;
    const int l = i / HD, o = i % HD;
    float acc = 0.0f;
    for (int r = leafStart[l]; r < leafStart[l + 1]; ++r) acc = f_add(acc, dZ[(u64)r * HD + o]);
    partial[(u64)l * dw + off + (u64)K * HD + o] = acc;
}

// N = 1 leaf partials. The scorer's output bias visits each substep's rows in reverse.
extern "C" __global__ void b2_dw_leaf_col(const float* X, int K, const float* dz, const int* leafStart, int L, u64 dw,
                                          u64 off, float* partial, int reverse, const int* rowOff, int S) {
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= L * (K + 1)) return;
    const int l = i / (K + 1), k = i % (K + 1);
    const int rs = leafStart[l], re = leafStart[l + 1];
    float acc = 0.0f;
    if (k < K) {
        for (int r = rs; r < re; ++r) acc = f_add(acc, f_mul(dz[r], X[(u64)r * K + k]));
    } else if (!reverse) {
        for (int r = rs; r < re; ++r) acc = f_add(acc, dz[r]);
    } else {
        const int s1 = min(LEAF * l + LEAF, S);
        for (int s = LEAF * l; s < s1; ++s)
            for (int r = rowOff[s + 1] - 1; r >= rowOff[s]; --r) acc = f_add(acc, dz[r]);
    }
    partial[(u64)l * dw + off + k] = acc;
}

// Level-wise pairwise tree over `count` nodes `stride` apart, odd last node
// carried unchanged; node 0 holds the root. One writer per element.
extern "C" __global__ void b2_tree(float* p, u64 width, int count, u64 stride) {
    const u64 e = (u64)blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= width) return;
    for (int s = 1; s < count; s *= 2)
        for (int l = 0; l + s < count; l += 2 * s) p[(u64)l * stride + e] = f_add(p[(u64)l * stride + e], p[(u64)(l + s) * stride + e]);
}

// One level of b2_tree (qualification mode: the host reads every level).
extern "C" __global__ void b2_tree_level(float* p, u64 width, int count, u64 stride, int s) {
    const u64 e = (u64)blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= width) return;
    for (int l = 0; l + s < count; l += 2 * s) p[(u64)l * stride + e] = f_add(p[(u64)l * stride + e], p[(u64)(l + s) * stride + e]);
}

// Ordered segment sums. For destination d and column c:
//   out[row(d)][col(d) + c] = (init ? init[row(d)][c] : +0)
//                             + src[entry row][entry col + c] for each entry in starts[d]..starts[d+1], in order
//                             (+ post[d][c] when post is given),
// with row(d) = rowMap ? rowMap[d] : d / dpr and col(d) = ocol + (rowMap ? 0 : (d % dpr) * width).
// An entry e is list ? list[j] : j; its row is e >> shift and its column adds
// altCol when (e & ((1 << shift) - 1)) is nonzero.
extern "C" __global__ void b2_segsum(float* out, int ldO, int ocol, int dpr, const int* rowMap, const int* starts,
                                     const int* list, int shift, int altCol, const float* src, int ldS, int scol,
                                     const float* init, int ldI, const float* post, int nDest, int width) {
    const u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= (u64)nDest * width) return;
    const int d = (int)(i / width), c = (int)(i % width);
    const u64 orow = rowMap ? (u64)rowMap[d] : (u64)(d / dpr);
    const int oc = ocol + (rowMap ? 0 : (d % dpr) * width) + c;
    float acc = init ? init[orow * ldI + c] : 0.0f;
    const int mask = (1 << shift) - 1;
    for (int j = starts[d]; j < starts[d + 1]; ++j) {
        const int e = list ? list[j] : j;
        const int row = e >> shift;
        const int col = scol + ((e & mask) ? altCol : 0) + c;
        acc = f_add(acc, src[(u64)row * ldS + col]);
    }
    if (post) acc = f_add(acc, post[(u64)d * width + c]);
    out[orow * ldO + oc] = acc;
}

// The group slot of state1's input gradient for each object (a copy).
extern "C" __global__ void b2_group_grad(float* out, const float* dX6, const int* subOfObj, const int* group, int NO) {
    const u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= (u64)NO * HD) return;
    const u64 o = i / HD;
    out[i] = dX6[(u64)subOfObj[o] * (GROUPS * HD) + group[o] * HD + (i % HD)];
}

// d_edge_h[e] = d_edge_pooled[src(e)] + d_edge_pooled[tgt(e)] (node1 dX, pooled half).
extern "C" __global__ void b2_edge_dh(float* out, const float* dX4, const int* esrc, const int* etgt, int NE) {
    const u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= (u64)NE * HD) return;
    const u64 e = i / HD;
    const int c = (int)(i % HD);
    out[i] = f_add(dX4[(u64)esrc[e] * 2 * HD + HD + c], dX4[(u64)etgt[e] * 2 * HD + HD + c]);
}

// Per touched token: the level-wise tree over the chunk's leaves, a leaf that
// holds no row of the token being +0 (equal to carrying, since no sum that
// started at +0 is -0 under gradual underflow). Writes the token's chunk root row.
extern "C" __global__ void b2_emb_tree(const float* segVal, const int* segLeaf, const int* tokSeg, const int* tokId,
                                       int ntok, int chunkLeaves, float* out) {
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= ntok * EMB) return;
    const int t = i / EMB, d = i % EMB;
    const int base = tokSeg[t];
    int n = tokSeg[t + 1] - base;
    float vals[MAXCL];
    int idx[MAXCL];
    for (int j = 0; j < n; ++j) {
        vals[j] = segVal[(u64)(base + j) * EMB + d];
        idx[j] = segLeaf[base + j];
    }
    int count = chunkLeaves;
    while (count > 1) {
        int m = 0, j = 0;
        while (j < n) {
            const int p = idx[j] >> 1;
            float v;
            if ((idx[j] & 1) == 0) {
                const float left = vals[j++];
                if (j < n && idx[j] == 2 * p + 1) v = f_add(left, vals[j++]);
                else v = (2 * p + 1 < count) ? f_add(left, 0.0f) : left;
            } else {
                v = f_add(0.0f, vals[j++]);
            }
            vals[m] = v;
            idx[m] = p;
            ++m;
        }
        n = m;
        count = (count + 1) >> 1;
    }
    out[(u64)tokId[t] * EMB + d] = n ? vals[0] : 0.0f;
}

// Adam into separate candidate buffers (arithmetic_v2.cu update_adam, op for
// op): the anchor index takes the anchor bits with m = v = +0; an exact +0
// (rest, announcement, m, v) quadruple keeps its bits; every other element
// takes the dense arithmetic with the host's step size and sqrt(bias
// correction 2).
extern "C" __global__ void b2_adam(const float* theta, const float* m, const float* v, float* theta2, float* m2,
                                   float* v2, const float* rest, const float* ann, u64 size, int has_ann, float scale,
                                   float beta1, float beta2, float eps, float step_size, float c2, u64 anchor,
                                   u32 anchor_bits) {
    const u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= size) return;
    if (i == anchor) {
        theta2[i] = bits_f(anchor_bits);
        m2[i] = 0.0f;
        v2[i] = 0.0f;
        return;
    }
    const float r = rest[i];
    const float a = has_ann ? ann[i] : 0.0f;
    const float mi = m[i], vi = v[i];
    if ((f_bits(r) | f_bits(a) | f_bits(mi) | f_bits(vi)) == 0u) {
        theta2[i] = theta[i];
        m2[i] = mi;
        v2[i] = vi;
        return;
    }
    const float g1 = has_ann ? f_add(r, f_mul(scale, a)) : r;
    const float g2 = has_ann ? f_add(r, a) : r;
    const float first = f_add(mi, f_mul(f_sub(g1, mi), f_sub(1.0f, beta1)));
    const float second = f_add(f_mul(vi, beta2), f_mul(f_mul(g2, g2), f_sub(1.0f, beta2)));
    const float denom = f_add(f_div(f_sqrt(second), c2), eps);
    theta2[i] = f_add(theta[i], f_div(f_mul(-step_size, first), denom));
    m2[i] = first;
    v2[i] = second;
}
