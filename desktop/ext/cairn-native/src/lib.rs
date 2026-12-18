// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

use cairn_client::{ClientError, ServiceSession};
use cairn_desktop::results::{
    prepare_snippets, query_content_highlight_terms, snippet_highlight_ranges,
};
use cairn_protocol::message::{
    FileRowData, IndexCursor, QueryDefaults, QueryDegradedReason, ResponsePayload, SortSpec,
    SourceId,
};
use nsh_core::prelude::*;
use result_icon::ResultIcon;
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub mod desktop;
pub mod index;
pub mod locale;
pub mod recycle_bin;
pub mod result_icon;
pub mod shell;
pub mod update;

const PAGE_SIZE: usize = 128;

#[native_module("cairn-native")]
fn native(registry: &mut Registry) {
    registry
        .module::<Brand>()
        .module::<desktop::DesktopShell>()
        .module::<locale::Locale>()
        .module::<shell::Shell>()
        .class::<index::IndexClient>()
        .class::<index::IndexWatch>()
        .class::<update::UpdateClient>()
        .class::<recycle_bin::RecycleBin>()
        .class::<recycle_bin::BinMatches>()
        .class::<SearchClient>()
        .class::<SearchSnapshot>();
}

/// Cairn branding embedded from the shared artwork.
#[module]
pub struct Brand;

#[module]
impl Brand {
    /// Full-color application icon for the about panel.
    pub fn app_icon() -> String {
        include_str!("../../../../assets/icons/cairn-icon.svg").to_owned()
    }

    /// The installed version used by the update check.
    pub fn version() -> String {
        cairn_desktop::update::current_version()
    }

    /// Project page for the external browser.
    pub fn repository() -> String {
        cairn_desktop::update::REPOSITORY_URL.to_owned()
    }

    /// Returns the monochrome Cairn mark as SVG.
    pub fn mark() -> String {
        include_str!("../../../../assets/icons/cairn-mark.svg").to_owned()
    }

    /// Static artwork for the centered results surface.
    pub fn result_artwork(art: ResultArtwork, dark: bool) -> String {
        match (art, dark) {
            (ResultArtwork::Catalog, false) => {
                include_str!("../../../../assets/illustrations/catalog-light.svg")
            }
            (ResultArtwork::Catalog, true) => {
                include_str!("../../../../assets/illustrations/catalog-dark.svg")
            }
            (ResultArtwork::Terminal, false) => {
                include_str!("../../../../assets/illustrations/terminal-light.svg")
            }
            (ResultArtwork::Terminal, true) => {
                include_str!("../../../../assets/illustrations/terminal-dark.svg")
            }
            (ResultArtwork::Feeder, false) => {
                include_str!("../../../../assets/illustrations/feeder-light.svg")
            }
            (ResultArtwork::Feeder, true) => {
                include_str!("../../../../assets/illustrations/feeder-dark.svg")
            }
        }
        .to_owned()
    }

    /// The typeface used by the Cairn wordmark.
    pub fn wordmark_font() -> Vec<u8> {
        include_bytes!("../../../../assets/fonts/Cormorant-SemiBold.otf").to_vec()
    }
}

#[derive(Debug, Default, Clone, PartialEq, JsObject)]
pub struct SearchOptions {
    pub text: String,
    pub sort: String,
    pub source: Option<u32>,
    pub case_sensitive: bool,
    pub whole_words: bool,
    pub match_path: bool,
    pub regex: bool,
    pub pinyin: bool,
    pub exclude_hidden: bool,
    pub exclude_system: bool,
    pub ignore_punctuation: bool,
    pub ignore_whitespace: bool,
    pub ignore_diacritics: bool,
}

impl SearchOptions {
    fn defaults(&self) -> QueryDefaults {
        QueryDefaults {
            case_sensitive: self.case_sensitive,
            whole_words: self.whole_words,
            match_path: self.match_path,
            is_regex: self.regex,
            pinyin: self.pinyin,
            exclude_hidden: self.exclude_hidden,
            exclude_system: self.exclude_system,
            ignore_punctuation: self.ignore_punctuation,
            ignore_whitespace: self.ignore_whitespace,
            ignore_diacritics: self.ignore_diacritics,
            ..QueryDefaults::default()
        }
    }
}

#[derive(Clone, Copy, PropEnum)]
pub enum ResultArtwork {
    Catalog,
    Terminal,
    Feeder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PropEnum)]
pub enum QueryNotice {
    SessionExpired,
    TooManyTerms,
    Incompatible,
    Unauthorized,
    Unreachable,
    ServiceMissing,
    ServiceStopped,
    Timeout,
    SearchFailed,
    ContentDisabled,
    ContentBuilding,
    ContentUnreadable,
    ContentFailed,
    ContentEmpty,
}

