//! Bounded JSON-LD / Schema.org extractor and expander.
//!
//! Never fetches remote `@context` documents over the network or filesystem. Recognizes only the
//! bundled `schema.org` vocabulary (`schema.org`, `www.schema.org`, `schema.googleapis.com`) and
//! refuses every other remote context URL.
//!
//! PHP equivalents: `Embed\LinkedData`, `Embed\JsonLd\Expander`, `Embed\JsonLd\DocumentLoader`.

use std::collections::BTreeMap;

use jiff::Timestamp;
use serde_json::{Map, Value};
use url::Url;

use crate::document::{Document, parse_php_numeric_int};
use crate::helpers::{clean, parse_time, resolve_uri};

/// Maximum recursion depth allowed during JSON-LD expansion to prevent stack exhaustion.
pub const MAX_JSONLD_DEPTH: usize = 64;

/// Maximum number of flattened nodes collected from a JSON-LD graph.
pub const MAX_JSONLD_NODES: usize = 10_000;

const SCHEMA_VOCAB: &str = "http://schema.org/";

const JSONLD_KEYWORDS: &[&str] = &[
    "@base",
    "@container",
    "@context",
    "@direction",
    "@graph",
    "@id",
    "@import",
    "@included",
    "@index",
    "@json",
    "@language",
    "@list",
    "@nest",
    "@none",
    "@prefix",
    "@propagate",
    "@protected",
    "@reverse",
    "@set",
    "@type",
    "@value",
    "@version",
    "@vocab",
];

fn is_keyword(s: &str) -> bool {
    JSONLD_KEYWORDS.contains(&s)
}

#[derive(Debug, Clone, Default)]
struct Context {
    vocab: Option<String>,
    language: Option<String>,
    terms: BTreeMap<String, TermDef>,
}

#[derive(Debug, Clone)]
struct TermDef {
    id: String,
    ty: Option<String>,
}

/// Error raised when expanding malformed JSON-LD or encountering a disallowed remote `@context`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{message}")]
pub struct JsonLdError {
    /// Error summary.
    pub message: String,
}

impl JsonLdError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// Compact, bounded JSON-LD expander for Schema.org metadata.
///
/// PHP equivalent: `Embed\JsonLd\Expander`.
#[derive(Debug, Clone, Copy)]
pub struct JsonLdExpander;

impl JsonLdExpander {
    /// Expands a compact JSON-LD value into a flat list of expanded node objects.
    ///
    /// # Errors
    ///
    /// Returns [`JsonLdError`] when a remote non-schema.org `@context` is referenced or when depth
    /// / node limits are exceeded.
    pub fn expand(data: &Value) -> Result<Vec<Map<String, Value>>, JsonLdError> {
        let expanded = expand_element(data, &Context::default(), 0)?;
        let mut nodes = Vec::new();
        walk_nodes(&expanded, &mut nodes, 0)?;
        Ok(nodes)
    }
}

