//! Files as tables: the `UrlTableFactory` behind `SELECT * FROM 'file.parquet'`.
//!
//! This does what DataFusion's `DynamicListTableFactory` (installed by
//! `SessionContext::enable_url_table`) does, plus four things it does not:
//!
//! - registers the object store for a URL the first time it is read (as
//!   datafusion-cli's `DynamicObjectStoreCatalog` does);
//! - expands globs in URLs, not just in local paths (see [`crate::paths`]);
//! - reads `.jsonl` and `.ndjson` files (and `.jsonl.gz`, …) as
//!   newline-delimited JSON, as DataFusion reads `.json`;
//! - reports why a location could not be opened. DataFusion's factory turns any
//!   failure into "table not found", which hides a missing file or an unknown
//!   extension.
//!
//! [`open_files`] is the same with options: what `read_csv(...)` and its
//! siblings plan (see [`crate::read_functions`]).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, Weak};

use async_trait::async_trait;
use datafusion::arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use datafusion::catalog::Session;
use datafusion::catalog::{TableProvider, TableProviderFactory, UrlTableFactory};
use datafusion::common::parsers::CompressionTypeVariant;
use datafusion::common::{DFSchema, GetExt};
use datafusion::datasource::file_format::csv::CsvFormat;
use datafusion::datasource::file_format::json::JsonFormatFactory;
use datafusion::datasource::file_format::{FileFormat as DataFusionFileFormat, FileFormatFactory};
use datafusion::datasource::listing::{
    ListingOptions, ListingTable, ListingTableConfig, ListingTableUrl,
};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::context::SessionState;
use datafusion::logical_expr::{CreateExternalTable, ExprSchemable};
use datafusion::sql::sqlparser::parser::Parser;
use datafusion::sql::sqlparser::tokenizer::Token;
use futures::StreamExt;
use parking_lot::RwLock;

use crate::error::{matched, user_message, CSV_COLUMNS_HINT};
use crate::paths::{looks_like_location, session_table_url};
use crate::stores::ensure_object_store;

/// Opens a location named in `FROM` as a listing table.
#[derive(Debug, Default)]
pub(crate) struct FileTableFactory {
    /// The session this factory belongs to, set once the session is built.
    session: OnceLock<Weak<RwLock<SessionState>>>,
}

impl FileTableFactory {
    pub(crate) fn attach(&self, session: Weak<RwLock<SessionState>>) {
        let _ = self.session.set(session);
    }
}

#[async_trait]
impl UrlTableFactory for FileTableFactory {
    async fn try_new(&self, name: &str) -> Result<Option<Arc<dyn TableProvider>>> {
        if !looks_like_location(name) {
            return Ok(None);
        }
        let state = self
            .session
            .get()
            .and_then(Weak::upgrade)
            .map(|state| state.read().clone())
            .ok_or_else(|| DataFusionError::Internal("the session has been dropped".into()))?;
        open_file_table(&state, name).await.map(Some)
    }
}

/// Open `location` (a path, glob, directory or URL) as a listing table. The
/// format and compression come from the file extension; Hive-style partition
/// directories (`year=2024/`) become columns. A relative path is relative to
/// the session's root ([`crate::paths::Root`]), or with none to the current
/// directory, in a session with a database too: a stored
/// definition's paths are made relative to the database's directory when it is
/// stored, and resolved against it on replay (see [`crate::database`]).
pub async fn open_file_table(
    state: &SessionState,
    location: &str,
) -> Result<Arc<dyn TableProvider>> {
    open_files(state, &[location.to_string()], &FileOptions::default()).await
}

/// A file format Ursa reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    Parquet,
    Csv,
    /// Newline-delimited JSON, or a JSON array of objects with
    /// [`FileOptions::newline_delimited`] `false`.
    Json,
    Arrow,
}

