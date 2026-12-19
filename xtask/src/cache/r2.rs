// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::profile::{hex_lower, sha256_hex};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const REGION: &str = "auto";
const SERVICE: &str = "s3";
const MAX_ATTEMPTS: usize = 4;
const BODY_LIMIT: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct R2Client {
    endpoint: Url,
    pub(super) bucket: String,
    access_key_id: String,
    secret_access_key: String,
    agent: ureq::Agent,
    base_path: String,
    host: String,
}

#[derive(Debug)]
pub(super) struct HttpResponse {
    pub(super) status: u16,
    pub(super) headers: BTreeMap<String, String>,
    pub(super) body: Vec<u8>,
}

impl HttpResponse {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

#[derive(Clone, Debug)]
struct SignedRequest {
    path: String,
    headers: BTreeMap<String, String>,
}

impl R2Client {
    pub(crate) fn new(
        endpoint: &str,
        bucket: &str,
        access_key_id: &str,
        secret_access_key: &str,
    ) -> Result<Self, String> {
        let normalized = endpoint.trim().trim_end_matches('/');
        let endpoint = Url::parse(normalized)
            .map_err(|error| format!("Invalid R2 endpoint `{endpoint}`: {error}"))?;
        let host_name = endpoint
            .host_str()
            .ok_or_else(|| format!("R2 endpoint has no host: {endpoint}"))?;
        let host = match endpoint.port() {
            Some(port) => format!("{host_name}:{port}"),
            None => host_name.to_string(),
        };
        let base_path = endpoint.path().trim_end_matches('/').to_string();
        let tls_config = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(90)))
            .max_idle_connections(24)
            .max_idle_connections_per_host(24)
            .tls_config(tls_config)
            .build()
            .into();
        Ok(Self {
            endpoint,
            bucket: bucket.to_string(),
            access_key_id: access_key_id.to_string(),
            secret_access_key: secret_access_key.to_string(),
            agent,
            base_path,
            host,
        })
    }

    fn endpoint_url(&self, path: &str) -> String {
        let scheme = self.endpoint.scheme();
        let port = match self.endpoint.port() {
            Some(port) => format!(":{port}"),
            None => String::new(),
        };
        format!("{scheme}://{}{port}{path}", self.host_without_port())
    }

    fn host_without_port(&self) -> &str {
        self.host
            .rsplit_once(':')
            .map_or(self.host.as_str(), |(host, _)| host)
    }

    fn signed_request(
        &self,
        method: &str,
        key: &str,
        query: &[(&str, &str)],
        headers: &BTreeMap<String, String>,
        body: &[u8],
        now: SystemTime,
    ) -> SignedRequest {
        let (amz_date, date_stamp) = format_amz_date(now);
        let payload_hash = if body.is_empty() {
            EMPTY_SHA256.to_string()
        } else {
            sha256_hex(body)
        };
        let canonical_uri = if key.is_empty() {
            format!("{}/{}", self.base_path, encode_rfc3986(&self.bucket))
        } else {
            format!(
                "{}/{}/{}",
                self.base_path,
                encode_rfc3986(&self.bucket),
                encode_path(key)
            )
        };
        let mut query_pairs = query
            .iter()
            .map(|(name, value)| (encode_rfc3986(name), encode_rfc3986(value)))
            .collect::<Vec<_>>();
        query_pairs.sort();
        let canonical_query = query_pairs
            .into_iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("&");

        let mut normalized = BTreeMap::new();
        normalized.insert("host".to_string(), self.host.trim().to_string());
        normalized.insert("x-amz-content-sha256".to_string(), payload_hash.clone());
        normalized.insert("x-amz-date".to_string(), amz_date.clone());
        for (raw_key, raw_value) in headers {
            normalized.insert(raw_key.to_ascii_lowercase(), raw_value.trim().to_string());
        }
        let sorted_names = normalized.keys().cloned().collect::<Vec<_>>();
        let canonical_headers = sorted_names
            .iter()
            .map(|name| format!("{name}:{}\n", normalized[name]))
            .collect::<Vec<_>>()
            .join("");
        let signed_headers = sorted_names.join(";");
        let canonical_request = [
            method,
            &canonical_uri,
            &canonical_query,
            &canonical_headers,
            &signed_headers,
            &payload_hash,
        ]
        .join("\n");
        let credential_scope = format!("{date_stamp}/{REGION}/{SERVICE}/aws4_request");
        let string_to_sign = [
            "AWS4-HMAC-SHA256",
            &amz_date,
            &credential_scope,
            &sha256_hex(canonical_request.as_bytes()),
        ]
        .join("\n");
        let k_date = hmac_sha256(
            format!("AWS4{}", self.secret_access_key).as_bytes(),
            date_stamp.as_bytes(),
        );
        let k_region = hmac_sha256(&k_date, REGION.as_bytes());
        let k_service = hmac_sha256(&k_region, SERVICE.as_bytes());
        let k_signing = hmac_sha256(&k_service, b"aws4_request");
        let signature = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
        let mut request_headers = normalized;
        request_headers.insert(
            "authorization".to_string(),
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}",
                self.access_key_id
            ),
        );
        let request_path = if canonical_query.is_empty() {
            canonical_uri
        } else {
            format!("{canonical_uri}?{canonical_query}")
        };
        SignedRequest {
            path: request_path,
            headers: request_headers,
        }
    }

    fn single_request(
        &self,
        method: &str,
        key: &str,
        query: &[(&str, &str)],
        headers: &BTreeMap<String, String>,
        body: &[u8],
        timeout_ms: u64,
    ) -> Result<HttpResponse, String> {
        let signed = self.signed_request(method, key, query, headers, body, SystemTime::now());
        let url = self.endpoint_url(&signed.path);
        let timeout = Some(Duration::from_millis(timeout_ms));
        let response = match method {
            "GET" => {
                let mut request = self.agent.get(&url);
                for (name, value) in &signed.headers {
                    request = request.header(name.as_str(), value.as_str());
                }
                request.config().timeout_global(timeout).build().call()
            }
            "HEAD" => {
                let mut request = self.agent.head(&url);
                for (name, value) in &signed.headers {
                    request = request.header(name.as_str(), value.as_str());
                }
                request.config().timeout_global(timeout).build().call()
            }
            "DELETE" => {
                let mut request = self.agent.delete(&url);
                for (name, value) in &signed.headers {
                    request = request.header(name.as_str(), value.as_str());
                }
                request.config().timeout_global(timeout).build().call()
            }
            "POST" | "PUT" => {
                let mut request = if method == "POST" {
                    self.agent.post(&url)
                } else {
                    self.agent.put(&url)
                };
                for (name, value) in &signed.headers {
                    request = request.header(name.as_str(), value.as_str());
                }
                request.config().timeout_global(timeout).build().send(body)
            }
            other => return Err(format!("Unsupported R2 HTTP method {other}")),
        }
        .map_err(|error| format!("R2 {method} {key} failed: {error}"))?;
        let status = response.status().as_u16();
        let mut response_headers = BTreeMap::new();
        for (name, value) in response.headers() {
            if let Ok(value) = value.to_str() {
                response_headers.insert(name.as_str().to_ascii_lowercase(), value.to_string());
            }
        }
        let mut response = response;
        let body = if method == "HEAD" {
            Vec::new()
        } else {
            response
                .body_mut()
                .with_config()
                .limit(BODY_LIMIT)
                .read_to_vec()
                .map_err(|error| format!("R2 {method} {key} body read failed: {error}"))?
        };
        Ok(HttpResponse {
            status,
            headers: response_headers,
            body,
        })
    }

    pub(super) fn raw_request(
        &self,
        method: &str,
        key: &str,
        query: &[(&str, &str)],
        headers: &BTreeMap<String, String>,
        body: &[u8],
        timeout_ms: u64,
    ) -> Result<HttpResponse, String> {
        let mut last_error = String::new();
        for attempt in 1..=MAX_ATTEMPTS {
            match self.single_request(method, key, query, headers, body, timeout_ms) {
                Ok(response) => {
                    if is_retryable_status(response.status) && attempt < MAX_ATTEMPTS {
                        sleep_backoff(attempt);
                        continue;
                    }
                    return Ok(response);
                }
                Err(error) => {
                    last_error = error;
                    if attempt < MAX_ATTEMPTS {
                        sleep_backoff(attempt);
                    }
                }
            }
        }
        Err(last_error)
    }
}