fn expand_element(value: &Value, ctx: &Context, depth: usize) -> Result<Value, JsonLdError> {
    if depth > MAX_JSONLD_DEPTH {
        return Err(JsonLdError::new("JSON-LD nesting depth limit exceeded."));
    }

    match value {
        Value::Null => Ok(Value::Null),
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Ok(value_object(value.clone(), ctx)),
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let expanded = expand_element(item, ctx, depth + 1)?;
                if !expanded.is_null() {
                    out.push(expanded);
                }
            }
            Ok(Value::Array(out))
        }
        Value::Object(obj) => {
            let mut active_ctx = ctx.clone();
            if let Some(ctx_val) = obj.get("@context") {
                active_ctx = process_context(ctx_val, active_ctx, depth + 1)?;
            }

            if obj.contains_key("@value") {
                return Ok(expand_value_object(obj, &active_ctx));
            }
            if let Some(list_val) = obj.get("@list") {
                return expand_element(list_val, &active_ctx, depth + 1);
            }
            if let Some(set_val) = obj.get("@set") {
                return expand_element(set_val, &active_ctx, depth + 1);
            }

            let mut node = Map::new();

            if let Some(Value::String(id)) = obj.get("@id")
                && !id.is_empty()
            {
                node.insert(
                    "@id".to_owned(),
                    Value::String(expand_iri(id, &active_ctx, false)),
                );
            }

            if let Some(ty_val) = obj.get("@type") {
                let types: Vec<&Value> = match ty_val {
                    Value::Array(arr) => arr.iter().collect(),
                    other => vec![other],
                };
                let mut expanded_types = Vec::new();
                for t in types {
                    if let Value::String(s) = t
                        && !s.is_empty()
                    {
                        expanded_types.push(Value::String(expand_iri(s, &active_ctx, true)));
                    }
                }
                if !expanded_types.is_empty() {
                    node.insert("@type".to_owned(), Value::Array(expanded_types));
                }
            }

            if let Some(graph_val) = obj.get("@graph")
                && (graph_val.is_array() || graph_val.is_object())
            {
                let expanded_graph = expand_element(graph_val, &active_ctx, depth + 1)?;
                node.insert("@graph".to_owned(), Value::Array(as_list(expanded_graph)));
            }

            for (key, val) in obj {
                if key.is_empty() || is_keyword(key) {
                    continue;
                }
                let property = expand_iri(key, &active_ctx, true);
                if property.is_empty() || is_keyword(&property) {
                    continue;
                }
                let term_type = active_ctx.terms.get(key).and_then(|def| def.ty.as_deref());
                let expanded_values = expand_property_value(val, &active_ctx, term_type, depth + 1)?;
                if !expanded_values.is_empty() {
                    node.insert(property, Value::Array(expanded_values));
                }
            }

            Ok(Value::Object(node))
        }
    }
}

fn expand_property_value(
    value: &Value,
    ctx: &Context,
    term_type: Option<&str>,
    depth: usize,
) -> Result<Vec<Value>, JsonLdError> {
    if value.is_null() {
        return Ok(Vec::new());
    }

    let items: Vec<&Value> = match value {
        Value::Array(arr) => arr.iter().collect(),
        other => vec![other],
    };

    let mut out = Vec::new();
    for item in items {
        if term_type == Some("@id")
            && let Value::String(s) = item
            && !s.is_empty()
        {
            let mut id_obj = Map::new();
            id_obj.insert("@id".to_owned(), Value::String(expand_iri(s, ctx, false)));
            out.push(Value::Object(id_obj));
            continue;
        }

        let expanded = expand_element(item, ctx, depth + 1)?;
        if expanded.is_null() {
            continue;
        }
        if let Value::Array(arr) = expanded {
            out.extend(arr);
        } else {
            out.push(expanded);
        }
    }

    Ok(out)
}

fn expand_value_object(obj: &Map<String, Value>, ctx: &Context) -> Value {
    let mut out = Map::new();
    let val = obj.get("@value").cloned().unwrap_or(Value::Null);
    let is_str = val.is_string();
    out.insert("@value".to_owned(), val);

    if let Some(Value::String(lang)) = obj.get("@language") {
        out.insert("@language".to_owned(), Value::String(lang.clone()));
    } else if is_str
        && let Some(ref ctx_lang) = ctx.language
        && !ctx_lang.is_empty()
    {
        out.insert("@language".to_owned(), Value::String(ctx_lang.clone()));
    }

    if let Some(Value::String(ty)) = obj.get("@type") {
        out.insert("@type".to_owned(), Value::String(expand_iri(ty, ctx, true)));
    }

    Value::Object(out)
}

fn value_object(val: Value, ctx: &Context) -> Value {
    let mut out = Map::new();
    let is_str = val.is_string();
    out.insert("@value".to_owned(), val);
    if is_str
        && let Some(ref lang) = ctx.language
        && !lang.is_empty()
    {
        out.insert("@language".to_owned(), Value::String(lang.clone()));
    }
    Value::Object(out)
}