impl From<ClientError> for QueryNotice {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::ServerProtocolError {
                code: cairn_protocol::message::ERROR_CODE_SESSION_EXPIRED,
                ..
            } => Self::SessionExpired,
            ClientError::ServerProtocolError {
                code: cairn_protocol::message::ERROR_CODE_QUERY_TOO_COMPLEX,
                ..
            } => Self::TooManyTerms,
            ClientError::IncompatibleProtocolVersion { .. } => Self::Incompatible,
            ClientError::Unauthorized { .. } => Self::Unauthorized,
            ClientError::Timeout => Self::Timeout,
            ClientError::ConnectionClosed | ClientError::ConnectionPoisoned => Self::Unreachable,
            ClientError::ConnectFailed(_) => {
                use cairn_desktop::service::{self, Availability};
                match service::availability() {
                    Availability::Missing => Self::ServiceMissing,
                    Availability::Stopped if cfg!(feature = "application") => Self::ServiceStopped,
                    _ => Self::Unreachable,
                }
            }
            _ => Self::SearchFailed,
        }
    }
}

async fn empty_content_notice(service: &ServiceSession) -> QueryNotice {
    use cairn_protocol::status::ContentIndexState;
    let Ok(reply) = service.get_content_index_status().await else {
        return QueryNotice::ContentUnreadable;
    };
    let ResponsePayload::ContentIndexStatus { status } = reply.payload else {
        return QueryNotice::ContentUnreadable;
    };
    match status.state {
        ContentIndexState::Ready => QueryNotice::ContentEmpty,
        ContentIndexState::Disabled => QueryNotice::ContentDisabled,
        ContentIndexState::Backfilling { .. } => QueryNotice::ContentBuilding,
        ContentIndexState::Error(_) => QueryNotice::ContentFailed,
    }
}

#[cfg(not(feature = "application"))]
fn synthetic_pipe() -> Option<String> {
    std::env::var("CAIRN_TEST_PIPE")
        .ok()
        .filter(|pipe| !pipe.is_empty())
}

pub(crate) fn default_service_session() -> ServiceSession {
    #[cfg(not(feature = "application"))]
    if let Some(pipe) = synthetic_pipe() {
        return ServiceSession::for_pipe(pipe);
    }
    ServiceSession::default()
}

/// Owns the service connections used by a search window.
#[class]
pub struct SearchClient {
    service: ServiceSession,
}

impl Default for SearchClient {
    fn default() -> Self {
        Self {
            service: default_service_session(),
        }
    }
}

#[class]
impl SearchClient {
    /// Connects lazily on the first request.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a sorted search and retains its first page in Rust.
    pub async fn query(
        this: Instance<Self>,
        id: u32,
        options: SearchOptions,
    ) -> Result<SearchSnapshot, String> {
        let service = this.with(|client| client.service.clone());
        let sort = SortSpec::parse_clause(&options.sort).map_err(|err| err.to_string())?;
        let result = background(async move {
            let reply = service
                .query(
                    u64::from(id),
                    &options.text,
                    options.defaults(),
                    &sort,
                    PAGE_SIZE,
                    options.source.map(SourceId),
                )
                .await?;
            let ResponsePayload::QueryResult {
                session_id,
                index_cursor,
                total_matches,
                total_bytes,
                first_page,
                degraded,
                ..
            } = reply.payload
            else {
                return Err(QueryNotice::SearchFailed);
            };
            if total_matches == 0
                && !cairn_core::syntax::parse_query_with(options.text.trim(), &options.defaults())
                    .extract_content_queries()
                    .is_empty()
            {
                return Err(empty_content_notice(&service).await);
            }
            Ok(Matches {
                index_cursor,
                service,
                session_id,
                count: u32::try_from(total_matches).map_err(|_| QueryNotice::SearchFailed)?,
                total_bytes,
                degraded,
                options,
                terms: OnceLock::new(),
                pages: BTreeMap::from([(0, prepare_page(first_page))]),
            })
        })
        .await
        .map_err(|err| err.to_string())?;
        Ok(SearchSnapshot { result })
    }

    /// Releases the cached pipes. Requests already sent finish on their own session.
    pub fn release(&mut self) {
        self.service = default_service_session();
    }

    /// Cancels an outstanding request over its independent control connection.
    pub async fn cancel(this: Instance<Self>, id: u32) -> Result<(), String> {
        let service = this.with(|client| client.service.clone());
        service
            .cancel(u64::from(id))
            .await
            .map(|_| ())
            .map_err(|err| err.to_string())
    }
}

/// Half-open match range measured in Unicode scalar values.
#[derive(Debug, Default, Clone, Copy, PartialEq, JsObject)]
pub struct HighlightRange {
    pub start: u32,
    pub end: u32,
}