impl FileFormat {
    /// The format a file extension names (without its dot or compression
    /// suffix). `json`, `jsonl` and `ndjson` are all newline-delimited JSON.
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "parquet" => Some(Self::Parquet),
            "csv" => Some(Self::Csv),
            "json" | "jsonl" | "ndjson" => Some(Self::Json),
            "arrow" => Some(Self::Arrow),
            _ => None,
        }
    }

    /// The extension DataFusion registers the format's factory under.
    fn factory(self) -> &'static str {
        match self {
            Self::Parquet => "parquet",
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Arrow => "arrow",
        }
    }

    /// Whether the format's files are compressed whole (`.csv.gz`).
    fn compressible(self) -> bool {
        matches!(self, Self::Csv | Self::Json)
    }
}

/// How to read files, beyond what their extension says: the options of
/// `read_csv(...)` and its siblings. `None` leaves a choice to the extension
/// or to the session's defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileOptions {
    /// The format, whatever the extension.
    pub format: Option<FileFormat>,
    /// The compression of CSV or JSON files, whatever the extension.
    pub compression: Option<CompressionTypeVariant>,
    /// CSV: whether the first line is a header.
    pub has_header: Option<bool>,
    /// CSV: the field delimiter.
    pub delimiter: Option<u8>,
    /// CSV: the quote character, or `Some(None)` for no quoting.
    pub quote: Option<Option<u8>>,
    /// CSV: the SQL types of some columns, by name, in place of the types
    /// inferred from the first rows.
    pub types: Vec<(String, String)>,
    /// CSV: the names and SQL types of all the columns, in the file's order.
    /// Nothing is inferred, and a header line is skipped.
    pub columns: Option<Vec<(String, String)>>,
    /// CSV: the names of the first columns, in the file's order, in place of
    /// the header's or of `column0`, `column1`, …. Types are still inferred.
    pub names: Vec<String>,
    /// CSV: the texts that stand for NULL, besides an empty field.
    pub null_strings: Vec<String>,
    /// CSV: every column is text; nothing is inferred.
    pub all_varchar: bool,
    /// CSV: how many lines at the start of each file are not data (a title, a
    /// comment). A header, if any, is the line after them.
    pub skip: usize,
    /// JSON: one object per line (`true`), or one array of objects (`false`).
    pub newline_delimited: Option<bool>,
    /// Whether `key=value` directories are partition columns: `None` when
    /// the paths look like it, `Some(true)` an error if they do not, and
    /// `Some(false)` never (see [`crate::hive`]).
    pub hive_partitioning: Option<bool>,
}