fn process_context(ctx_val: &Value, mut ctx: Context, depth: usize) -> Result<Context, JsonLdError> {
    if depth > MAX_JSONLD_DEPTH {
        return Err(JsonLdError::new("JSON-LD @context nesting depth limit exceeded."));
    }

    match ctx_val {
        Value::Null => Ok(Context::default()),
        Value::String(url_str) => {
            let doc = load_bundled_context(url_str)?;
            if let Some(inner) = doc.get("@context") {
                process_context(inner, ctx, depth + 1)
            } else {
                process_context(&doc, ctx, depth + 1)
            }
        }
        Value::Array(items) => {
            for item in items {
                ctx = process_context(item, ctx, depth + 1)?;
            }
            Ok(ctx)
        }
        Value::Object(map) => {
            if let Some(vocab_val) = map.get("@vocab") {
                match vocab_val {
                    Value::Null => ctx.vocab = None,
                    Value::String(s) if s.is_empty() => ctx.vocab = None,
                    Value::String(s) => ctx.vocab = Some(s.clone()),
                    _ => return Err(JsonLdError::new("Invalid JSON-LD @vocab.")),
                }
            }

            if let Some(lang_val) = map.get("@language") {
                ctx.language = lang_val.as_str().map(str::to_owned);
            }

            for (term, def) in map {
                if term.is_empty() || is_keyword(term) {
                    continue;
                }
                match def {
                    Value::String(s) if !s.is_empty() => {
                        let id = expand_iri(s, &ctx, true);
                        ctx.terms.insert(term.clone(), TermDef { id, ty: None });
                    }
                    Value::Object(def_map) => {
                        let raw_id = def_map
                            .get("@id")
                            .and_then(Value::as_str)
                            .unwrap_or(term.as_str());
                        if raw_id.is_empty() {
                            continue;
                        }
                        let ty = def_map.get("@type").and_then(Value::as_str).map(str::to_owned);
                        let id = expand_iri(raw_id, &ctx, true);
                        ctx.terms.insert(term.clone(), TermDef { id, ty });
                    }
                    _ => {}
                }
            }

            Ok(ctx)
        }
        _ => Err(JsonLdError::new("Invalid JSON-LD context.")),
    }
}

/// Offline document loader matching PHP's `Embed\JsonLd\DocumentLoader`.
fn load_bundled_context(raw: &str) -> Result<Value, JsonLdError> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return serde_json::from_str(trimmed)
            .map_err(|err| JsonLdError::new(format!("Invalid JSON-LD document: {err}")));
    }

    if is_schema_org_context(trimmed) {
        let mut inner = Map::new();
        inner.insert("@vocab".to_owned(), Value::String(SCHEMA_VOCAB.to_owned()));
        let mut outer = Map::new();
        outer.insert("@context".to_owned(), Value::Object(inner));
        return Ok(Value::Object(outer));
    }

    Err(JsonLdError::new("Remote JSON-LD documents are not loaded."))
}

