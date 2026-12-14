# Expected opponent checkpoints for the nine-pair rerun

[RL 06](paper_paired_ppo_design_v1.md) uses three released opponents.
A rules change can change Kernel's card database hash even with the
same 192 registry rows. The [comparison launcher](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/scripts/experiments/entities_compare_v1.sh#L218-L235)
reads the target from a fresh net-8 initialization.
Both the [historical fork](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/mtg-kernel/src/card_def.rs#L4171-L4181)
and [Kernel](https://github.com/mtg-kernel/mtg-kernel/blob/c6b6d60e278f09b3f43e0ee0659c95201db11e4e/mtg-kernel/src/card_def.rs#L4374-L4384)
pin the default Pauper build to `0777a48028de38d7`. The released models
start at `064a7c989255ab3c`.

These are **expected file identities for that target**. The historical
launch records are missing. A file hash cannot establish what ran, which
sampling configuration was used, or whether a new build accepts a file.

| Release checksum manifest | Adam step stored in release | Expected checkpoint SHA-256 after rebinding |
| --- | ---: | --- |
| [g115](https://huggingface.co/mtg-kernel/archon-3-pauper/blob/938afb65f078eda5e16954ac1bcb5cde68363889/SHA256SUMS) | 32,400 | `27931d5034af020020422995be056bf8716cbeced921d20333bd6b41433936a1` |
| [Basilisk 1](https://huggingface.co/mtg-kernel/basilisk-1-pauper/blob/00bb9ac6cb5aa0b5114d07d44d4ce3d4a280e741/SHA256SUMS) | 118,584 | `fe965343388688adce5a011f1dc01bb751620a248f679181cacdbfba40f85131` |
| [Basilisk 2](https://huggingface.co/mtg-kernel/basilisk-2-pauper/blob/552030d85931d145270c2fc19739c5d67649cdd7/SHA256SUMS) | 1,167,160 | `f507446b6e484688c092d79f82b994953ca7eabc552d74f8245b8c0dc7e502b8` |

## Verify without running the models

Use the three trusted release revisions linked above. Pass each local
`weights` directory to the [offline checker](../../python/tools/paper_ppo_bindings_v1.py)
from the Kernel repository root. It reads the release inputs as data,
computes the expected bytes in memory and prints hashes and step numbers.
It creates no model files, starts no engine and makes no network request.

```sh
python -I -B python/tools/paper_ppo_bindings_v1.py \
  --g115 /path/to/archon-3/weights \
  --basilisk1 /path/to/basilisk-1/weights \
  --basilisk2 /path/to/basilisk-2/weights
python -B -m unittest discover -s python/tests -p 'test_paper_ppo_bindings_v1.py'
```

Check the process exit and the SHA-256 of the UTF-8 output without the
line ending, `eaa4602c0c89ee1a63ea30190d50e271a7da98d0f9376f8780f665332aefe803`.
The checker pins the release checkpoint, initialization, initial parameter
file and local registry before processing. It checks the registry, feature
identities and initialization references across the inputs. All three share
an initialization file. Its SHA-256 changes from
`766f884845801d3f1b115c7bc1e0b331f2ed532bc6304e2e37f84144d6ad700c`
to `37203d80c4aabfd02999dbac52ebefa268c94ae9b215b2ee953bd78c9e63aa8e`.

Reproduce the [published serialization](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/rebind_card_db_v1.py#L34-L66).
Change the target hash in the sorted initialization manifest with its final
LF. Change both database references and the manifest digest in the compact
checkpoint in field order. Independently substitute only those bytes into
the original files and require an exact match. This checks that parameters,
moments, step and the stored state digest were carried over byte for byte.
It does not recompute the tensor digest or invoke the [Rust restore checks](https://github.com/mtg-kernel/mtg-kernel/blob/c6b6d60e278f09b3f43e0ee0659c95201db11e4e/mtg-kernel/src/expanded_deck_training_v1.rs#L3706-L3738).

## Before a future run

Compare the actual build's initialization target and the actual bound files
with these values. Store the path-dependent import wrapper, build, feature
contract, configuration, sampler and their receipts in the run manifest.
If any expected file differs, stop and reconcile the discrepancy before
using the results. The [analysis](../../python/tools/paper_paired_ppo_v1.py)
checks the opponent checkpoint at panel, run and game level separately
from the opposing policy identity. The plan's seed and schedule digests
are unchanged. The training harness must also verify g115 where it plays
as a fixed training opponent. Native load, legal-episode qualification,
resource authorization and deterministic replay are still required.
