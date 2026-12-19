// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::store::{DeleteFailure, ListedObject};
use quick_xml::Reader;
use quick_xml::escape::unescape;
use quick_xml::events::Event;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn escape_xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub(super) fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    unescape(&xml[start..end])
        .ok()
        .map(std::borrow::Cow::into_owned)
}

pub(super) struct ListPage {
    pub(super) items: Vec<ListedObject>,
    pub(super) next: Option<String>,
}

pub(super) fn parse_list_objects(xml: &str) -> Result<ListPage, String> {
    #[derive(Default)]
    struct Pending {
        key: Option<String>,
        size: Option<u64>,
        last_modified: String,
    }
    let mut reader = Reader::from_str(xml);
    let mut items = Vec::new();
    let mut complete = false;
    let mut current: Option<Pending> = None;
    let mut field: Option<String> = None;
    let mut text = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                let name = start.local_name().as_ref().to_string();
                if name == "Contents" {
                    current = Some(Pending::default());
                } else if current.is_some() {
                    field = Some(name);
                    text.clear();
                }
            }
            Ok(Event::Text(value)) => {
                if field.is_some() {
                    text.push_str(&unescape(&value).map_err(|error| error.to_string())?);
                }
            }
            Ok(Event::GeneralRef(value)) => {
                if field.is_some() {
                    text.push_str(&resolve_xml_ref(&value));
                }
            }
            Ok(Event::End(end)) => {
                let name = end.local_name().as_ref().to_string();
                if name == "ListBucketResult" {
                    complete = true;
                } else if name == "Contents" {
                    let object = current
                        .take()
                        .ok_or("R2 listing has an incomplete object")?;
                    items.push(ListedObject {
                        key: object
                            .key
                            .filter(|key| !key.is_empty())
                            .ok_or("Missing R2 object key")?,
                        size: object.size.ok_or("Missing R2 object size")?,
                        last_modified: object.last_modified,
                    });
                } else if field.as_deref() == Some(name.as_str())
                    && let Some(pending) = current.as_mut()
                {
                    match name.as_str() {
                        "Key" => pending.key = Some(std::mem::take(&mut text)),
                        "Size" => {
                            pending.size =
                                Some(text.trim().parse().map_err(|_| "Invalid R2 object size")?)
                        }
                        "LastModified" => pending.last_modified = std::mem::take(&mut text),
                        _ => {}
                    }
                    field = None;
                    text.clear();
                }
            }
            Err(error) => return Err(format!("Invalid R2 listing: {error}")),
            Ok(Event::Eof) => break,
            _ => {}
        }
    }
    if !complete {
        return Err("Incomplete R2 listing".into());
    }
    let next = match extract_xml_tag(xml, "IsTruncated").as_deref() {
        Some("false") => None,
        Some("true") => Some(
            extract_xml_tag(xml, "NextContinuationToken")
                .filter(|token| !token.is_empty())
                .ok_or("Missing R2 continuation token")?,
        ),
        _ => return Err("Invalid R2 listing pagination".into()),
    };
    Ok(ListPage { items, next })
}

pub(super) fn parse_delete_objects(
    xml: &str,
    requested: &[String],
) -> (Vec<String>, Vec<DeleteFailure>) {
    let requested_set = requested.iter().cloned().collect::<BTreeSet<_>>();
    let mut deleted = Vec::new();
    let mut failed_keys = BTreeSet::new();
    let mut failures = Vec::new();
    let mut reader = Reader::from_str(xml);
    let mut block: Option<(String, BTreeMap<String, String>, String)> = None;
    let mut field: Option<String> = None;
    let mut text = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                let name = start.local_name().as_ref().to_string();
                if name == "Deleted" || name == "Error" {
                    block = Some((name, BTreeMap::new(), String::new()));
                } else if block.is_some() {
                    field = Some(name);
                    text.clear();
                }
            }
            Ok(Event::Text(value)) => {
                if field.is_some() {
                    text.push_str(&unescape(&value).unwrap_or_default());
                }
            }
            Ok(Event::GeneralRef(value)) => {
                if field.is_some() {
                    text.push_str(&resolve_xml_ref(&value));
                }
            }
            Ok(Event::End(end)) => {
                let name = end.local_name().as_ref().to_string();
                if let Some((kind, mut fields, _)) = block.take() {
                    if name == kind {
                        let key = fields.remove("Key").unwrap_or_default();
                        if kind == "Error" {
                            let code = fields
                                .remove("Code")
                                .unwrap_or_else(|| "unknown".to_string());
                            if requested_set.contains(&key) {
                                failed_keys.insert(key.clone());
                            }
                            failures.push(DeleteFailure { key, code });
                        } else {
                            fields.clear();
                            if requested_set.contains(&key) && !deleted.contains(&key) {
                                deleted.push(key);
                            }
                        }
                    } else {
                        if field.as_deref() == Some(name.as_str()) {
                            fields.insert(name.clone(), std::mem::take(&mut text));
                            field = None;
                        }
                        block = Some((kind, fields, String::new()));
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    let filtered_deleted = deleted
        .into_iter()
        .filter(|key| !failed_keys.contains(key))
        .collect();
    (filtered_deleted, failures)
}

fn resolve_xml_ref(value: &str) -> String {
    if let Some(hex) = value
        .strip_prefix("#x")
        .or_else(|| value.strip_prefix("#X"))
    {
        return u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map_or_else(String::new, |ch| ch.to_string());
    }
    if let Some(dec) = value.strip_prefix('#') {
        return dec
            .parse::<u32>()
            .ok()
            .and_then(char::from_u32)
            .map_or_else(String::new, |ch| ch.to_string());
    }
    match value {
        "amp" => "&".to_string(),
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "quot" => "\"".to_string(),
        "apos" => "'".to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
pub(crate) fn parse_delete_objects_for_tests(
    xml: &str,
    requested: &[String],
) -> (Vec<String>, Vec<DeleteFailure>) {
    parse_delete_objects(xml, requested)
}
