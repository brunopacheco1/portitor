// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The authority's signed pointer to its newest bundle version (ADR 0043,
//! decisions 1 to 7): what a connector takes by it, and when it says that
//! the bundle is stale. The names of the tests follow the table of
//! decision 6.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use common::bundle_authority::{
    Authority, Container, V1, V2, V2_ISSUED, check, shared_databases, sqlite, thumbprint,
};
use portitor_bundle::source::VersionChoice;
use portitor_connector::bundle_harvest::{BundleListener, SharedBundleVersion as _, Started};
use portitor_connector::harvest::{JobOutcome, JobRecord, Trigger};
use portitor_connector::store::ConnectorStore;
use portitor_dcp::SigningKey;
use portitor_dcp::bundle::{self, Pointer};
use portitor_runtime::system::now_secs;

const DAY: u64 = 86_400;

/// An authority that uses a pointer, now valid for 7 days, to [`V1`]; and
/// its pointer key.
async fn with_pointer() -> (Authority, SigningKey) {
    let authority = Authority::start().await;
    let key = SigningKey::generate().unwrap();
    authority.list_pointer_key(Some(&key));
    authority.point_to(V1, &key, now_secs(), 7);
    (authority, key)
}

fn recorded_issue(database: &ConnectorStore) -> Option<String> {
    let recorded = database.bundle_pointer().unwrap();
    recorded.map(|recorded| recorded.pointer.issued)
}

/// The run failed as stale, for a reason that holds `why`, and `started`
/// still uses [`V1`] and says that it is stale.
#[track_caller]
fn assert_stale(started: &Started, job: &JobRecord, why: &str) {
    assert_eq!(job.outcome, JobOutcome::Failed, "{}", job.summary);
    assert!(
        job.summary.starts_with("stale: ") && job.summary.contains(why),
        "{why}: {}",
        job.summary
    );
    assert!(
        job.summary.contains("keeping version 2026.11.0"),
        "{}",
        job.summary
    );
    assert!(started.harvester.is_stale(), "{why}");
    assert_eq!(started.harvester.in_use().version, V1);
}

#[tokio::test]
async fn the_pointer_takes_the_place_of_latest_json() {
    for (first_database, second_database) in shared_databases() {
        let (authority, key) = with_pointer().await;
        // latest.json, which is not signed, names something else
        authority.point_latest_at("other");
        let (first, second) = (
            Container::new(&first_database),
            Container::new(&second_database),
        );
        let process = first.start(&authority).await.unwrap();
        assert_eq!(
            process.job.outcome,
            JobOutcome::Succeeded,
            "{}",
            process.job.summary
        );
        let other = second.start(&authority).await.unwrap();
        authority.requested();
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Unchanged, "{}", job.summary);
        assert_eq!(authority.requested(), ["did.json", "latest.jws"]);

        authority.publish(V2, V2_ISSUED, &authority.key);
        authority.point_latest_at("other");
        assert_eq!(
            check(&process).await.outcome,
            JobOutcome::Unchanged,
            "not pointed to yet"
        );
        authority.point_to(V2, &key, now_secs() + 1, 7);
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Succeeded, "{}", job.summary);
        assert_eq!(process.harvester.in_use().version, V2);
        assert!(!process.harvester.is_stale());
        assert!(other.harvester.follow().await);
        assert!(!other.harvester.is_stale());
        let recorded = second.database.bundle_pointer().unwrap().unwrap();
        assert_eq!(recorded.pointer.version, V2);
        assert_eq!(Some(recorded.key_thumbprint), thumbprint(&key));
    }
}