pub(crate) fn char_ranges(text: &str, ranges: &[(usize, usize)]) -> Vec<HighlightRange> {
    ranges
        .iter()
        .filter(|&&(start, end)| {
            start < end && text.is_char_boundary(start) && text.is_char_boundary(end)
        })
        .map(|&(start, end)| HighlightRange {
            start: text[..start].chars().count() as u32,
            end: text[..end].chars().count() as u32,
        })
        .collect()
}

#[derive(Debug, Default, Clone, PartialEq, JsObject)]
pub struct SearchRow {
    pub name: String,
    pub path: String,
    pub size: String,
    pub modified: String,
    pub directory: bool,
    pub icon: ResultIcon,
    pub snippet_count: u32,
    pub payload: Option<String>,
    pub bin_key: Option<String>,
    pub created: Option<String>,
    pub details: Option<PropertyCells>,
    pub name_highlights: Vec<HighlightRange>,
    pub path_highlights: Vec<HighlightRange>,
}

#[derive(Debug, Default, Clone, PartialEq, JsObject)]
pub struct PropertyCells {
    pub length: String,
    pub author: String,
    pub tags: String,
    pub dimensions: String,
    pub framerate: String,
}

#[derive(Debug, Default, Clone, PartialEq, JsObject)]
pub struct ContentSnippet {
    pub text: String,
    pub highlights: Vec<HighlightRange>,
}

fn prepare_page(mut rows: Vec<FileRowData>) -> Vec<FileRowData> {
    for row in &mut rows {
        if !row.snippets.is_empty() {
            row.snippets = prepare_snippets(&row.snippets);
        }
    }
    rows
}

/// Indexed rows from one service query.
#[class]
pub struct SearchSnapshot {
    result: Result<Matches, QueryNotice>,
}

struct Matches {
    index_cursor: IndexCursor,
    service: ServiceSession,
    session_id: u64,
    count: u32,
    total_bytes: u64,
    degraded: Option<QueryDegradedReason>,
    options: SearchOptions,
    terms: OnceLock<Vec<String>>,
    pages: BTreeMap<usize, Vec<FileRowData>>,
}

impl Matches {
    fn record(&self, index: u32) -> Option<&FileRowData> {
        let index = index as usize;
        self.pages.get(&(index / PAGE_SIZE))?.get(index % PAGE_SIZE)
    }
}

#[class]
impl SearchSnapshot {
    /// A query-level message replaces the entire listing.
    #[getter]
    pub fn notice(&self) -> Option<QueryNotice> {
        self.result.as_ref().err().copied()
    }

    /// Opaque equality token for the index that produced these rows.
    #[getter]
    pub fn index_version(&self) -> Option<String> {
        self.result
            .as_ref()
            .ok()
            .map(|m| index::version(m.index_cursor))
    }

    /// The listing is usable, but the requested file properties are not indexed.
    #[getter]
    pub fn property_index_disabled(&self) -> bool {
        matches!(
            self.result.as_ref().ok().and_then(|m| m.degraded.as_ref()),
            Some(QueryDegradedReason::PropertyIndexDisabled { .. })
        )
    }

    /// Reads matched excerpts without fetching another page or opening the file.
    pub fn preview(&self, index: u32) -> Vec<ContentSnippet> {
        let Ok(matches) = &self.result else {
            return Vec::new();
        };
        let Some(row) = matches.record(index) else {
            return Vec::new();
        };
        let terms = matches.terms.get_or_init(|| {
            query_content_highlight_terms(&matches.options.text, &matches.options.defaults())
        });
        row.snippets
            .iter()
            .map(|text| ContentSnippet {
                text: text.clone(),
                highlights: char_ranges(text, &snippet_highlight_ranges(text, terms)),
            })
            .collect()
    }

    /// Maximum number of rows read from the service at a time.
    #[getter]
    pub fn page_size(&self) -> u32 {
        PAGE_SIZE as u32
    }

    #[getter]
    /// Total number of matches, including pages still held by the service.
    pub fn count(&self) -> u32 {
        self.result.as_ref().map_or(0, |matches| matches.count)
    }

    #[getter]
    /// Formatted size of the matched set from the service.
    pub fn total_size(&self) -> Option<String> {
        let bytes = self.result.as_ref().ok()?.total_bytes;
        (bytes > 0).then(|| cairn_core::format_size_bytes(bytes))
    }