/// Open `locations` (paths, globs, directories or URLs) as one listing table,
/// read as `options` say. What `options` leaves open comes from the extension
/// of the first file found, as DataFusion infers it; a directory or glob
/// lists only the files with that extension. Each location must name a file.
pub async fn open_files(
    state: &SessionState,
    locations: &[String],
    options: &FileOptions,
) -> Result<Arc<dyn TableProvider>> {
    let shown = locations.join("', '");
    crate::stores::sync_cache_settings(state.config());
    // Each location's URL and first file, all at once: over object storage
    // each is a round trip (a HEAD, or a listing), and a list of 15 remote
    // files asked one after another waited 15 of them (URSA-156).
    let mut resolving = Vec::with_capacity(locations.len());
    for location in locations {
        resolving.push(resolve_location(state, location));
    }
    let resolved = futures::future::try_join_all(resolving).await?;
    let mut urls = Vec::with_capacity(locations.len());
    let mut first_file = None;
    // Each location's first file's extensions (`.jsonl.gz`), to list by.
    let mut extensions = Vec::with_capacity(locations.len());
    // Each location's file, when it names one file (not a directory or glob).
    let mut single_files = Vec::with_capacity(locations.len());
    for Resolved {
        url,
        ext,
        suffix,
        single_file,
    } in resolved
    {
        single_files.push(single_file);
        // A directory or glob lists the files with the first file's extension
        // and compression suffix, as DataFusion's `infer_options` does; a file
        // whose extension names no format (`read_csv('data.txt')`) by its own.
        extensions.push(match (&ext, &suffix) {
            (Some(ext), Some(suffix)) => format!(".{ext}.{suffix}"),
            (Some(ext), None) => format!(".{ext}"),
            (None, _) => String::new(),
        });
        first_file.get_or_insert((ext, suffix));
        urls.push(url);
    }
    let (ext, suffix) =
        first_file.ok_or_else(|| DataFusionError::Plan("no file to read".into()))?;
    let named = ext.as_deref().and_then(FileFormat::from_extension);
    if options.skip > 0 {
        let compressed = match options.compression {
            Some(c) => c != CompressionTypeVariant::UNCOMPRESSED,
            None => suffix.is_some(),
        };
        if compressed {
            return Err(DataFusionError::Plan(format!(
                "read_csv(skip =>) does not read compressed files yet, and '{shown}' is one; \
                 decompress it first, or read it with header => false and drop the first rows \
                 with WHERE"
            )));
        }
        for url in &mut urls {
            *url = crate::skipped_lines::url_of(state.runtime_env(), url, options.skip)?;
        }
    }
    let format = options.format.or(named).ok_or_else(|| {
        DataFusionError::Plan(format!(
            "cannot tell the format of '{shown}' from its extension; Ursa reads .parquet, \
             .csv, .json, .jsonl, .ndjson and .arrow files, and compressed CSV and JSON (.gz, \
             .bz2, .xz, .zst). read_parquet(), read_csv() and read_json() read a file \
             whatever its extension"
        ))
    })?;
    let mut format_options = HashMap::new();
    let mut set = |key: &str, value: String| {
        format_options.insert(format!("format.{key}"), value);
    };
    if format.compressible() {
        let compression = match (options.compression, &suffix) {
            (Some(c), _) => Some(c),
            (None, Some(s)) => Some(s.parse::<CompressionTypeVariant>()?),
            (None, None) => None,
        };
        if let Some(c) = compression {
            set("compression", compression_name(c));
        }
    }
    if format == FileFormat::Csv {
        if let Some(header) = options.has_header {
            set("has_header", header.to_string());
        }
        if let Some(delimiter) = options.delimiter {
            set("delimiter", char::from(delimiter).to_string());
        }
        if let Some(Some(quote)) = options.quote {
            set("quote", char::from(quote).to_string());
        }
        if !options.null_strings.is_empty() {
            set("null_regex", null_regex(&options.null_strings));
        }
    }
    if format == FileFormat::Json {
        if let Some(newline_delimited) = options.newline_delimited {
            set("newline_delimited", newline_delimited.to_string());
        }
    }
    let file_format = state
        .get_file_format_factory(format.factory())
        .ok_or_else(|| {
            DataFusionError::Internal(format!("no {} file format factory", format.factory()))
        })?
        .create(state, &format_options)?;
    let file_format = match file_format.downcast_ref::<CsvFormat>() {
        Some(csv) if options.quote == Some(None) => Arc::new(
            CsvFormat::default()
                .with_options(csv.options().clone())
                .with_quote(NO_QUOTE),
        ),
        _ => file_format,
    };
    let columns = match &options.columns {
        Some(columns) => Some(declared_schema(state, columns)?),
        None => None,
    };
    // One listing extension for all the locations: theirs if they agree
    // (`['a.jsonl', 'b.ndjson']` do not), else none.
    let extension = if extensions.windows(2).all(|w| w[0] == w[1]) {
        extensions.swap_remove(0)
    } else {
        String::new()
    };
    let listing = ListingOptions::new(file_format).with_file_extension(extension);
    let failed = |e: &DataFusionError| {
        let e = explain(&shown, e);
        let message = user_message(&e);
        if format == FileFormat::Csv && message.contains(matched::MERGE_FIELD) {
            return DataFusionError::Plan(format!("{message}; {CSV_COLUMNS_HINT}"));
        }
        e
    };
    // A list of files (or one file) with the same `key=value` directories:
    // partition columns from each file's path, as DuckDB gives them (URSA-155).
    let files: Option<Vec<String>> = single_files.into_iter().collect();
    if let (Some(files), false) = (files, options.hive_partitioning == Some(false)) {
        let paths: Vec<&str> = files.iter().map(String::as_str).collect();
        match crate::hive::shared_partitions(&paths) {
            Some((keys, values)) => {
                let mut config = ListingTableConfig::new_with_multi_paths(urls.clone())
                    .with_listing_options(listing.clone());
                if let Some(columns) = &columns {
                    config = config.with_schema(Arc::clone(columns));
                }
                let file_schema = config
                    .infer_schema(state)
                    .await
                    .map_err(|e| failed(&e))?
                    .file_schema
                    .ok_or_else(|| DataFusionError::Internal("no schema inferred".into()))?;
                let file_schema = if columns.is_none() && format == FileFormat::Csv {
                    as_asked(state, file_schema, options)?
                } else {
                    file_schema
                };
                let table = crate::hive::HiveFileTable::try_new(
                    urls,
                    &listing,
                    file_schema,
                    &keys,
                    values,
                )?;
                for (_, group) in table.groups() {
                    ursa_io::parquet_footer::check_listed_files(state, group).await?;
                }
                return Ok(Arc::new(table));
            }
            None if options.hive_partitioning == Some(true) => {
                return Err(DataFusionError::Plan(format!(
                    "cannot read '{shown}' with hive_partitioning => true: each file's path \
                     must have the same key=value directories (year=2026/month=09/), in the \
                     same order"
                )));
            }
            None => {}
        }
    }
    let mut config = ListingTableConfig::new_with_multi_paths(urls).with_listing_options(listing);
    if options.hive_partitioning != Some(false) {
        config = config
            .infer_partitions_from_path(state)
            .await
            .map_err(|e| failed(&e))?;
    }
    let declared = columns.is_some();
    if let Some(columns) = columns {
        config = config.with_schema(columns);
    }
    let mut config = config.infer_schema(state).await.map_err(|e| failed(&e))?;
    if let (Some(schema), false, true) = (&config.file_schema, declared, format == FileFormat::Csv)
    {
        let asked = as_asked(state, Arc::clone(schema), options)?;
        if &asked != schema {
            config = config.with_schema(asked);
        }
    }
    // A file column with a partition's name wins, as in DuckDB (URSA-155):
    // the partition is dropped, rather than a duplicate field name.
    if let (Some(schema), Some(listing)) = (&config.file_schema, &mut config.options) {
        listing
            .table_partition_cols
            .retain(|(name, _)| schema.field_with_name(name).is_err());
    }
    let table = ListingTable::try_new(config)?;
    // An empty Parquet file is an error naming it, not zero rows.
    ursa_io::parquet_footer::check_listed_files(state, &table).await?;
    Ok(Arc::new(table))
}

