// Bit-defined training_math_v1::PortableV1. Compile with --fmad=false and
// gradual underflow. Every Horner operation below rounds separately.
__device__ float mtg_tanh(float x) {
    unsigned bits = __float_as_uint(x);
    unsigned ax = bits & 0x7fffffffU;
    if (ax > 0x7f800000U) return __uint_as_float(0x7fc00000U);
    if (ax <= 0x39800000U) return x;
    if (ax >= 0x41102cb4U) return __uint_as_float((bits & 0x80000000U) | 0x3f800000U);
    double t = 2.0 * (double)__uint_as_float(ax);
    double q = t * __longlong_as_double(0x3ff71547652b82feLL);
    int k = __double2int_rz(q);
    if (q - (double)k >= 0.5) ++k;
    double r = t - (double)k * __longlong_as_double(0x3fe62e42fefa39efLL);
    double v = __longlong_as_double(0x3f2a01a01a01a01aLL);
    v = v*r + __longlong_as_double(0x3f56c16c16c16c17LL);
    v = v*r + __longlong_as_double(0x3f81111111111111LL);
    v = v*r + __longlong_as_double(0x3fa5555555555555LL);
    v = v*r + __longlong_as_double(0x3fc5555555555555LL);
    v = v*r + 0.5;
    double residual = (v*r + 1.0)*r;
    double scale = __longlong_as_double((long long)(k+1023) << 52);
    double em1 = (scale-1.0) + scale*residual;
    float y = __double2float_rn(em1 / (em1+2.0));
    return __uint_as_float(__float_as_uint(y) | (bits & 0x80000000U));
}
