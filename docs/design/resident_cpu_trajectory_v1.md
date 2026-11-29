# Resident CPU trajectories

The native trainer exposes the experimental `--resident-cpu` path for an
ordinary parallel CPU GAE schedule on a fresh initialization source. It binds
the execution mode into the run manifest so a resumed invocation uses the
same path. The option reads the same pinned schedule bytes as the file path.

Actors hand off full-seat typed records with raw tensor and logit bits.
The scheduler checks numeric slot order, the behavior digest and the retry
ledger. The learner runs the existing ordered replay, forward, backward,
gauge and Adam code. Its state stays in the process between committed updates.
The next actors take their policy from the prior checkpoint's validated
readback. The source and checkpoint pins are reverified before reuse.

After the update math, the retained trajectories are serialized and sealed
in the existing format. Their pins feed the original update and checkpoint
writers. The run publishes its normal commit receipt after validating the
collection and checkpoint. A restart uses the prior committed state and the
same schedule. It can reuse a published collection or update through the
existing recovery path. A restart before collection publication may rerun
the same frozen actor slots. This path still writes and verifies all retained
records, so the matched timing must include publication and the identity
guard.

## Integration and qualification

- Step 1 provides the persistent actor and finished-game preparation
  pipeline in PR #1072. Its `FinishedSlot` carries the numeric slot, owned
  trajectory and retry entries. The resident arm keeps that pipeline's
  preparation overlap and consumes prepared groups in numeric order.
  Supply `--persistent-actors ACTORS PREPARERS` to run both arms with the
  same explicit worker counts.
- Step 4 can frame `BinaryTrajectoryV1` as opaque bytes alongside its own
  iteration, state, slot, seed, retry and payload digest bindings.
  `OrderedTrajectoryBatchV1::verify_v1` admits the complete numeric batch
  against the resolved schedule. The codec keeps metadata in the existing
  strict schema and encodes decision values and tensor columns as
  little-endian integers. The local path moves the typed form directly.
- Use the two pinned q3c archive segments for the archive identity check.
  Run the candidate and qualified persistent-actor control on one pinned
  4,096-update scratch schedule. Hold the seeds, input paths and affinity
  fixed. Compare every before/after state pair, every trajectory and
  checkpoint pin, model and optimizer bits, and the retained store
  inventory and digest. Check both the pre-commit and resumed stores at the
  interruption points. Include startup, replay, retention, checkpoint and
  guard wall in the matched committed games/hour calculation.