/// Row 1: a version is in use, and the pointer is expired, missing, or
/// cannot be read or used. Never a way back to latest.json.
#[tokio::test]
async fn a_pointer_that_cannot_be_used_makes_the_bundle_stale() {
    let now = now_secs();
    let other_key = SigningKey::generate().unwrap();
    for why in [
        "expired at",
        "HTTP 404",
        "HTTP 502",
        "its key is refused",
        "signature",
        "signed in the future",
        "latest.jws",
    ] {
        let (authority, key) = with_pointer().await;
        let container = Container::new(&sqlite());
        let process = container.start(&authority).await.unwrap();
        assert!(!process.harvester.is_stale(), "{why}");
        // a newer version that the unsigned file names
        authority.publish(V2, V2_ISSUED, &authority.key);
        match why {
            "expired at" => {
                // the recorded pointer must be the older one
                let recorded = container.database.bundle_pointer().unwrap().unwrap();
                container.database.forget_bundle_pointer(&recorded).unwrap();
                authority.point_to(V2, &key, now - 8 * DAY, 7);
            }
            "HTTP 404" => authority.answer("latest.jws", StatusCode::NOT_FOUND),
            "HTTP 502" => authority.answer("latest.jws", StatusCode::BAD_GATEWAY),
            "its key is refused" => authority.misuse_pointer_key(true),
            "signature" => authority.point_to(V2, &other_key, now, 7),
            "signed in the future" => authority.point_to(V2, &key, now + 3_600, 7),
            _ => authority.serve_pointer("<html>log in</html>"),
        }
        let job = check(&process).await;
        assert_stale(&process, &job, why);
        // a restart says the same
        let restarted = container.start(&authority).await.unwrap();
        assert_stale(&restarted, &restarted.job, why);
        // and a good pointer ends it
        authority.answer_as_usual();
        authority.misuse_pointer_key(false);
        authority.point_to(V2, &key, now_secs() + 1, 7);
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Succeeded, "{why}: {}", job.summary);
        assert!(!process.harvester.is_stale(), "{why}");
    }
}

/// Row 2: the DID document cannot be read. With a pointer in the database
/// the bundle goes stale when that one expires, in every process and after
/// a restart; before that only the run fails.
#[tokio::test]
async fn an_authority_out_of_reach_is_noticed_when_the_pointer_expires() {
    for (first_database, second_database) in shared_databases() {
        let (authority, _) = with_pointer().await;
        let (first, second) = (
            Container::new(&first_database),
            Container::new(&second_database),
        );
        let process = first.start(&authority).await.unwrap();
        let other = second.start(&authority).await.unwrap();
        authority.answer("did.json", StatusCode::BAD_GATEWAY);
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Failed);
        assert!(!process.harvester.is_stale());
        assert!(!job.summary.contains("stale"), "{}", job.summary);

        // the same pointer, a week later
        let later = now_secs() + 7 * DAY + 61;
        for started in [&process, &other] {
            let why = started.harvester.say_whether_stale(later).unwrap();
            assert!(why.contains("expired at"), "{why}");
            assert!(started.harvester.is_stale());
        }
    }
}

/// As above, with a pointer that has expired in the meantime: a restart
/// without the authority says it.
#[tokio::test]
async fn a_restart_without_the_authority_says_stale() {
    let (authority, key) = with_pointer().await;
    authority.point_to(V1, &key, now_secs() - 8 * DAY, 7);
    let container = Container::new(&sqlite());
    container.start(&authority).await.unwrap();
    authority.answer("did.json", StatusCode::BAD_GATEWAY);
    let restarted = container.start(&authority).await.unwrap();
    assert_stale(&restarted, &restarted.job, "expired at");
    assert!(
        restarted.job.summary.contains("DID document"),
        "{}",
        restarted.job.summary
    );
    let job = check(&restarted).await;
    assert_stale(&restarted, &job, "expired at");
}

/// Row 3: no version yet, and the pointer has expired: the version it names
/// is taken. Row 4: no version yet, and no pointer that can be used: the
/// start stops, and does not fall back to latest.json.
#[tokio::test]
async fn a_first_start_takes_the_version_of_an_expired_pointer_only() {
    let (authority, key) = with_pointer().await;
    authority.point_to(V1, &key, now_secs() - 8 * DAY, 7);
    let started = Container::new(&sqlite()).start(&authority).await.unwrap();
    assert_eq!(started.harvester.in_use().version, V1);
    assert!(started.harvester.is_stale());
    assert_eq!(started.job.outcome, JobOutcome::Succeeded);
    assert!(
        started.job.summary.contains("expired at"),
        "{}",
        started.job.summary
    );

    authority.answer("latest.jws", StatusCode::NOT_FOUND);
    let error = Container::new(&sqlite())
        .start(&authority)
        .await
        .unwrap_err();
    assert!(error.contains("signed pointer"), "{error}");
    authority.answer_as_usual();
    authority.misuse_pointer_key(true);
    let error = Container::new(&sqlite())
        .start(&authority)
        .await
        .unwrap_err();
    assert!(error.contains("its key is refused"), "{error}");
}

