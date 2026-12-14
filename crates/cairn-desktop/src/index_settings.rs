// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

use cairn_client::{ClientError, ServiceSession};
use cairn_protocol::message::ResponsePayload;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct IndexSettings {
    pub content_index_enabled: bool,
    pub property_index_enabled: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Read(#[from] toml::de::Error),
    #[error(transparent)]
    Encode(#[from] toml::ser::Error),
}

async fn live_config(session: &ServiceSession) -> Result<(String, u64), ClientError> {
    match session.get_config().await?.payload {
        ResponsePayload::ConfigResult {
            config_toml,
            revision,
        } => Ok((config_toml, revision)),
        _ => Err(ClientError::UnexpectedResponse),
    }
}

pub async fn read(session: &ServiceSession) -> Result<IndexSettings, SettingsError> {
    let (document, _) = live_config(session).await?;
    Ok(toml::from_str(&document)?)
}

fn edit_content(document: &str, enabled: bool) -> Result<String, SettingsError> {
    let mut settings = document.parse::<toml::Table>()?;
    settings.insert(
        "content_index_enabled".to_string(),
        toml::Value::Boolean(enabled),
    );
    Ok(toml::to_string_pretty(&settings)?)
}

fn acknowledgement(reply: Result<(bool, String), ClientError>) -> Result<(), SettingsError> {
    match reply? {
        (true, _) => Ok(()),
        (false, reason) => Err(SettingsError::Refused(reason)),
    }
}

pub async fn set_content(session: &ServiceSession, enabled: bool) -> Result<(), SettingsError> {
    let (document, revision) = live_config(session).await?;
    let updated = edit_content(&document, enabled)?;
    acknowledgement(session.submit_service_config(&updated, revision).await)
}

pub async fn clear_content(session: &ServiceSession) -> Result<(), SettingsError> {
    match session.clear_content_index().await?.payload {
        ResponsePayload::ClearContentIndexAck { success: true } => Ok(()),
        ResponsePayload::ClearContentIndexAck { success: false } => Err(SettingsError::Refused(
            "The service did not accept the content index clear".into(),
        )),
        _ => Err(ClientError::UnexpectedResponse.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_answers_map_to_the_right_state() {
        acknowledgement(Ok((true, "applied".to_string()))).unwrap();
        assert!(matches!(
            acknowledgement(Ok((false, "invalid document".to_string()))),
            Err(SettingsError::Refused(reason)) if reason == "invalid document"
        ));
        assert!(matches!(
            acknowledgement(Err(ClientError::Unauthorized {
                message: "admin_only_query is administrator-only".to_string()
            })),
            Err(SettingsError::Client(ClientError::Unauthorized { .. }))
        ));
        assert!(matches!(
            acknowledgement(Err(ClientError::ConfigRevisionConflict {
                message: "service configuration changed since it was read".to_string()
            })),
            Err(SettingsError::Client(
                ClientError::ConfigRevisionConflict { .. }
            ))
        ));
        assert!(matches!(
            acknowledgement(Err(ClientError::ConnectionClosed)),
            Err(SettingsError::Client(ClientError::ConnectionClosed))
        ));
    }

    #[test]
    fn toggling_the_content_index_keeps_every_other_field() {
        let live = r#"admin_only_query = false
content_index_enabled = false
property_index_enabled = true
content_index_max_bytes = 10485760
excluded_drives = ['F']
excluded_paths = ["$Recycle.Bin", "System Volume Information"]
"#;

        let updated = edit_content(live, true).unwrap();
        let flags: IndexSettings = toml::from_str(&updated).unwrap();
        assert!(flags.content_index_enabled && flags.property_index_enabled);
        let document = updated.parse::<toml::Table>().unwrap();

        assert_eq!(document["content_index_enabled"].as_bool(), Some(true));
        assert_eq!(
            document["excluded_paths"].as_array().unwrap().len(),
            2,
            "exclusion rules must survive the round trip: {updated}"
        );
        assert_eq!(document["excluded_drives"].as_array().unwrap().len(), 1);
        assert_eq!(
            document["content_index_max_bytes"].as_integer(),
            Some(10485760)
        );
        assert_eq!(document["admin_only_query"].as_bool(), Some(false));

        let set_false = edit_content(&updated, false).unwrap();
        assert_eq!(
            set_false.parse::<toml::Table>().unwrap()["content_index_enabled"].as_bool(),
            Some(false),
            "the switch can turn the setting back off explicitly"
        );
        let set_false_again = edit_content(&set_false, false).unwrap();
        assert_eq!(
            set_false_again.parse::<toml::Table>().unwrap()["content_index_enabled"].as_bool(),
            Some(false),
            "a retry is idempotent: it writes the requested state, not a flip"
        );
    }

    #[test]
    fn an_unparsable_live_configuration_is_refused() {
        let error = edit_content("not = = valid toml", true)
            .expect_err("unparsable input must not produce a document");
        assert!(matches!(error, SettingsError::Read(_)));
        assert!(!error.to_string().is_empty());
    }
}
