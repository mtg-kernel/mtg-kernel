use super::*;

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// Messages drawn from a small pool so that whole states and actions repeat
/// across and within slots; lengths straddle block and checkpoint
/// boundaries and states share long prefixes.
fn slot(rng: &mut u64, base: &[u8]) -> DigestSlotV1 {
    let mut state_json = base[..(next(rng) as usize % base.len()).max(1)].to_vec();
    if next(rng).is_multiple_of(3) {
        let at = next(rng) as usize % state_json.len();
        state_json[at] ^= 1 + (next(rng) % 3) as u8;
    }
    let mut slot = DigestSlotV1 {
        state_json,
        ..DigestSlotV1::default()
    };
    for _ in 0..next(rng) % 7 {
        let len = [0usize, 1, 40, 107, 108, 109, 235, 300][next(rng) as usize % 8];
        let fill = b"abc"[next(rng) as usize % 3];
        let start = slot.action_json.len();
        slot.action_json.extend(std::iter::repeat_n(fill, len));
        slot.action_ranges.push((start, slot.action_json.len()));
    }
    slot
}

#[test]
fn digest_memo_matches_unmemoized_digests() {
    let mut rng = 0x5eed_u64;
    let base: Vec<u8> = (0..6000).map(|i| b"{\"x\":[1,2],}"[i % 12]).collect();
    // A pool of slots replayed in random order, so whole messages repeat.
    let pool: Vec<DigestSlotV1> = (0..12).map(|_| slot(&mut rng, &base)).collect();
    for budget in [1usize, 4_000, 20_000, 1 << 24] {
        let mut memo = DigestMemoV1::default();
        let (mut plain, mut memoized) = (DigestBatchV1::default(), DigestBatchV1::default());
        for round in 0..300 {
            let count = 1 + (next(&mut rng) % 3) as usize;
            let picked: Vec<DigestSlotV1> = (0..count)
                .map(|_| {
                    let source = &pool[next(&mut rng) as usize % pool.len()];
                    let state_digest_off = next(&mut rng).is_multiple_of(4);
                    DigestSlotV1 {
                        state_json: source.state_json.clone(),
                        action_scratch: Vec::new(),
                        action_json: source.action_json.clone(),
                        action_ranges: source.action_ranges.clone(),
                        // All three contracts, so the memoized and plain paths
                        // must also agree with state and action digests off.
                        state_digest_off,
                        action_digest_off: state_digest_off && next(&mut rng).is_multiple_of(2),
                    }
                })
                .collect();
            let expected = hash_prepared_slots_unmemoized_v2(&picked, &mut plain);
            let actual = hash_prepared_slots_memoized_v2(&picked, &mut memoized, &mut memo, budget);
            assert_eq!(expected, actual, "offsets, budget {budget} round {round}");
            assert_eq!(
                plain.blocks, memoized.blocks,
                "digests, budget {budget} round {round}"
            );
            assert!(memo.bytes <= budget, "memo exceeds its budget");
        }
    }
    // Each digest is the plain SHA-512 of namespace || counter || message.
    let probe = &pool[0];
    let mut memo = DigestMemoV1::default();
    let mut batch = DigestBatchV1::default();
    for _ in 0..2 {
        hash_prepared_slots_memoized_v2(
            std::slice::from_ref(probe),
            &mut batch,
            &mut memo,
            1 << 20,
        );
        for counter in 0..ACTION_HASH_BLOCK_COUNT_V1 {
            let job = Sha512JobV1::new(STATE_HASH_NAMESPACE_V2, counter as u32, &probe.state_json);
            assert_eq!(
                batch.blocks[counter],
                crate::sha512_multi_v1::sha512_job_scalar_v1(&job)
            );
        }
    }
}