/// Row 5, and the digest of a new version: the content must be the one the
/// pointer names.
#[tokio::test]
async fn another_manifest_than_the_pointer_names_is_refused() {
    let (authority, key) = with_pointer().await;
    let container = Container::new(&sqlite());
    let process = container.start(&authority).await.unwrap();
    let before = recorded_issue(&container.database);
    let point = |version: &str, content: &[u8]| {
        let pointer = Pointer::new(version, content, now_secs() + 1, 7).unwrap();
        authority.serve_pointer(&bundle::sign_pointer(&pointer, &key, &authority.did).unwrap());
    };
    point(V1, b"another manifest");
    let job = check(&process).await;
    assert_stale(&process, &job, "another manifest");
    assert_eq!(recorded_issue(&container.database), before, "not recorded");

    // a new version that is not what the pointer names: a failed run, and
    // the bundle is not stale, as the pointer itself is good
    authority.publish(V2, V2_ISSUED, &authority.key);
    point(V2, b"another manifest");
    authority.requested();
    let job = check(&process).await;
    let requested = authority.requested();
    assert!(
        !requested.contains(&format!("{V2}/a.ttl")),
        "no file of a false manifest is read: {requested:?}"
    );
    assert_eq!(job.outcome, JobOutcome::Failed);
    assert!(
        job.summary.contains("signed pointer names"),
        "{}",
        job.summary
    );
    assert!(!process.harvester.is_stale());
    assert_eq!(process.harvester.in_use().version, V1);
    let restarted = container.start(&authority).await.unwrap();
    assert_eq!(restarted.harvester.in_use().version, V1);
    assert!(!restarted.harvester.is_stale());
    let first_start = Container::new(&sqlite()).start(&authority).await;
    assert!(first_start.unwrap_err().contains("signed pointer names"));
}

/// Decision 5: a pointer signed before the last one is not taken, and says
/// nothing else: replicas may read two pointers in the other order.
#[tokio::test]
async fn an_older_pointer_is_not_taken() {
    let (authority, key) = with_pointer().await;
    let container = Container::new(&sqlite());
    let process = container.start(&authority).await.unwrap();
    let before = recorded_issue(&container.database);
    authority.publish(V2, V2_ISSUED, &authority.key);
    authority.point_to(V2, &key, now_secs() - DAY, 7);
    let job = check(&process).await;
    assert_eq!(job.outcome, JobOutcome::Failed);
    assert!(
        job.summary.contains("before the one this connector took"),
        "{}",
        job.summary
    );
    assert!(!process.harvester.is_stale());
    assert_eq!(process.harvester.in_use().version, V1);
    assert_eq!(recorded_issue(&container.database), before);
}

/// A new pointer key: the times are not compared, so a pointer signed with
/// the old key cannot block the new ones.
#[tokio::test]
async fn a_new_pointer_key_replaces_the_recorded_pointer() {
    let (authority, _) = with_pointer().await;
    let container = Container::new(&sqlite());
    let process = container.start(&authority).await.unwrap();
    let new = SigningKey::generate().unwrap();
    authority.publish(V2, V2_ISSUED, &authority.key);
    authority.list_pointer_key(Some(&new));
    let job = check(&process).await;
    assert_stale(&process, &job, "signature");
    authority.point_to(V2, &new, now_secs() - DAY, 7);
    let job = check(&process).await;
    assert_eq!(job.outcome, JobOutcome::Succeeded, "{}", job.summary);
    assert!(!process.harvester.is_stale());
}

/// Decision 3: the authority stops using a pointer: the connector follows
/// latest.json again, and nothing is stale, whatever was recorded.
#[tokio::test]
async fn an_authority_may_stop_using_the_pointer() {
    for (first_database, second_database) in shared_databases() {
        let (authority, key) = with_pointer().await;
        authority.point_to(V1, &key, now_secs() - 8 * DAY, 7);
        let (first, second) = (
            Container::new(&first_database),
            Container::new(&second_database),
        );
        let process = first.start(&authority).await.unwrap();
        let other = second.start(&authority).await.unwrap();
        assert!(process.harvester.is_stale() && other.harvester.is_stale());
        authority.list_pointer_key(None);
        authority.publish(V2, V2_ISSUED, &authority.key);
        let job = check(&process).await;
        assert_eq!(job.outcome, JobOutcome::Succeeded, "{}", job.summary);
        assert!(!process.harvester.is_stale());
        assert_eq!(first.database.bundle_pointer().unwrap(), None);
        other.harvester.follow().await;
        assert!(!other.harvester.is_stale(), "from the database");
    }
}

