// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Why the window cannot show results, and what it may try about that.
//!
//! The issue is the window's vocabulary for a service that is unusable (SVC-03, SVC-04). It
//! carries the condition and the recovery the copy may name, so it is derived from the client
//! error type rather than from a string match on a message.
//!
//! ## Design notes
//! - `ServiceIssue::NotRunning` also covers a registered service whose pipe is not answering yet.
//! - `ServiceIssue::accessibility_key` names an entry of the NFR-11 announcement registry, not a Fluent key; each issue has its own entry.
//! - `should_try_silent_start` allows one silent SCM start per connection-loss episode and never for a missing service, which gets install guidance instead of elevation.
//! - `ServiceBandAction` offers only actions that can change the outcome (SVC-04); issues cleared outside the app make the band name that recovery and offer no control.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceIssue {
    NotRunning,
    NotInstalled,
    ProtocolIncompatible,
    Unauthorized,
    Timeout,
    ConfigConflict,
}

impl ServiceIssue {
    #[cfg(test)]
    pub const ALL: &[ServiceIssue] = &[
        ServiceIssue::NotRunning,
        ServiceIssue::NotInstalled,
        ServiceIssue::ProtocolIncompatible,
        ServiceIssue::Unauthorized,
        ServiceIssue::Timeout,
        ServiceIssue::ConfigConflict,
    ];

    pub fn from_client_error(error: &cairn_client::client::ClientError) -> Self {
        if error.is_protocol_incompatible() {
            ServiceIssue::ProtocolIncompatible
        } else if error.is_unauthorized() {
            ServiceIssue::Unauthorized
        } else if error.is_config_revision_conflict() {
            ServiceIssue::ConfigConflict
        } else if matches!(error, cairn_client::client::ClientError::Timeout) {
            ServiceIssue::Timeout
        } else {
            ServiceIssue::NotRunning
        }
    }

    pub const fn accessibility_key(self) -> &'static str {
        match self {
            ServiceIssue::NotRunning => "service-issue-not-running",
            ServiceIssue::NotInstalled => "service-issue-not-installed",
            ServiceIssue::ProtocolIncompatible => "service-issue-incompatible",
            ServiceIssue::Unauthorized => "service-issue-unauthorized",
            ServiceIssue::Timeout => "service-issue-timeout",
            ServiceIssue::ConfigConflict => "service-issue-config-conflict",
        }
    }

    pub const fn message_key(self) -> &'static str {
        match self {
            ServiceIssue::NotRunning => "service_not_running_title",
            ServiceIssue::NotInstalled => "service_not_installed_title",
            ServiceIssue::ProtocolIncompatible => "service_incompatible_title",
            ServiceIssue::Unauthorized => "service_unauthorized_title",
            ServiceIssue::Timeout => "service_timeout_title",
            ServiceIssue::ConfigConflict => "service_config_conflict_title",
        }
    }
}

pub fn should_try_silent_start(issue: ServiceIssue, already_attempted: bool) -> bool {
    issue == ServiceIssue::NotRunning && !already_attempted
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceBandAction {
    Start,
    Retry,
    None,
}

pub const fn band_action(issue: ServiceIssue, service_installed: bool) -> ServiceBandAction {
    match issue {
        ServiceIssue::NotRunning if service_installed => ServiceBandAction::Start,
        ServiceIssue::NotRunning | ServiceIssue::Timeout => ServiceBandAction::Retry,
        ServiceIssue::NotInstalled
        | ServiceIssue::ProtocolIncompatible
        | ServiceIssue::Unauthorized
        | ServiceIssue::ConfigConflict => ServiceBandAction::None,
    }
}

#[cfg(test)]
mod tests {
    use super::{ServiceIssue, should_try_silent_start};

    #[test]
    fn a_stopped_installed_service_gets_one_silent_start_attempt() {
        assert!(should_try_silent_start(ServiceIssue::NotRunning, false));
        assert!(
            !should_try_silent_start(ServiceIssue::NotRunning, true),
            "a second silent attempt would loop without a user action"
        );
    }

    #[test]
    fn a_timeout_is_its_own_retryable_condition() {
        assert_eq!(
            ServiceIssue::from_client_error(&cairn_client::client::ClientError::Timeout),
            ServiceIssue::Timeout
        );
        assert_eq!(
            ServiceIssue::from_client_error(&cairn_client::client::ClientError::ConnectionClosed),
            ServiceIssue::NotRunning
        );
        let entry = crate::shell::accessibility::control(ServiceIssue::Timeout.accessibility_key());
        assert_eq!(entry.messages, ["service_timeout_title"].as_slice());
    }

    #[test]
    fn each_issue_has_unique_message_and_registered_announcement() {
        let mut messages = std::collections::HashSet::new();
        let mut announcements = std::collections::HashSet::new();
        for issue in ServiceIssue::ALL {
            let msg = issue.message_key();
            assert!(!msg.is_empty(), "{issue:?} must carry a message key");
            assert!(messages.insert(msg), "two issues share message key `{msg}`");
            let a11y_key = issue.accessibility_key();
            assert!(
                announcements.insert(a11y_key),
                "two issues share announcement key `{a11y_key}`"
            );
            let entry = crate::shell::accessibility::control(a11y_key);
            assert_eq!(
                entry.messages,
                [msg].as_slice(),
                "{issue:?} does not speak its registered sentence"
            );
        }
    }
}