#[test]
fn memo_hits_survive_eviction_and_duplicate_misses_keep_fifo_order() {
    const N: usize = ACTION_HASH_BLOCK_COUNT_V1;
    const BUDGET: usize = 2 * (DIGEST_MEMO_ENTRY_OVERHEAD_V1 + 1);
    fn row(state: u8, actions: &[u8]) -> DigestSlotV1 {
        DigestSlotV1 {
            state_json: vec![state],
            action_json: actions.to_vec(),
            action_ranges: (0..actions.len()).map(|i| (i, i + 1)).collect(),
            ..DigestSlotV1::default()
        }
    }
    fn digest(namespace: &[u8], message: &[u8]) -> [[u8; 64]; N] {
        std::array::from_fn(|counter| {
            Sha512::new()
                .chain_update(namespace)
                .chain_update((counter as u32).to_le_bytes())
                .chain_update(message)
                .finalize()
                .into()
        })
    }
    let state = |message: &[u8]| digest(STATE_HASH_NAMESPACE_V2, message);
    let action = |message: &[u8]| digest(ACTION_HASH_NAMESPACE_V1, message);
    let mut memo = DigestMemoV1::default();
    let mut batch = DigestBatchV1::default();
    let take_counts = || DIGEST_MEMO_COUNTS_V1.with(|counts| counts.replace((0, 0)));
    let previous = take_counts();
    // Warm both namespaces with the same bytes. The first two misses
    // evict both entries, but the whole batch must still see both hits.
    hash_prepared_slots_memoized_v2(&[row(b'a', b"a")], &mut batch, &mut memo, BUDGET);
    assert_eq!(take_counts(), (0, 2));
    let slots = [
        row(b'b', b"ac"),
        row(b'a', b""),
        row(b'd', b"c"),
        DigestSlotV1 {
            state_digest_off: true,
            ..row(b'a', b"a")
        },
        DigestSlotV1 {
            state_digest_off: true,
            action_digest_off: true,
            ..row(b'b', b"c")
        },
        row(b'b', b""),
    ];
    let offsets = hash_prepared_slots_memoized_v2(&slots, &mut batch, &mut memo, BUDGET);
    assert_eq!(offsets, [0, 18, 24, 36, 48, 60, 66]);
    assert_eq!(take_counts(), (3, 5));
    let expected = [
        state(b"b"),
        action(b"a"),
        action(b"c"),
        state(b"a"),
        state(b"d"),
        action(b"c"),
        state(b""),
        action(b"a"),
        state(b""),
        [[0; 64]; N],
        state(b"b"),
    ];
    assert_eq!(batch.blocks, expected.as_flattened());
    // The miss stream is B, c, D, c, B. The second c is still resident,
    // but the second B has to be reinserted. Hits must not refresh FIFO.
    let fifo = |memo: &DigestMemoV1| {
        memo.order
            .iter()
            .map(|&(_, i)| {
                let entry = memo.entries[i].as_ref().unwrap();
                (entry.namespace, entry.message[0])
            })
            .collect::<Vec<_>>()
    };
    let remaining = [
        (STATE_HASH_NAMESPACE_V2, b'd'),
        (STATE_HASH_NAMESPACE_V2, b'b'),
    ];
    assert_eq!(memo.bytes, BUDGET);
    assert_eq!(fifo(&memo), remaining);
    let shorter = [row(b'b', b""), row(b'd', b"")];
    let offsets = hash_prepared_slots_memoized_v2(&shorter, &mut batch, &mut memo, BUDGET);
    assert_eq!(offsets, [0, 6, 12]);
    assert_eq!(take_counts(), (2, 0));
    assert_eq!(batch.blocks, [state(b"b"), state(b"d")].as_flattened());
    assert_eq!(fifo(&memo), remaining);
    DIGEST_MEMO_COUNTS_V1.with(|counts| counts.set(previous));
}