fn sleep_backoff(attempt: usize) {
    let millis = 300u64.saturating_mul(1u64 << attempt.saturating_sub(1).min(8));
    thread::sleep(Duration::from_millis(millis));
}

fn is_retryable_status(status: u16) -> bool {
    status == 408 || status == 429 || (500..=599).contains(&status)
}

pub(super) fn encode_rfc3986(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        let ch = *byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub(super) fn encode_path(key: &str) -> String {
    key.split('/')
        .map(encode_rfc3986)
        .collect::<Vec<_>>()
        .join("/")
}

fn format_amz_date(now: SystemTime) -> (String, String) {
    let seconds = now
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = day_seconds / 3600;
    let minute = (day_seconds % 3600) / 60;
    let second = day_seconds % 60;
    let date_stamp = format!("{year:04}{month:02}{day:02}");
    let amz_date = format!("{date_stamp}T{hour:02}{minute:02}{second:02}Z");
    (amz_date, date_stamp)
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_piece = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_piece + 2) / 5 + 1;
    let month = month_piece + if month_piece < 10 { 3 } else { -9 };
    (
        year + if month <= 2 { 1 } else { 0 },
        month as u32,
        day as u32,
    )
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        block[..32].copy_from_slice(&digest);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner_pad = [0u8; 64];
    let mut outer_pad = [0u8; 64];
    for index in 0..64 {
        inner_pad[index] = block[index] ^ 0x36;
        outer_pad[index] = block[index] ^ 0x5c;
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(data);
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_digest);
    outer.finalize().into()
}

#[cfg(test)]
pub(crate) struct SignRequest<'a> {
    pub(crate) method: &'a str,
    pub(crate) key: &'a str,
    pub(crate) query: &'a [(&'a str, &'a str)],
    pub(crate) headers: &'a BTreeMap<String, String>,
    pub(crate) body: &'a [u8],
    pub(crate) now: SystemTime,
}

#[cfg(test)]
pub(crate) fn canonical_request_for_test(
    endpoint: &str,
    bucket: &str,
    access_key_id: &str,
    secret_access_key: &str,
    request: SignRequest<'_>,
) -> (String, BTreeMap<String, String>) {
    let client = R2Client::new(endpoint, bucket, access_key_id, secret_access_key)
        .expect("valid test endpoint");
    let signed = client.signed_request(
        request.method,
        request.key,
        request.query,
        request.headers,
        request.body,
        request.now,
    );
    (signed.path, signed.headers)
}

#[cfg(test)]
pub(crate) fn hmac_sha256_for_tests(key: &[u8], data: &[u8]) -> [u8; 32] {
    hmac_sha256(key, data)
}

#[cfg(test)]
pub(crate) fn fixed_time(seconds_since_epoch: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds_since_epoch)
}