    /// Reads one cached row by its absolute index.
    pub fn row(&self, index: u32) -> Option<SearchRow> {
        let row = self.result.as_ref().ok()?.record(index)?;
        Some(SearchRow {
            name: row.name.clone(),
            path: row.path.clone(),
            size: cairn_core::format_size_bytes(row.size),
            modified: display_time(row.modified_ts),
            directory: row.is_dir,
            icon: ResultIcon::resolve(&row.name, "", row.is_dir),
            snippet_count: row.snippets.len() as u32,
            payload: None,
            bin_key: None,
            created: Some(display_time(row.created_ts)),
            name_highlights: char_ranges(&row.name, &row.name_highlights),
            path_highlights: char_ranges(&row.path, &row.path_highlights),
            details: row.properties.as_ref().map(|props| {
                use cairn_core::format::*;
                PropertyCells {
                    length: format_length_ms(props.length_ms),
                    author: format_property_text(props.author.as_deref()).to_owned(),
                    tags: format_property_text(props.tags.as_deref()).to_owned(),
                    dimensions: format_dimensions(props.dimensions),
                    framerate: format_framerate_mfps(props.framerate_mfps),
                }
            }),
        })
    }

    /// Fetches the page containing the given index. Returns false when the session expired.
    pub async fn load(this: Instance<Self>, index: u32) -> Result<bool, String> {
        let page = index as usize / PAGE_SIZE;
        let Some((service, session_id, count)) = this.with(|snapshot| {
            let snapshot = snapshot.result.as_ref().ok()?;
            (index < snapshot.count && !snapshot.pages.contains_key(&page)).then(|| {
                (
                    snapshot.service.clone(),
                    snapshot.session_id,
                    snapshot.count as usize,
                )
            })
        }) else {
            return Ok(true);
        };
        let offset = page * PAGE_SIZE;
        let limit = PAGE_SIZE.min(count - offset);
        let reply =
            match background(async move { service.get_rows(session_id, offset, limit).await })
                .await
                .map_err(|err| err.to_string())?
            {
                Ok(reply) => reply,
                Err(err)
                    if err.server_protocol_code()
                        == Some(cairn_protocol::message::ERROR_CODE_SESSION_EXPIRED) =>
                {
                    return Ok(false);
                }
                Err(err) => return Err(err.to_string()),
            };
        let ResponsePayload::RowsResult { rows, .. } = reply.payload else {
            return Err("Unexpected page response".into());
        };
        if rows.len() != limit {
            return Err("Incomplete search result page".into());
        }
        this.with_mut(|snapshot| {
            if let Ok(matches) = &mut snapshot.result {
                matches.pages.insert(page, prepare_page(rows));
            }
        });
        Ok(true)
    }
}

fn display_time(timestamp: i64) -> String {
    #[cfg(windows)]
    if timestamp != 0
        && let Some((year, month, day, hour, minute)) =
            cairn_desktop::win32::local_datetime_from_unix_seconds(
                cairn_core::time::timestamp_to_unix_seconds(timestamp),
            )
    {
        return format!("{year:04}.{month:02}.{day:02} {hour:02}:{minute:02}");
    }
    String::new()
}

#[test]
fn preview_uses_the_matching_page_and_unicode_character_offsets() {
    let row = FileRowData {
        name: "报告.pdf".into(),
        snippets: [
            " 𐐀架构 Alpha ",
            "  ",
            "𐐀架构 Alpha",
            "Beta",
            "架构",
            "fourth",
        ]
        .map(String::from)
        .to_vec(),
        ..FileRowData::default()
    };
    let snapshot = SearchSnapshot {
        result: Ok(Matches {
            index_cursor: IndexCursor::ZERO,
            service: ServiceSession::default(),
            session_id: 1,
            count: PAGE_SIZE as u32 + 1,
            total_bytes: 0,
            degraded: None,
            pages: BTreeMap::from([(1, prepare_page(vec![row]))]),
            options: SearchOptions {
                text: "content:alpha !content:Beta content:架构".into(),
                ..SearchOptions::default()
            },
            terms: OnceLock::new(),
        }),
    };
    let index = PAGE_SIZE as u32;
    assert!(snapshot.preview(index - 1).is_empty());
    let result = snapshot.row(index).unwrap();
    assert_eq!(result.icon, ResultIcon::FileText);
    assert_eq!(result.snippet_count, 3);
    let snippets = snapshot.preview(index);
    assert_eq!(
        snippets.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
        ["𐐀架构 Alpha", "Beta", "架构"]
    );
    assert_eq!(
        snippets[0].highlights,
        [
            HighlightRange { start: 1, end: 3 },
            HighlightRange { start: 4, end: 9 }
        ]
    );
    assert!(snippets[1].highlights.is_empty());
}

#[test]
fn highlight_offsets_round_trip_nonempty_utf8_slices() {
    let text = "a中𐐀e\u{301}";
    for start in 0..=text.len() + 1 {
        for end in 0..=text.len() + 1 {
            let spans = char_ranges(text, &[(start, end)]);
            let expected = text.get(start..end).filter(|s| !s.is_empty());
            let actual = spans.first().map(|span| {
                text.chars()
                    .skip(span.start as usize)
                    .take((span.end - span.start) as usize)
                    .collect::<String>()
            });
            assert_eq!(actual.as_deref(), expected, "{start}..{end}");
        }
    }
}