/// The quote byte that stands for no quoting: arrow's CSV reader cannot turn
/// it off, but this byte is never in UTF-8 text, the only text it reads.
const NO_QUOTE: u8 = 0xFF;

/// The schema `read_csv(columns => …)` declares.
fn declared_schema(state: &SessionState, columns: &[(String, String)]) -> Result<SchemaRef> {
    let mut fields: Vec<Field> = Vec::with_capacity(columns.len());
    for (name, ty) in columns {
        if fields.iter().any(|f| f.name() == name) {
            return Err(DataFusionError::Plan(format!(
                "read_csv(columns =>) names '{name}' twice; give each column its own name"
            )));
        }
        fields.push(Field::new(
            name,
            column_type(state, "columns", name, ty)?,
            true,
        ));
    }
    Ok(Arc::new(Schema::new(fields)))
}

/// A regular expression that matches each of `texts` whole, and nothing else.
fn null_regex(texts: &[String]) -> String {
    let escaped: Vec<String> = texts
        .iter()
        .map(|text| {
            let mut escaped = String::with_capacity(text.len());
            for c in text.chars() {
                if !c.is_alphanumeric() && c != ' ' && c != '_' {
                    escaped.push('\\');
                }
                escaped.push(c);
            }
            escaped
        })
        .collect();
    format!("^({})$", escaped.join("|"))
}

