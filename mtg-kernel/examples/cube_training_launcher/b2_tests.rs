//! PR4 round B2 (Neon's review of 8096e17c9): one resolver of a lineage's
//! authorized host at every site that decides it (findings 1 and 2).

use super::pr4_tests::{
    clear_scripted_d9_worker, prepared_with_resume, use_scripted_d9_worker, write_sidecar_with_note,
};
use super::*;

/// An input that only admission reads: the build record, pinned to bytes it
/// does not have. A launch refused for it has reached admission.
fn with_unreadable_build_record(spec: &Value) -> Value {
    let mut spec = spec.clone();
    spec["build_record"]["sha256"] = json!("00".repeat(32));
    spec
}

/// Finding 1: once a lineage's host is committed, a resume entry of the
/// lineage without its sidecar is refused by the one resolver, for every
/// launch on every host, before admission and with nothing written. It is
/// never skipped: 8096e17c9 skipped it, so the earlier host stayed authorized
/// and went on to launches that take no resume entry.
#[test]
fn b2_a_resume_entry_without_its_sidecar_stops_every_launch_of_a_committed_lineage() {
    let root = Scratch::new();
    let (spec, _, resume_args) = prepared_with_resume(&root.0, "host-a");
    let admitted = m5::admit(&serde_json::from_value(spec.clone()).unwrap()).unwrap();
    let error = m5::authorized_host(&root.0, &admitted, 1)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("resume entry 7 of lineage 1 needs its signed host sidecar"),
        "{error}"
    );
    let run = m5_args(&root.0, "m5-run", "b1");
    let k1 = m5_args(&root.0, "m5-prepare", "k1");
    for host in ["host-a", "host-b"] {
        m5_set_host(Some(host));
        for args in [&run, &k1, &resume_args] {
            let error = m5_launch(args, &spec).unwrap_err();
            let message = error.to_string();
            assert!(
                message.contains("resume entry 7 of lineage 1 needs its signed host sidecar"),
                "{host} {}: {message}",
                args.run
            );
            // The authorized host cannot be resolved, so the binding is
            // unknown: the advice names no host and clears nothing.
            assert_eq!(
                m5_refusal(error.as_ref()),
                (m5::Recovery::ResolveStore, None),
                "{host} {}: {message}",
                args.run
            );
            assert!(message.contains("nothing is cleared"), "{message}");
        }
    }
    m5_set_host(None);
}

/// Finding 2: before admission the authorized host is resolved for every
/// binding, this host's included, so a host superseded by a signed replacement
/// is refused as a host change naming the replacement before it reaches
/// admission. At 8096e17c9 the superseded host's own committed record passed it
/// to admission, whose refusal (here the build record) it then reported.
#[test]
fn b2_a_superseded_host_is_refused_before_admission() {
    let root = Scratch::new();
    let (spec, manifest_dir, resume_args) = prepared_with_resume(&root.0, "host-a");
    write_sidecar_with_note(&manifest_dir, 7, "host-b", "Destination host: host-b\n");
    let spec = with_unreadable_build_record(&spec);
    m5_set_host(Some("host-a"));
    for args in [&m5_args(&root.0, "m5-run", "b1"), &resume_args] {
        let error = m5_launch(args, &spec).unwrap_err();
        let message = error.to_string();
        assert_eq!(
            m5_refusal(error.as_ref()),
            (m5::Recovery::AuthorizedElsewhere, Some("host-b".to_owned())),
            "{}: {message}",
            args.run
        );
        assert!(!message.contains("build record"), "{message}");
    }
    m5_set_host(None);
}

/// Finding 2: on the authorized replacement host, an admission failure and a
/// lineage-lock failure are this host's own, with the advice of their kind;
/// neither is a host change naming the earlier host. At 8096e17c9 both sites
/// observed the committed record alone and reported `AuthorizedElsewhere`
/// naming host-a.
#[test]
fn b2_admission_and_lock_failures_on_the_replacement_host_are_its_own() {
    let root = Scratch::new();
    let (spec, manifest_dir, resume_args) = prepared_with_resume(&root.0, "host-a");
    write_sidecar_with_note(&manifest_dir, 7, "host-b", "Destination host: host-b\n");
    m5_set_host(Some("host-b"));
    // Admission: the build record cannot be read.
    let error = m5_launch(&resume_args, &with_unreadable_build_record(&spec)).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()),
        (m5::Recovery::RestoreInput, None),
        "{message}"
    );
    assert!(message.contains("the M5 admitted inputs"), "{message}");
    assert!(!message.contains("host-a"), "{message}");
    // The lineage lock cannot be taken (a directory stands at its path, where
    // the earlier launches left the lock file).
    let lock = m5::lineage_lock_path(&root.0, 1);
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    let error = m5_launch(&resume_args, &spec).unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()),
        (m5::Recovery::SignedResume, None),
        "{message}"
    );
    assert!(
        message.contains("could not take the lineage lock"),
        "{message}"
    );
    assert!(!message.contains("host-a"), "{message}");
    fs::remove_dir(&lock).unwrap();
    m5_set_host(None);
}

/// Finding 2: a failure of the driver's explicit close on the authorized
/// replacement host is this host's own, with the run's advice, never a host
/// change naming the earlier host (both apply paths close through one helper).
/// At 8096e17c9 the close site observed the committed record alone.
#[test]
fn b2_a_close_failure_on_the_replacement_host_is_its_own() {
    let root = Scratch::new();
    let (spec, manifest_dir, resume_args) = prepared_with_resume(&root.0, "host-a");
    write_sidecar_with_note(&manifest_dir, 7, "host-b", "Destination host: host-b\n");
    m5_set_host(Some("host-b"));
    use_scripted_d9_worker(&spec, "die-in-game");
    m5::TEST_CLOSE_FAILURE.set(true);
    let result = m5_launch_writes(&resume_args, &spec);
    m5::TEST_CLOSE_FAILURE.set(false);
    clear_scripted_d9_worker();
    m5_set_host(None);
    let error = result.unwrap_err();
    let message = error.to_string();
    assert_eq!(
        m5_refusal(error.as_ref()),
        (m5::Recovery::SignedResume, None),
        "{message}"
    );
    assert!(
        message.contains("could not close its runner marker"),
        "{message}"
    );
    assert!(!message.contains("host-a"), "{message}");
}