/// Another process reads a good pointer: this one is not stale any more,
/// without a check of its own.
#[tokio::test]
async fn a_good_pointer_of_another_process_counts() {
    let (authority, key) = with_pointer().await;
    let database = sqlite();
    let (first, second) = (Container::new(&database), Container::new(&database));
    let process = first.start(&authority).await.unwrap();
    let other = second.start(&authority).await.unwrap();
    authority.answer("latest.jws", StatusCode::BAD_GATEWAY);
    check(&process).await;
    other.harvester.follow().await;
    assert!(process.harvester.is_stale());
    assert!(!other.harvester.is_stale(), "it has seen nothing wrong");
    authority.answer_as_usual();
    authority.point_to(V1, &key, now_secs() + 1, 7);
    check(&other).await;
    process.harvester.follow().await;
    assert!(!process.harvester.is_stale());
}

/// A process that found a problem hears from the others, through the
/// database, that the authority stopped using the pointer or has a new key;
/// and it finds out itself, also when latest.json then fails.
#[tokio::test]
async fn a_problem_ends_when_the_pointer_is_given_up_or_gets_a_new_key() {
    for case in ["given up", "new key", "given up, seen by itself"] {
        let (authority, _) = with_pointer().await;
        let database = sqlite();
        let (first, second) = (Container::new(&database), Container::new(&database));
        let process = first.start(&authority).await.unwrap();
        let other = second.start(&authority).await.unwrap();
        authority.answer("latest.jws", StatusCode::NOT_FOUND);
        check(&process).await;
        assert!(process.harvester.is_stale(), "{case}");
        authority.answer_as_usual();
        match case {
            "given up" => authority.list_pointer_key(None),
            "new key" => {
                let new = SigningKey::generate().unwrap();
                authority.list_pointer_key(Some(&new));
                authority.point_to(V1, &new, now_secs() - DAY, 7);
            }
            _ => {
                authority.list_pointer_key(None);
                authority.answer("latest.json", StatusCode::BAD_GATEWAY);
                let job = check(&process).await;
                assert_eq!(job.outcome, JobOutcome::Failed);
                assert!(!job.summary.contains("stale"), "{}", job.summary);
            }
        }
        if case != "given up, seen by itself" {
            let job = check(&other).await;
            assert_eq!(
                job.outcome,
                JobOutcome::Unchanged,
                "{case}: {}",
                job.summary
            );
            process.harvester.follow().await;
        }
        assert!(!process.harvester.is_stale(), "{case}");
    }
}

/// A download that never ends does not hide that the pointer has expired.
#[tokio::test]
async fn a_slow_download_does_not_hide_a_stale_bundle() {
    let (authority, key) = with_pointer().await;
    // both pointers end, with the minute for the clocks, in some seconds
    let issued = now_secs() - 7 * DAY - 60 + 8;
    authority.point_to(V1, &key, issued, 7);
    let started = Container::new(&sqlite()).start(&authority).await.unwrap();
    assert!(!started.harvester.is_stale());
    authority.publish(V2, V2_ISSUED, &authority.key);
    authority.point_to(V2, &key, issued + 1, 7);
    authority.hang(&format!("{V2}/a.ttl"));
    let harvester = Arc::new(started.harvester);
    let follow = harvester.follow_database(Arc::new(Silent)).unwrap();
    let checking = Arc::clone(&harvester);
    let check = tokio::spawn(async move { checking.check(Trigger::Interval).await });
    let deadline = std::time::Instant::now() + Duration::from_secs(25);
    while !harvester.is_stale() {
        assert!(std::time::Instant::now() < deadline, "not said");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!check.is_finished(), "the download is still going on");
    check.abort();
    follow.abort();
}

/// A listener that does nothing.
struct Silent;