/// The inferred `schema` of a CSV file as `read_csv`'s options ask for it:
/// DuckDB's names for the columns of a file without a header, then `names`,
/// `all_varchar` and `types`, which goes by the names the columns then have.
fn as_asked(state: &SessionState, schema: SchemaRef, options: &FileOptions) -> Result<SchemaRef> {
    let mut fields: Vec<Field> = schema.fields().iter().map(|f| f.as_ref().clone()).collect();
    if fields.is_empty() && options.skip > 0 {
        return Err(DataFusionError::Plan(format!(
            "read_csv(skip => {}) leaves nothing to read: the file has no more lines than that",
            options.skip
        )));
    }
    if options.has_header == Some(false) {
        // As DuckDB: `column0`, `column1`, …, and `column00` to `column11`
        // for twelve, so that the names sort in the columns' order.
        let width = fields.len().saturating_sub(1).to_string().len();
        for (i, field) in fields.iter_mut().enumerate() {
            if field.name() == &format!("column_{}", i + 1) {
                *field = field.clone().with_name(format!("column{i:0width$}"));
            }
        }
    }
    if options.names.len() > fields.len() {
        return Err(DataFusionError::Plan(format!(
            "read_csv(names =>) gives {} names, and the file has {} columns",
            options.names.len(),
            fields.len()
        )));
    }
    for (i, name) in options.names.iter().enumerate() {
        fields[i] = fields[i].clone().with_name(name);
    }
    for (i, field) in fields.iter().enumerate() {
        if fields[..i].iter().any(|f| f.name() == field.name()) {
            let from = if options.names.is_empty() {
                "the file"
            } else {
                "read_csv(names =>)"
            };
            return Err(DataFusionError::Plan(format!(
                "{from} names a column '{}' twice; give each column its own name",
                field.name()
            )));
        }
    }
    if options.all_varchar {
        for field in &mut fields {
            *field = field
                .clone()
                .with_data_type(DataType::Utf8)
                .with_nullable(true);
        }
    }
    let schema = Arc::new(Schema::new_with_metadata(fields, schema.metadata().clone()));
    with_types(state, schema, &options.types)
}

/// `schema` with the types `read_csv(types => …)` declares.
fn with_types(
    state: &SessionState,
    schema: SchemaRef,
    types: &[(String, String)],
) -> Result<SchemaRef> {
    if types.is_empty() {
        return Ok(schema);
    }
    let mut fields: Vec<Arc<Field>> = schema.fields().iter().cloned().collect();
    for (name, ty) in types {
        // As written, or else in another case, as DuckDB matches them.
        let at = fields
            .iter()
            .position(|f| f.name() == name)
            .or_else(|| {
                fields
                    .iter()
                    .position(|f| f.name().eq_ignore_ascii_case(name))
            })
            .ok_or_else(|| {
                let names: Vec<&str> = fields.iter().map(|f| f.name().as_str()).collect();
                DataFusionError::Plan(format!(
                    "read_csv(types =>) names a column '{name}' that the file does not have; \
                     its columns are {}",
                    names.join(", ")
                ))
            })?;
        let ty = column_type(state, "types", name, ty)?;
        fields[at] = Arc::new(fields[at].as_ref().clone().with_data_type(ty));
    }
    Ok(Arc::new(Schema::new_with_metadata(
        fields,
        schema.metadata().clone(),
    )))
}

/// The type of CSV column `name`, declared as the SQL type `ty` in `option`.
fn column_type(state: &SessionState, option: &str, name: &str, ty: &str) -> Result<DataType> {
    // Only a type: the text goes into an expression next.
    let dialect = crate::UrsaDialect::default();
    let is_type = Parser::new(&dialect)
        .try_with_sql(ty)
        .is_ok_and(|mut p| p.parse_data_type().is_ok() && p.peek_token_ref().token == Token::EOF);
    let schema = DFSchema::empty();
    is_type
        .then(|| {
            state
                .create_logical_expr(&format!("CAST(NULL AS {ty})"), &schema)
                .and_then(|e| e.get_type(&schema))
                .ok()
        })
        .flatten()
        .filter(|ty| !ty.is_nested())
        // The type the reader gives a column of text.
        .map(|ty| match ty {
            DataType::Utf8View => DataType::Utf8,
            ty => ty,
        })
        .ok_or_else(|| {
            DataFusionError::Plan(format!(
                "read_csv({option} =>) cannot read column '{name}' as '{ty}'; write a SQL type \
                 such as 'VARCHAR', 'BIGINT', 'DOUBLE', 'BOOLEAN', 'DATE' or 'TIMESTAMP'"
            ))
        })
}