#[test]
fn digest_memo_separates_namespaces() {
    let mut memo = DigestMemoV1::default();
    let message = b"same bytes";
    let hash_state = digest_memo_hash_v1(STATE_HASH_NAMESPACE_V2, message);
    memo.insert(
        1 << 20,
        hash_state,
        STATE_HASH_NAMESPACE_V2,
        message,
        [[7; 64]; ACTION_HASH_BLOCK_COUNT_V1],
    );
    let hash_action = digest_memo_hash_v1(ACTION_HASH_NAMESPACE_V1, message);
    assert!(memo
        .get(hash_action, ACTION_HASH_NAMESPACE_V1, message)
        .is_none());
    assert!(memo
        .get(hash_state, ACTION_HASH_NAMESPACE_V1, message)
        .is_none());
    assert!(memo
        .get(hash_state, STATE_HASH_NAMESPACE_V2, message)
        .is_some());
}

#[test]
fn digest_memo_budget_honours_the_variable_then_the_program_default() {
    const MIB: usize = 1 << 20;
    // Unset: the program default (0 keeps it off).
    assert_eq!(digest_memo_budget_from_v1(None, 0), 0);
    assert_eq!(digest_memo_budget_from_v1(None, 64), 64 * MIB);
    // Set: the variable wins, including 0 to turn a default off.
    assert_eq!(digest_memo_budget_from_v1(Some("0".into()), 64), 0);
    assert_eq!(digest_memo_budget_from_v1(Some("8".into()), 64), 8 * MIB);
    // Unparsable means off, as before.
    assert_eq!(digest_memo_budget_from_v1(Some("lots".into()), 64), 0);
}

/// A program default gives way while suppressed (CPU-limited searches); a
/// budget the environment variable set does not; the guard restores.
#[test]
fn suppression_turns_off_only_a_program_default_digest_memo() {
    const B: usize = 64 << 20;
    assert_eq!(digest_memo_effective_v1(B, false, false), B);
    assert_eq!(digest_memo_effective_v1(B, false, true), 0);
    assert_eq!(digest_memo_effective_v1(B, true, true), B);
    assert_eq!(digest_memo_effective_v1(B, true, false), B);
    let suppressed = || DIGEST_MEMO_DEFAULT_SUPPRESSED_V1.with(std::cell::Cell::get);
    assert!(!suppressed());
    {
        let _outer = suppress_default_digest_memo_v1();
        assert!(suppressed());
        {
            let _inner = suppress_default_digest_memo_v1();
            assert!(suppressed());
        }
        assert!(suppressed());
    }
    assert!(!suppressed());
}

// Feed actual checkpoint lists to an isolated ring, including fully resumed
// calls with no new checkpoints. Compare every result with a fresh scalar job.
fn cache_state(
    cache: &mut StatePrefixCacheV1,
    capacity: usize,
    key: u64,
    json: &[u8],
    resume: Option<StatePrefixResumeV1>,
) {
    const N: usize = ACTION_HASH_BLOCK_COUNT_V1;
    let fresh = |counter| Sha512JobV1::new(STATE_HASH_NAMESPACE_V2, counter as u32, json);
    let jobs: [_; N] = std::array::from_fn(|i| match &resume {
        Some(hit) => fresh(i).resumed(hit.blocks, hit.states[i]),
        None => fresh(i),
    });
    let mut out = [[0; 64]; N];
    let mut produced = Sha512CheckpointsV1 {
        every: STATE_CHECKPOINT_EVERY_V1,
        states: Vec::new(),
    };
    sha512_jobs_grouped_v1(
        &jobs,
        std::slice::from_ref(&(0..N)),
        &mut out,
        Some(&mut produced),
    );
    for (i, block) in out.iter().enumerate() {
        assert_eq!(
            *block,
            crate::sha512_multi_v1::sha512_job_scalar_v1(&fresh(i))
        );
    }
    cache.insert(capacity, key, json, resume, &produced.states);
}