impl BundleListener for Silent {
    fn record(&self, _: JobRecord) {}
    fn rules_changed(&self) {}
    fn rules_moved(&self) {}
}

/// The content of a copy counts too, when the version cannot be downloaded.
#[tokio::test]
async fn a_copy_must_have_the_manifest_the_pointer_names() {
    let (authority, key) = with_pointer().await;
    let container = Container::new(&sqlite());
    container.start(&authority).await.unwrap();
    let container = container.on_database_with(None);
    let pointer = Pointer::new(V1, b"another manifest", now_secs(), 7).unwrap();
    authority.serve_pointer(&bundle::sign_pointer(&pointer, &key, &authority.did).unwrap());
    authority.answer(&format!("{V1}/manifest.json"), StatusCode::BAD_GATEWAY);
    let started = container.start(&authority).await.unwrap();
    assert_eq!(started.job.outcome, JobOutcome::Failed);
    assert!(
        started.job.summary.contains("signed pointer names"),
        "{}",
        started.job.summary
    );
}

/// Decision 7: a fixed version does not read the pointer and is never
/// stale.
#[tokio::test]
async fn a_fixed_version_is_never_stale() {
    let (authority, key) = with_pointer().await;
    authority.point_to(V1, &key, now_secs() - 8 * DAY, 7);
    let container = Container::new(&sqlite());
    // a pointer is recorded, and has expired
    container.start(&authority).await.unwrap();
    authority.requested();
    let started = container.start_fixed(&authority, V1).await.unwrap();
    assert!(!started.harvester.is_stale());
    assert_eq!(started.job.outcome, JobOutcome::Succeeded);
    assert_eq!(started.harvester.say_whether_stale(u64::MAX), None);
    let requested = authority.requested();
    assert!(
        !requested.iter().any(|path| path.starts_with("latest")),
        "{requested:?}"
    );
}

/// Decision 10: while the version in use is not trusted, a valid pointer
/// may name an older one; otherwise never.
#[tokio::test]
async fn a_valid_pointer_leads_away_from_a_distrusted_version() {
    for (is_distrusted, is_expired) in [(true, false), (true, true), (false, false)] {
        let authority = Authority::start().await;
        authority.publish(V2, V2_ISSUED, &authority.key);
        let container = Container::new(&sqlite());
        let process = container.start(&authority).await.unwrap();
        assert_eq!(process.harvester.in_use().version, V2);
        if is_distrusted {
            let new = SigningKey::generate().unwrap();
            authority.sign_again(V1, &new);
            authority.list(Some(&new));
        }
        let key = SigningKey::generate().unwrap();
        authority.list_pointer_key(Some(&key));
        let issued = if is_expired {
            now_secs() - 8 * DAY
        } else {
            now_secs()
        };
        authority.point_to(V1, &key, issued, 7);
        let takes_it = is_distrusted && !is_expired;

        let expected = if takes_it { V1 } else { V2 };
        // the running process, and a start of another container
        let database = Arc::clone(&container.database);
        let job = check(&process).await;
        assert_eq!(
            process.harvester.in_use().version,
            expected,
            "{}",
            job.summary
        );
        assert_eq!(
            job.outcome == JobOutcome::Succeeded,
            takes_it,
            "{}",
            job.summary
        );
        assert_eq!(
            process.harvester.is_not_trusted(),
            is_distrusted && !takes_it
        );
        let started = Container::new(&database).start(&authority).await;
        // without a copy of a distrusted version, and without one it may
        // take, a container cannot start
        match started {
            Ok(started) => assert_eq!(started.harvester.in_use().version, expected),
            Err(error) => assert!(is_distrusted && is_expired, "{error}"),
        }
    }
}

/// The two modes of a start with `latest` and a fixed version leave the
/// authority's pointer recorded for the others.
#[tokio::test]
async fn a_fixed_version_leaves_the_recorded_pointer() {
    let (authority, _) = with_pointer().await;
    let container = Container::new(&sqlite());
    container.start(&authority).await.unwrap();
    let before = container.database.bundle_pointer().unwrap();
    assert!(before.is_some());
    let fixed = VersionChoice::Fixed(V1.to_owned());
    container.start_with(&authority, fixed).await.unwrap();
    assert_eq!(container.database.bundle_pointer().unwrap(), before);
}
