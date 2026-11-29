// One block per packed row. The existing exact dot product runs without
// activation. Each caller's selected tanh runs on the host between layers.
extern "C" __global__ void wide_dense(const float* input, const float* weight,
                                     const float* bias, unsigned width,
                                     float* out) {
    const size_t row = blockIdx.x;
    const MtgSeg segment{input + row * width, nullptr, (int)width, (int)width};
    mtg_linear_stage(1, &segment, 1, bias, weight, MTG_HIDDEN,
                     out + row * MTG_HIDDEN, false);
}
