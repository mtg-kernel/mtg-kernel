// Input rows follow the CPU visitation order. Each block row owns one leaf.
extern "C" __global__ void linear_leaves(const float* x, const float* dy,
    const unsigned* starts, const unsigned* bias_rows, unsigned k, unsigned n, float* sums) {
    const unsigned col = blockIdx.x * blockDim.x + threadIdx.x;
    const unsigned leaf = blockIdx.y;
    const unsigned width = k*n+n;
    if (col >= width) return;
    float sum = 0.0f;
    if (col < k*n) {
        const unsigned o = col/k, i = col%k;
        for (unsigned r=starts[leaf]; r<starts[leaf+1]; ++r) {
            sum = __fadd_rn(sum, __fmul_rn(dy[(size_t)r*n+o], x[(size_t)r*k+i]));
        }
    } else {
        const unsigned o = col-k*n;
        for (unsigned r=starts[leaf]; r<starts[leaf+1]; ++r)
            sum = __fadd_rn(sum, dy[(size_t)bias_rows[r]*n+o]);
    }
    sums[(size_t)leaf*width+col] = sum;
}

extern "C" __global__ void merge_leaves(unsigned width, unsigned count, float* sums) {
    const unsigned i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= width) return;
    for (unsigned stride=1; stride<count; stride*=2) {
        for (unsigned l=0; l+stride<count; l+=2*stride) {
            const size_t left = (size_t)l*width+i;
            sums[left] = __fadd_rn(sums[left], sums[left+(size_t)stride*width]);
        }
    }
}

// The state buffer holds parameters, first moments and second moments in
// manifest order. The caller validates and publishes the downloaded successor.
extern "C" __global__ void update_adam(float* state, const float* rest,
    const float* announcement, unsigned size, unsigned has_announcement,
    float scale, float beta1, float beta2, float epsilon, float step_size,
    float correction2_sqrt, unsigned scorer_bias, unsigned anchor) {
    const unsigned i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= size) return;
    float* m = state + size;
    float* v = m + size;
    if (i == scorer_bias) {
        state[i] = __uint_as_float(anchor);
        m[i] = v[i] = 0.0f;
        return;
    }
    const float r = rest[i];
    const float a = has_announcement ? announcement[i] : 0.0f;
    if ((__float_as_uint(r) | __float_as_uint(a) | __float_as_uint(m[i]) | __float_as_uint(v[i])) == 0) return;
    const float g1 = has_announcement ? __fadd_rn(r, __fmul_rn(scale, a)) : r;
    const float g2 = has_announcement ? __fadd_rn(r, a) : r;
    const float first = __fadd_rn(m[i], __fmul_rn(__fsub_rn(g1,m[i]), __fsub_rn(1.0f,beta1)));
    const float second = __fadd_rn(__fmul_rn(v[i],beta2), __fmul_rn(__fmul_rn(g2,g2),__fsub_rn(1.0f,beta2)));
    const float denom = __fadd_rn(__fdiv_rn(__fsqrt_rn(second),correction2_sqrt),epsilon);
    state[i] = __fadd_rn(state[i],__fdiv_rn(__fmul_rn(-step_size,first),denom));
    m[i] = first;
    v[i] = second;
}

// One writer per parameter. Carry unpaired leaves without adding a zero.
extern "C" __global__ void add_nodes(float* left, const float* right, unsigned count) {
    unsigned i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < count) left[i] = __fadd_rn(left[i], right[i]);
}

extern "C" __global__ void transpose_weight(const float* src, float* dst, unsigned k, unsigned n) {
    unsigned i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < k*n) dst[(i%k)*n + i/k] = src[i];
}
