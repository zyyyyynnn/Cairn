// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;

fn events(items: Vec<MsiEvent>) -> MsiSession {
    let (sender, events) = std::sync::mpsc::channel();
    for item in items {
        sender.send(item).unwrap();
    }
    MsiSession { events }
}

#[test]
fn progress_is_monotone_and_only_a_success_finishes_the_bar() {
    let worker = events(vec![
        MsiEvent::Progress {
            current: 3,
            total: 0,
        },
        MsiEvent::Action("InstallFiles".into()),
        MsiEvent::Progress {
            current: 42,
            total: 100,
        },
        MsiEvent::Action("InternalAction".into()),
        MsiEvent::Progress {
            current: 2,
            total: 100,
        },
        MsiEvent::Action("StartServices".into()),
        MsiEvent::Progress {
            current: u32::MAX,
            total: 100,
        },
        MsiEvent::Done(Ok(MsiSuccess {
            restart_required: true,
        })),
    ]);
    let mut displayed = Vec::new();
    let (success, incomplete) = pump(Launch::Setup, worker, &mut |p| {
        displayed.push((p.caption, p.percent));
    })
    .unwrap();
    assert!(success.restart_required);
    assert!(!incomplete);
    assert_eq!(
        displayed,
        [
            ("progress_copying", None),
            ("progress_copying", Some(42)),
            ("progress_service", Some(42)),
            ("progress_service", Some(99)),
            ("progress_finishing", Some(100)),
        ]
    );
}

#[test]
fn failures_and_channel_loss_never_report_complete() {
    for failure in [
        None,
        Some(MsiFailure {
            code: 1603,
            kind: FailureKind::Fatal,
            log: "setup.log".into(),
        }),
    ] {
        let mut stream = vec![MsiEvent::Progress {
            current: 12,
            total: 12,
        }];
        stream.extend(failure.clone().map(|e| MsiEvent::Done(Err(e))));
        let mut last = None;
        let result = pump(Launch::Uninstall, events(stream), &mut |p| last = Some(p));
        assert_eq!(result, Err(failure));
        assert_eq!(
            last,
            Some(Progress {
                caption: "uninstall_progress_working",
                percent: Some(99)
            })
        );
    }
}

#[test]
fn unavailable_database_only_offers_discovery_and_damaged_msi_requires_explicit_removal() {
    assert!(matches!(
        discovery_error(),
        Step::Failed {
            action: Some(Action::Rediscover),
            ..
        }
    ));
    assert!(matches!(
        failure(Launch::Uninstall, "error_msi_invalid"),
        Step::Failed {
            action: Some(Action::RemoveFiles),
            ..
        }
    ));
    for key in [
        "error_not_installed",
        "error_no_payload",
        "error_staging",
        "error_msi_platform",
        "error_msi_invalid",
        "error_msi_cleanup_failed",
    ] {
        assert!(matches!(
            failure(Launch::Setup, key),
            Step::Failed { action: None, .. }
        ));
    }
    for key in [
        "error_msi_busy",
        "error_msi_cancelled",
        "error_msi_fatal",
        "error_msi_unknown",
    ] {
        for launch in [Launch::Setup, Launch::Uninstall] {
            assert!(matches!(
                failure(launch, key),
                Step::Failed {
                    action: Some(Action::Retry),
                    ..
                }
            ));
        }
    }
}

#[test]
fn residual_registration_is_disclosed_until_absence_is_confirmed() {
    assert!(registration_remaining(Err(5)));
    assert!(registration_remaining(Ok(vec!["product".into()])));
    assert!(!registration_remaining(Ok(Vec::new())));
}

#[cfg(feature = "setup-preview")]
#[test]
fn a_preview_never_dispatches_a_real_transaction() {
    let mut preview = Session::from_preview(crate::preview::Preview::location());
    assert_eq!(preview.action(), Some(&Action::Install));
    assert_eq!(
        preview.submit(String::new(), |_| panic!("unexpected MSI event")),
        Err("Maintenance previews cannot modify the computer".into())
    );
    assert_eq!(preview.screen(), Screen::Location);
}