/// A location, resolved: its table URL, with its store registered, and the
/// extension and compression suffix of its first file.
struct Resolved {
    url: ListingTableUrl,
    ext: Option<String>,
    suffix: Option<String>,
    /// The path of the one file the location names, or `None` for a
    /// directory or glob.
    single_file: Option<String>,
}

async fn resolve_location(state: &SessionState, location: &str) -> Result<Resolved> {
    // A file the session keeps under this name (#517) is the one read.
    let url = match crate::session_files::existing(state.runtime_env(), location).await {
        Some(kept) => session_table_url(state.config(), &kept)?,
        None => session_table_url(state.config(), location)?,
    };
    ensure_object_store(state.runtime_env(), url.get_url()).await?;
    let store = state.runtime_env().object_store(&url)?;
    let file = url
        .list_all_files(state, store.as_ref(), "")
        .await
        .map_err(|e| explain(location, &e))?
        .next()
        .await
        .transpose()
        .map_err(|e| explain(location, &e))?
        .ok_or_else(|| DataFusionError::Plan(format!("no file found at '{location}'")))?;
    let (ext, suffix) = extensions_of(file.location.as_ref())?;
    let single_file = (url.get_glob().is_none() && file.location == *url.prefix())
        .then(|| file.location.to_string());
    Ok(Resolved {
        url,
        ext,
        suffix,
        single_file,
    })
}

/// `CREATE EXTERNAL TABLE … STORED AS PARQUET`: DataFusion's table factory,
/// with an empty file in the table's locations an error naming it, not zero
/// rows (see [`ursa_io::parquet_footer::check_listed_files`]).
#[derive(Debug)]
pub(crate) struct CheckedParquetTables(pub(crate) Arc<dyn TableProviderFactory>);

#[async_trait]
impl TableProviderFactory for CheckedParquetTables {
    async fn create(
        &self,
        state: &dyn Session,
        cmd: &CreateExternalTable,
    ) -> Result<Arc<dyn TableProvider>> {
        let table = self.0.create(state, cmd).await?;
        if let Some(listing) = table.downcast_ref::<ListingTable>() {
            ursa_io::parquet_footer::check_listed_files(state, listing).await?;
        }
        Ok(table)
    }
}

/// JSON under another extension, for DataFusion's own lookups of a format by
/// extension: `COPY … TO 'out.jsonl'` writes newline-delimited JSON, as `COPY
/// … TO 'out.json'` does.
#[derive(Debug)]
pub(crate) struct JsonLines(pub(crate) &'static str);

impl FileFormatFactory for JsonLines {
    fn create(
        &self,
        state: &dyn Session,
        format_options: &HashMap<String, String>,
    ) -> Result<Arc<dyn DataFusionFileFormat>> {
        JsonFormatFactory::new().create(state, format_options)
    }

    fn default(&self) -> Arc<dyn DataFusionFileFormat> {
        JsonFormatFactory::new().default()
    }
}

impl GetExt for JsonLines {
    fn get_ext(&self) -> String {
        self.0.to_string()
    }
}

/// A file's extension and compression suffix, as DataFusion infers them
/// (`x.jsonl.gz` has `jsonl` and `gz`); no extension for a file without one.
fn extensions_of(path: &str) -> Result<(Option<String>, Option<String>)> {
    let (ext, suffix) = ListingTableConfig::infer_file_extension_and_compression_type(path)?;
    // For a file without an extension, DataFusion gives the whole path.
    let ext = (!ext.contains('/') && ext != path).then_some(ext);
    Ok((ext, suffix))
}

/// The value DataFusion's `format.compression` option takes for `c`.
fn compression_name(c: CompressionTypeVariant) -> String {
    match c {
        CompressionTypeVariant::UNCOMPRESSED => "uncompressed".to_string(),
        other => other.to_string().to_lowercase(),
    }
}

/// Say why `location` could not be opened, naming the path once: an error
/// that already names the file it could not read (a bad CSV file, perhaps
/// one of a glob's) says enough as it is (N40).
fn explain(location: &str, err: &DataFusionError) -> DataFusionError {
    let message = user_message(err);
    if message.starts_with("cannot read '") {
        DataFusionError::Plan(message)
    } else {
        DataFusionError::Plan(format!("cannot read '{location}': {message}"))
    }
}
