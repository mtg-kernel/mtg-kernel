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