fn is_schema_org_context(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    if let Some(port) = url.port() {
        let default_port = if scheme == "https" { 443 } else { 80 };
        if port != default_port {
            return false;
        }
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host_lower = host.to_ascii_lowercase();
    if !matches!(
        host_lower.as_str(),
        "schema.org" | "www.schema.org" | "schema.googleapis.com"
    ) {
        return false;
    }

    let normalized = url.path().trim_end_matches('/').to_ascii_lowercase();
    if is_bundled_context_path(&normalized) {
        return true;
    }
    if let Some(without_suffix) = normalized.strip_suffix(".jsonld") {
        return is_bundled_context_path(without_suffix.trim_end_matches('/'));
    }
    false
}

fn is_bundled_context_path(path: &str) -> bool {
    path.is_empty() || path == "/docs/jsonldcontext.json" || path == "/docs/jsonldcontext.jsonld"
}

fn expand_iri(value: &str, ctx: &Context, relative_to_vocab: bool) -> String {
    if value.is_empty() || is_keyword(value) {
        return value.to_owned();
    }
    if let Some(def) = ctx.terms.get(value) {
        return def.id.clone();
    }
    if has_scheme_authority(value) {
        return value.to_owned();
    }
    if let Some((prefix, suffix)) = value.split_once(':') {
        if let Some(def) = ctx.terms.get(prefix)
            && !suffix.starts_with("//")
        {
            return format!("{}{suffix}", def.id);
        }
        if is_valid_scheme(prefix) {
            return value.to_owned();
        }
    }
    if relative_to_vocab
        && let Some(ref vocab) = ctx.vocab
        && !vocab.is_empty()
    {
        return format!("{vocab}{value}");
    }
    value.to_owned()
}

fn has_scheme_authority(s: &str) -> bool {
    if let Some((scheme, _)) = s.split_once("://") {
        return is_valid_scheme(scheme);
    }
    false
}

fn is_valid_scheme(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn walk_nodes(
    expanded: &Value,
    nodes: &mut Vec<Map<String, Value>>,
    depth: usize,
) -> Result<(), JsonLdError> {
    if depth > MAX_JSONLD_DEPTH {
        return Err(JsonLdError::new("JSON-LD graph walk depth limit exceeded."));
    }
    if nodes.len() >= MAX_JSONLD_NODES {
        return Err(JsonLdError::new("JSON-LD node limit exceeded."));
    }

    match expanded {
        Value::Array(arr) => {
            for item in arr {
                walk_nodes(item, nodes, depth + 1)?;
            }
        }
        Value::Object(obj) => {
            if obj.contains_key("@value") {
                return Ok(());
            }
            if let Some(graph) = obj.get("@graph")
                && (graph.is_array() || graph.is_object())
            {
                let has_other = obj.keys().any(|k| k != "@graph" && k != "@id" && k != "@type");
                if has_other {
                    nodes.push(obj.clone());
                }
                walk_nodes(graph, nodes, depth + 1)?;
                return Ok(());
            }
            nodes.push(obj.clone());
            for (k, v) in obj {
                if k == "@id" || k == "@type" {
                    continue;
                }
                walk_nodes(v, nodes, depth + 1)?;
            }
        }
        _ => {}
    }

    Ok(())
}

fn as_list(val: Value) -> Vec<Value> {
    match val {
        Value::Null => Vec::new(),
        Value::Array(arr) => arr,
        other => vec![other],
    }
}

/// Extracted JSON-LD / Schema.org linked data for a page.
///
/// PHP equivalent: `Embed\LinkedData`.
#[derive(Debug, Clone)]
pub struct LinkedData {
    selected: Value,
    all_blocks: Vec<Value>,
    graph: Option<Vec<Map<String, Value>>>,
    base_uri: Url,
}

impl LinkedData {
    /// Extracts and expands `<script type="application/ld+json">` blocks from `document`.
    #[must_use]
    pub fn from_document(document: &Document, base_uri: Url) -> Self {
        let scripts = document.ld_json_scripts();
        let request_uri = base_uri.as_str();

        let mut selected = Value::Null;
        let mut all_blocks = Vec::new();

        for script in scripts {
            let Ok(parsed) = serde_json::from_str::<Value>(&script) else {
                continue;
            };
            let list: Vec<Value> = match parsed {
                Value::Array(arr) if !arr.is_empty() => arr,
                Value::Object(map) if !map.is_empty() => vec![Value::Object(map)],
                _ => continue,
            };

            for node in &list {
                let Some(obj) = node.as_object() else {
                    continue;
                };
                if selected.is_null() {
                    selected = node.clone();
                } else if let Some(main_entity) = obj.get("mainEntityOfPage") {
                    let entity_url = match main_entity {
                        Value::String(s) => Some(s.as_str()),
                        Value::Object(m) => m.get("@id").and_then(Value::as_str),
                        _ => None,
                    };
                    if entity_url == Some(request_uri) {
                        selected = node.clone();
                    }
                }
            }

            all_blocks.extend(list);
        }

        let graph = if selected.is_null() {
            None
        } else {
            JsonLdExpander::expand(&selected).ok()
        };

        Self {
            selected,
            all_blocks,
            graph,
            base_uri,
        }
    }

    /// Returns the primary selected JSON-LD object (or `Value::Null` if none).
    #[must_use]
    pub fn primary(&self) -> &Value {
        &self.selected
    }

    /// Returns all parsed JSON-LD blocks found in the document.
    ///
    /// PHP equivalent: `LinkedData::getAll()`.
    #[must_use]
    pub fn all_blocks(&self) -> &[Value] {
        &self.all_blocks
    }

    /// Queries the expanded Schema.org graph for the first non-empty match across dot-separated
    /// property paths (for example `"image.url"`, `"datePublished"`, `"description"`).
    ///
    /// PHP equivalent: `LinkedData::get(...$keys)`.
    #[must_use]
    pub fn get(&self, keys: &[&str]) -> Option<Value> {
        let graph = self.graph.as_deref()?;
        for key in keys {
            let subkeys: Vec<&str> = key.split('.').collect();
            for node in graph {
                if let Some(val) = get_node_value(node, &subkeys)
                    && !is_empty_ld_value(&val)
                {
                    return Some(val);
                }
            }
        }
        None
    }

    /// Returns the first cleaned string value across `keys`.
    #[must_use]
    pub fn str(&self, keys: &[&str]) -> Option<String> {
        let mut val = self.get(keys)?;
        if let Value::Array(mut arr) = val {
            if arr.is_empty() {
                return None;
            }
            val = arr.remove(0);
        }
        match val {
            Value::String(s) => clean(&s, false),
            Value::Number(n) => clean(&n.to_string(), false),
            Value::Bool(b) => clean(if b { "1" } else { "" }, false),
            _ => None,
        }
    }

    /// Returns all cleaned strings across `keys`.
    #[must_use]
    pub fn str_all(&self, keys: &[&str]) -> Vec<String> {
        let Some(val) = self.get(keys) else {
            return Vec::new();
        };
        let items = match val {
            Value::Array(arr) => arr,
            other => vec![other],
        };
        items
            .into_iter()
            .filter_map(|v| match v {
                Value::String(s) => clean(&s, false),
                _ => None,
            })
            .collect()
    }

    /// Returns the first integer value across `keys`.
    #[must_use]
    pub fn int(&self, keys: &[&str]) -> Option<i64> {
        let mut val = self.get(keys)?;
        if let Value::Array(mut arr) = val {
            if arr.is_empty() {
                return None;
            }
            val = arr.remove(0);
        }
        match val {
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
            Value::String(s) => parse_php_numeric_int(&s),
            _ => None,
        }
    }

    /// Resolves the first URL value across `keys`.
    #[must_use]
    pub fn url(&self, keys: &[&str]) -> Option<Url> {
        let mut val = self.get(keys)?;
        if let Value::Array(mut arr) = val {
            if arr.is_empty() {
                return None;
            }
            val = arr.remove(0);
        }
        let s = val.as_str()?;
        let cleaned = s.replace(['\t', '\r', '\n'], "");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            return None;
        }
        resolve_uri(&self.base_uri, trimmed).ok()
    }

    /// Parses the first timestamp value across `keys`.
    #[must_use]
    pub fn time(&self, keys: &[&str]) -> Option<Timestamp> {
        let s = self.str(keys)?;
        parse_time(&s)
    }
}

fn get_node_value(node: &Map<String, Value>, subkeys: &[&str]) -> Option<Value> {
    let first = subkeys.first()?;
    let prop = format!("{SCHEMA_VOCAB}{first}");
    let mut current: &Value = node.get(&prop)?;

    if let Value::Array(arr) = current
        && arr.len() == 1
    {
        current = &arr[0];
    }

    for &key in &subkeys[1..] {
        if let Value::Array(arr) = current {
            current = arr.first()?;
        }
        let obj = current.as_object()?;
        if obj.contains_key("@value") {
            return None;
        }
        let prop = format!("{SCHEMA_VOCAB}{key}");
        current = obj.get(&prop)?;
        if let Value::Array(arr) = current
            && arr.len() == 1
        {
            current = &arr[0];
        }
    }

    detect_value(current)
}

fn detect_value(val: &Value) -> Option<Value> {
    match val {
        Value::Array(arr) => {
            let mapped: Vec<Value> = arr
                .iter()
                .map(|v| detect_value(v).unwrap_or(Value::Null))
                .collect();
            Some(Value::Array(mapped))
        }
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Some(val.clone()),
        Value::Object(obj) => {
            if let Some(inner) = obj.get("@value") {
                if inner.is_string() || inner.is_number() || inner.is_boolean() {
                    return Some(inner.clone());
                }
                return None;
            }
            if let Some(Value::String(id)) = obj.get("@id") {
                return Some(Value::String(id.clone()));
            }
            None
        }
        Value::Null => None,
    }
}

fn is_empty_ld_value(val: &Value) -> bool {
    match val {
        Value::Null => true,
        Value::Bool(false) => true,
        Value::String(s) => s.is_empty(),
        Value::Array(arr) => arr.is_empty(),
        _ => false,
    }
}