#[test]
fn prefix_lookup_matches_full_messages_at_checkpoint_boundaries() {
    let mut cache = StatePrefixCacheV1::default();
    let stride = 128 * STATE_CHECKPOINT_EVERY_V1;
    let first = stride - STATE_HEADER_BYTES_V1;
    let second = first + stride;
    let third = second + stride;
    let base = vec![b'a'; third + 111];
    // Force a bucket collision at byte zero. The two later entries tie at
    // depth two, but the last one wins if the query includes all of span three.
    let mut entries = [base.clone(), base.clone(), base.clone()];
    entries[0][0] = b'b';
    entries[1][second] = b'c';
    for json in &entries {
        cache_state(&mut cache, entries.len(), 7, json, None);
    }
    assert!(cache.lookup(8, &base, false).is_none());
    let boundaries = [
        0,
        first - 1,
        first,
        first + 1,
        second - 1,
        second,
        third - 1,
        third,
        base.len(),
    ];
    for cut in boundaries {
        for changed in boundaries {
            let mut query = base[..cut].to_vec();
            if let Some(byte) = query.get_mut(changed) {
                *byte = b'x';
            }
            // Reference the full, untrimmed messages. Reverse iteration
            // makes max_by_key retain the first slot on equal depth.
            let expected = entries
                .iter()
                .enumerate()
                .rev()
                .map(|(slot, full)| {
                    let bytes = full.iter().zip(&query).take_while(|(a, b)| a == b).count();
                    (slot, (bytes + STATE_HEADER_BYTES_V1) / stride)
                })
                .max_by_key(|&(_, count)| count)
                .filter(|&(_, count)| count != 0);
            let hit = cache.lookup(7, &query, false);
            assert_eq!(
                hit.as_ref().map(|h| (h.slot_index, h.position + 1)),
                expected,
                "length {cut}, changed {changed}"
            );
            if let Some(hit) = hit {
                let (blocks, states) = cache.entries[hit.slot_index].checkpoints[hit.position];
                assert_eq!(hit.blocks, blocks);
                assert_eq!(hit.states, states);
                assert!(hit.copied_prefix.is_none());
            }
        }
    }
}

#[test]
fn prefix_ring_keeps_inherited_checkpoints_after_overwrite() {
    let mut cache = StatePrefixCacheV1::default();
    let first = STATE_CACHE_KEY_BYTES_V1;
    let second = first + 128 * STATE_CHECKPOINT_EVERY_V1;
    let mut json = vec![b'a'; second + 111];
    cache_state(&mut cache, 1, 7, &json, None);
    assert_eq!(cache.entries[0].json, &json[..second]);
    json[second] = b'b';
    let same_slot = cache.lookup(7, &json, false).unwrap();
    assert_eq!(same_slot.blocks, 2 * STATE_CHECKPOINT_EVERY_V1);
    cache_state(&mut cache, 1, 7, &json, Some(same_slot));
    assert_eq!(cache.entries[0].json, &json[..second]);

    // Both lookups precede insertion in a multi-slot batch. Overwrite the
    // matched slot before inserting the second message's inherited prefix.
    json.push(b'x');
    let snapshot = cache.lookup(7, &json, true).unwrap();
    let previous = cache.entries[0].checkpoints.clone();
    let clipped = cache.lookup(7, &json[..second - 1], true).unwrap();
    assert_eq!(clipped.copied_prefix.as_deref(), Some(&previous[..1]));
    let other = vec![b'z'; first];
    cache_state(&mut cache, 1, 8, &other, None);
    assert_eq!(snapshot.copied_prefix.as_ref(), Some(&previous));
    cache_state(&mut cache, 1, 7, &json, Some(snapshot));
    assert_eq!(cache.entries[0].checkpoints, previous);
    assert_eq!(cache.entries[0].json, &json[..second]);

    let shorter = cache.lookup(7, &json[..second - 1], false).unwrap();
    assert_eq!(shorter.blocks, STATE_CHECKPOINT_EVERY_V1);
    assert_eq!(
        cache.lookup(7, &json[..second], false).unwrap().blocks,
        2 * STATE_CHECKPOINT_EVERY_V1
    );
    cache_state(&mut cache, 1, 7, &json[..second - 1], Some(shorter));
    assert_eq!(cache.entries[0].json, &json[..first]);
    assert_eq!(cache.entries[0].checkpoints, &previous[..1]);
}
