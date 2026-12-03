// Fault cases (test builds): a device trap, which leaves the context with a
// sticky error that the next synchronization reports.
extern "C" __global__ void m1_trap() { __trap(); }
