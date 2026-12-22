//! A JSON Schema as upstream reads it: Effect's `fromJsonSchemaDocument`
//! (`internal/schema/fromJsonSchemaDocument.ts`), with its defaults (patterns
//! are refused, objects stay open). The names of the functions are its names.
//! Why a schema is refused is never told, so every refusal is [`Refused`].

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use serde_json::{Map, Value};

/// The schema cannot be used.
#[derive(Debug)]
pub(crate) struct Refused;

pub(crate) type Res<T> = Result<T, Refused>;

/// What JavaScript's stack takes is not a number; a schema nested deeper than
/// this is refused.
const MAX_DEPTH: usize = 192;

/// The annotations that change what the import does: whether there are any,
/// and whether there are examples.
pub(crate) type Ann = u8;
const OTHER: Ann = 1;
const EXAMPLES: Ann = 2;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Literal {
    String(String),
    Number(f64),
    Boolean(bool),
}

impl Literal {
    /// `===`.
    pub(crate) fn matches(&self, value: &Value) -> bool {
        match (self, value) {
            (Self::String(left), Value::String(right)) => left == right,
            (Self::Number(left), Value::Number(right)) => right.as_f64() == Some(*left),
            (Self::Boolean(left), Value::Bool(right)) => left == right,
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Test {
    Finite,
    Int,
    Gte(f64),
    Gt(f64),
    Lte(f64),
    Lt(f64),
    MultipleOf(f64),
    MinLength(f64),
    MaxLength(f64),
    MinCodePoints(f64),
    MaxCodePoints(f64),
    Unique,
    MinProperties(f64),
    MaxProperties(f64),
    PropertyNames(Node),
}

#[derive(Debug, Clone)]
pub(crate) enum Check {
    Filter { test: Test, annotated: bool },
    Group(Vec<Check>),
}

impl Check {
    fn of(test: Test) -> Self {
        Self::Filter {
            test,
            annotated: false,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Repr {
    pub(crate) kind: Kind,
    ann: Ann,
    pub(crate) checks: Vec<Check>,
}

pub(crate) type Node = Rc<Repr>;

impl Repr {
    pub(crate) fn is_annotated(&self) -> bool {
        self.ann != 0
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Element {
    pub(crate) optional: bool,
    pub(crate) ty: Node,
}

#[derive(Debug, Clone)]
pub(crate) struct Property {
    pub(crate) name: String,
    pub(crate) ty: Node,
    pub(crate) optional: bool,
}

#[derive(Debug)]
pub(crate) struct Scope {
    /// In the order of the schema: `properties`, then what only `required`
    /// names.
    properties: Vec<(String, Option<Node>, bool)>,
    additional: Node,
}

#[derive(Debug, Clone)]
pub(crate) enum Kind {
    Never,
    Unknown,
    Null,
    Boolean,
    String,
    Number,
    Literal(Literal),
    Arrays {
        elements: Vec<Element>,
        rest: Option<Node>,
    },
    Objects {
        properties: Vec<Property>,
        /// What any other key may hold. Its name is any string.
        index: Option<Node>,
        scopes: Vec<Rc<Scope>>,
    },
    Union {
        types: Vec<Node>,
        one_of: bool,
    },
    Reference {
        key: Rc<str>,
    },
}

fn node(kind: Kind, ann: Ann, checks: Vec<Check>) -> Node {
    Rc::new(Repr { kind, ann, checks })
}

fn plain(kind: Kind) -> Node {
    node(kind, 0, Vec::new())
}

fn annotate(representation: Node, ann: Ann) -> Node {
    if ann == 0 {
        return representation;
    }
    node(
        representation.kind.clone(),
        representation.ann | ann,
        representation.checks.clone(),
    )
}

fn without_examples(representation: &Node) -> Node {
    if representation.ann & EXAMPLES == 0 {
        return representation.clone();
    }
    node(
        representation.kind.clone(),
        representation.ann & !EXAMPLES,
        representation.checks.clone(),
    )
}

/// The keys of an object as JavaScript gives them: the array indices first.
pub(crate) fn js_keys(map: &Map<String, Value>) -> Vec<&String> {
    let mut indices: Vec<(u32, &String)> = Vec::new();
    let mut names = Vec::new();
    for key in map.keys() {
        match talia_json::array_index(key) {
            Some(index) => indices.push((index, key)),
            None => names.push(key),
        }
    }
    indices.sort_unstable_by_key(|(index, _)| *index);
    indices
        .into_iter()
        .map(|(_, key)| key)
        .chain(names)
        .collect()
}

const VALUE_TYPES: [&str; 6] = ["null", "string", "number", "boolean", "object", "array"];

const TYPE_SPECIFIC_KEYS: [&str; 20] = [
    "minLength",
    "maxLength",
    "pattern",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "properties",
    "required",
    "additionalProperties",
    "patternProperties",
    "propertyNames",
    "minProperties",
    "maxProperties",
    "items",
    "prefixItems",
    "minItems",
    "maxItems",
    "uniqueItems",
];

fn is_type(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|name| *name == "integer" || VALUE_TYPES.contains(name))
}

enum SubschemaKind {
    Schema,
    Map,
    Array,
}

fn subschema_kind(keyword: &str) -> Option<SubschemaKind> {
    match keyword {
        "$defs" | "properties" | "patternProperties" | "dependentSchemas" => {
            Some(SubschemaKind::Map)
        }
        "allOf" | "anyOf" | "oneOf" | "prefixItems" => Some(SubschemaKind::Array),
        "not"
        | "additionalProperties"
        | "propertyNames"
        | "unevaluatedProperties"
        | "items"
        | "contains"
        | "unevaluatedItems"
        | "if"
        | "then"
        | "else"
        | "contentSchema" => Some(SubschemaKind::Schema),
        _ => None,
    }
}

fn has_references(schema: &Value) -> bool {
    let Some(schema) = schema.as_object() else {
        return false;
    };
    let is_string = |key: &str| schema.get(key).is_some_and(Value::is_string);
    if is_string("$ref") || is_string("$dynamicRef") {
        return true;
    }
    schema
        .iter()
        .any(|(keyword, value)| match subschema_kind(keyword) {
            Some(SubschemaKind::Schema) => has_references(value),
            Some(SubschemaKind::Array) => value
                .as_array()
                .is_some_and(|items| items.iter().any(has_references)),
            Some(SubschemaKind::Map) => value
                .as_object()
                .is_some_and(|map| map.values().any(has_references)),
            None => false,
        })
}

fn annotations(schema: &Map<String, Value>) -> Ann {
    let strings = [
        "title",
        "description",
        "format",
        "contentEncoding",
        "contentMediaType",
    ];
    let other = strings
        .iter()
        .any(|key| schema.get(*key).is_some_and(Value::is_string))
        || schema.contains_key("default")
        || ["readOnly", "writeOnly"]
            .iter()
            .any(|key| schema.get(*key).is_some_and(Value::is_boolean))
        || schema
            .get("contentSchema")
            .is_some_and(|content| !has_references(content));
    let examples = schema.get("examples").is_some_and(Value::is_array);
    u8::from(other) * OTHER + u8::from(examples) * EXAMPLES
}

/// `decodeUriFragment` then `parseUriFragment`: the tokens of a `$ref` that
/// starts with `#`.
fn parse_uri_fragment(fragment: &str) -> Option<Vec<String>> {
    if fragment == "#" {
        return Some(Vec::new());
    }
    let encoded = fragment.strip_prefix('#')?;
    // What `encodeURI` would still encode may not stand there bare.
    let allowed =
        |byte: u8| byte.is_ascii_alphanumeric() || b";,/?:@&=+$-_.!~*'()%".contains(&byte);
    if !encoded.bytes().all(allowed) {
        return None;
    }
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let digit = |byte: Option<&u8>| byte.and_then(|byte| char::from(*byte).to_digit(16));
            let value = digit(bytes.get(at + 1))? * 16 + digit(bytes.get(at + 2))?;
            decoded.push(u8::try_from(value).ok()?);
            at += 3;
        } else {
            decoded.push(bytes[at]);
            at += 1;
        }
    }
    let pointer = String::from_utf8(decoded).ok()?;
    let rest = pointer.strip_prefix('/')?;
    let mut tildes = pointer.split('~').skip(1);
    if !tildes.all(|after| after.starts_with(['0', '1'])) {
        return None;
    }
    Some(
        rest.split('/')
            .map(|token| token.replace("~1", "/").replace("~0", "~"))
            .collect(),
    )
}

fn escape_token(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Reference(Rc<str>),
    Node(usize),
}

fn key_of(representation: &Node) -> Key {
    match &representation.kind {
        Kind::Reference { key } => Key::Reference(key.clone()),
        _ => Key::Node(Rc::as_ptr(representation) as usize),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum LiteralKey<'a> {
    Null,
    Value(&'a Literal),
}

fn literal_value(representation: &Node) -> Option<LiteralKey<'_>> {
    match &representation.kind {
        Kind::Null => Some(LiteralKey::Null),
        Kind::Literal(literal) => Some(LiteralKey::Value(literal)),
        _ => None,
    }
}

fn is_literal_set(types: &[Node], one_of: bool) -> bool {
    !one_of && types.iter().all(|ty| literal_value(ty).is_some())
}

struct Pointer<'s> {
    target: &'s Value,
    crosses_resource: bool,
}

enum Definition {
    Translating,
    Ready(Node),
}

pub(crate) struct Importer<'s> {
    definitions: Option<&'s Map<String, Value>>,
    definitions_value: Option<&'s Value>,
    cache: HashMap<Rc<str>, Definition>,
    /// Definitions that were met again while being translated.
    aliased: HashSet<Rc<str>>,
    pointers: HashMap<Rc<str>, Pointer<'s>>,
    validated: HashSet<Rc<str>>,
    resolving_choices: HashSet<Rc<str>>,
    active: HashMap<Key, HashSet<Key>>,
    in_nested_resource: bool,
    depth: usize,
    /// How much more work one schema may take.
    budget: usize,
    never: Node,
    unknown: Node,
    string: Node,
}

impl<'s> Importer<'s> {
    pub(crate) fn new(document: &'s Value) -> Self {
        let definitions_value = document.get("$defs").filter(|value| value.is_object());
        Self {
            definitions: definitions_value.and_then(Value::as_object),
            definitions_value,
            cache: HashMap::new(),
            aliased: HashSet::new(),
            pointers: HashMap::new(),
            validated: HashSet::new(),
            resolving_choices: HashSet::new(),
            active: HashMap::new(),
            in_nested_resource: false,
            depth: 0,
            budget: 200_000,
            never: plain(Kind::Never),
            unknown: plain(Kind::Unknown),
            string: plain(Kind::String),
        }
    }

    fn enter(&mut self) -> Res<()> {
        self.depth += 1;
        self.budget = self.budget.checked_sub(1).ok_or(Refused)?;
        if self.depth > MAX_DEPTH {
            return Err(Refused);
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    pub(crate) fn translate_schema(&mut self, input: &'s Value, is_root: bool) -> Res<Node> {
        if input == &Value::Bool(false) {
            return Ok(self.never.clone());
        }
        let Some(schema) = input.as_object() else {
            return Ok(self.unknown.clone());
        };
        if schema
            .get("not")
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty)
        {
            return Ok(annotate(self.never.clone(), annotations(schema)));
        }
        self.enter()?;
        let was_nested = self.in_nested_resource;
        self.in_nested_resource |= !is_root && schema.get("$id").is_some_and(Value::is_string);
        for keyword in schema.keys() {
            match keyword.as_str() {
                "if" if !schema.contains_key("then") && !schema.contains_key("else") => {}
                "if"
                | "$dynamicRef"
                | "contains"
                | "dependentRequired"
                | "dependentSchemas"
                | "not"
                | "unevaluatedItems"
                | "unevaluatedProperties" => return Err(Refused),
                _ => {}
            }
        }

        let mut representation = self.translate_type(schema)?;
        if let Some(constant) = schema.get("const") {
            let literal = make_literal(constant)?;
            representation = self.intersect(&representation, &literal)?;
        }
        if let Some(values) = schema.get("enum").and_then(Value::as_array) {
            let mut types = values.iter().map(make_literal).collect::<Res<Vec<_>>>()?;
            let union = match types.len() {
                1 => types.remove(0),
                _ => plain(Kind::Union {
                    types,
                    one_of: false,
                }),
            };
            representation = self.intersect(&representation, &union)?;
        }
        if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
            if self.in_nested_resource {
                return Err(Refused);
            }
            let direct = parse_uri_fragment(reference)
                .filter(|path| path.len() == 2 && path[0] == "$defs")
                .and_then(|mut path| path.pop());
            let key: Rc<str> = match direct {
                Some(key) => {
                    if !self.definitions.is_some_and(|map| map.contains_key(&key)) {
                        return Err(Refused);
                    }
                    key.into()
                }
                None => self.resolve_pointer(reference)?,
            };
            let reference = plain(Kind::Reference { key });
            representation = match representation.kind {
                Kind::Unknown => reference,
                Kind::Never => self.never.clone(),
                _ => {
                    let resolved = self.resolve_reference(&reference, &mut HashSet::new())?;
                    self.intersect(&resolved, &representation)?
                }
            };
        }
        representation = annotate(representation, annotations(schema));

        if let Some(members) = schema.get("allOf").and_then(Value::as_array) {
            for member in members {
                let member = self.translate_schema(member, false)?;
                representation = self.intersect(&representation, &member)?;
            }
        }
        for (mode, one_of) in [("anyOf", false), ("oneOf", true)] {
            if let Some(members) = schema.get(mode).and_then(Value::as_array) {
                let types = members
                    .iter()
                    .map(|member| self.translate_schema(member, false))
                    .collect::<Res<Vec<_>>>()?;
                let union = plain(Kind::Union { types, one_of });
                representation = self.intersect(&union, &representation)?;
            }
        }
        self.in_nested_resource = was_nested;
        self.leave();
        Ok(representation)
    }

    fn translate_type(&mut self, schema: &'s Map<String, Value>) -> Res<Node> {
        let ty = schema.get("type");
        let listed = ty
            .and_then(Value::as_array)
            .and_then(|list| list.iter().map(is_type).collect::<Option<Vec<_>>>());
        let types = listed.or_else(|| {
            (ty.and_then(is_type).is_none()
                && TYPE_SPECIFIC_KEYS
                    .iter()
                    .any(|key| schema.contains_key(*key)))
            .then(|| VALUE_TYPES.to_vec())
        });
        if let Some(types) = types {
            let types = types
                .into_iter()
                .map(|ty| self.translate_typed(schema, Some(ty)))
                .collect::<Res<Vec<_>>>()?;
            return Ok(plain(Kind::Union {
                types,
                one_of: false,
            }));
        }
        self.translate_typed(schema, ty.and_then(is_type))
    }

    fn translate_typed(&mut self, schema: &'s Map<String, Value>, ty: Option<&str>) -> Res<Node> {
        let number = |key: &str| schema.get(key).and_then(Value::as_f64);
        Ok(match ty {
            Some("null") => plain(Kind::Null),
            Some("string") => node(Kind::String, 0, string_checks(schema)?),
            Some(ty @ ("number" | "integer")) => {
                let mut checks = vec![Check::of(if ty == "number" {
                    Test::Finite
                } else {
                    Test::Int
                })];
                number_checks(schema, &mut checks)?;
                node(Kind::Number, 0, checks)
            }
            Some("boolean") => plain(Kind::Boolean),
            Some("array") => {
                let prefix = schema.get("prefixItems").and_then(Value::as_array);
                let min_items = number("minItems").unwrap_or(0.0);
                let mut elements = Vec::new();
                for (index, element) in prefix.into_iter().flatten().enumerate() {
                    elements.push(Element {
                        optional: as_number(index + 1) > min_items,
                        ty: self.translate_schema(element, false)?,
                    });
                }
                let items = schema.get("items");
                let max_items = number("maxItems");
                let closed = items == Some(&Value::Bool(false))
                    || (items.is_none()
                        && prefix.is_some_and(|prefix| max_items == Some(as_number(prefix.len()))));
                let max_redundant =
                    closed && max_items.is_some_and(|max| max >= as_number(elements.len()));
                let rest = match items {
                    _ if closed => None,
                    None => Some(self.unknown.clone()),
                    Some(items) => Some(self.translate_schema(items, false)?),
                };
                let mut checks = Vec::new();
                if prefix.is_none_or(|prefix| {
                    number("minItems").is_some_and(|min| min > as_number(prefix.len()))
                }) && let Some(min) = number("minItems")
                {
                    checks.push(Check::of(Test::MinLength(cardinality(min))));
                }
                if !max_redundant && let Some(max) = max_items {
                    checks.push(Check::of(Test::MaxLength(cardinality(max))));
                }
                if schema.get("uniqueItems") == Some(&Value::Bool(true)) {
                    checks.push(Check::of(Test::Unique));
                }
                node(Kind::Arrays { elements, rest }, 0, checks)
            }
            Some("object") => {
                let scope = self.object_scope(schema)?;
                let checks = self.object_checks(schema)?;
                self.lower_object(vec![scope], checks, 0)?
            }
            _ => self.unknown.clone(),
        })
    }

    fn object_scope(&mut self, schema: &'s Map<String, Value>) -> Res<Rc<Scope>> {
        let source = schema.get("properties").and_then(Value::as_object);
        let required: Vec<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut names: Vec<&str> = source
            .map(|map| js_keys(map).into_iter().map(String::as_str).collect())
            .unwrap_or_default();
        let mut seen: HashSet<&str> = names.iter().copied().collect();
        for name in &required {
            if seen.insert(name) {
                names.push(name);
            }
        }
        let required: HashSet<&str> = required.into_iter().collect();
        let mut properties = Vec::with_capacity(names.len());
        for name in names {
            let ty = match source.and_then(|map| map.get(name)) {
                Some(value) => Some(self.translate_schema(value, false)?),
                None => None,
            };
            properties.push((name.to_owned(), ty, !required.contains(name)));
        }
        if schema
            .get("patternProperties")
            .and_then(Value::as_object)
            .is_some_and(|patterns| !patterns.is_empty())
        {
            return Err(Refused);
        }
        let additional = match schema.get("additionalProperties") {
            Some(Value::Bool(false)) => self.never.clone(),
            Some(value @ Value::Object(_)) => self.translate_schema(value, false)?,
            _ => self.unknown.clone(),
        };
        Ok(Rc::new(Scope {
            properties,
            additional,
        }))
    }

    fn object_checks(&mut self, schema: &'s Map<String, Value>) -> Res<Vec<Check>> {
        let mut checks = Vec::new();
        if let Some(min) = schema.get("minProperties").and_then(Value::as_f64) {
            checks.push(Check::of(Test::MinProperties(cardinality(min))));
        }
        if let Some(max) = schema.get("maxProperties").and_then(Value::as_f64) {
            checks.push(Check::of(Test::MaxProperties(cardinality(max))));
        }
        if let Some(names) = schema.get("propertyNames") {
            let names = self.translate_schema(names, false)?;
            let string = self.string.clone();
            let names = self.intersect(&string, &names)?;
            checks.push(Check::of(Test::PropertyNames(names)));
        }
        Ok(checks)
    }

    pub(crate) fn translate_definition(&mut self, key: &Rc<str>) -> Res<Node> {
        match self.cache.get(key) {
            Some(Definition::Translating) => return Err(Refused),
            Some(Definition::Ready(node)) => return Ok(node.clone()),
            None => {}
        }
        self.cache.insert(key.clone(), Definition::Translating);
        let was_nested = self.in_nested_resource;
        let pointer = self
            .pointers
            .get(key)
            .map(|pointer| (pointer.target, pointer.crosses_resource));
        let representation = match pointer {
            Some((target, crosses)) => {
                self.in_nested_resource = crosses;
                self.translate_schema(target, false)?
            }
            None => match self.definitions.and_then(|map| map.get(&**key)) {
                Some(schema) => self.translate_schema(schema, false)?,
                None => self.unknown.clone(),
            },
        };
        self.cache
            .insert(key.clone(), Definition::Ready(representation.clone()));
        if pointer.is_some() || self.aliased.contains(key) {
            self.validate_aliases(&representation, &mut HashSet::new())?;
        }
        self.in_nested_resource = was_nested;
        Ok(representation)
    }

    fn validate_aliases(
        &mut self,
        representation: &Node,
        visiting: &mut HashSet<Rc<str>>,
    ) -> Res<()> {
        self.enter()?;
        match &representation.kind {
            Kind::Reference { key } if !self.validated.contains(key) => {
                if !visiting.insert(key.clone()) {
                    return Err(Refused);
                }
                let definition = self.translate_definition(key)?;
                self.validate_aliases(&definition, visiting)?;
                visiting.remove(key);
                self.validated.insert(key.clone());
            }
            Kind::Union { types, .. } => {
                for ty in types {
                    self.validate_aliases(ty, visiting)?;
                }
            }
            _ => {}
        }
        self.leave();
        Ok(())
    }

    pub(crate) fn resolve_reference(
        &mut self,
        reference: &Node,
        seen: &mut HashSet<Rc<str>>,
    ) -> Res<Node> {
        let Kind::Reference { key } = &reference.kind else {
            return Ok(reference.clone());
        };
        if !seen.insert(key.clone()) {
            return Err(Refused);
        }
        let representation = self.translate_definition(key)?;
        if matches!(representation.kind, Kind::Reference { .. }) {
            self.enter()?;
            let resolved = self.resolve_reference(&representation, seen)?;
            self.leave();
            return Ok(annotate(resolved, representation.ann));
        }
        Ok(representation)
    }

    fn resolved(&mut self, reference: &Node) -> Res<Node> {
        self.resolve_reference(reference, &mut HashSet::new())
    }

    /// Pointers below a definition are registered as definitions of their own.
    fn resolve_pointer(&mut self, reference: &str) -> Res<Rc<str>> {
        let tokens = parse_uri_fragment(reference)
            .filter(|path| path.len() >= 3 && path[0] == "$defs")
            .ok_or(Refused)?;
        let tokens = &tokens[1..];
        let key: Rc<str> = tokens
            .iter()
            .map(|token| escape_token(token))
            .collect::<Vec<_>>()
            .join("/")
            .into();
        if self.definitions.is_some_and(|map| map.contains_key(&*key)) {
            return Err(Refused);
        }
        if self.pointers.contains_key(&key) {
            return Ok(key);
        }
        #[derive(PartialEq)]
        enum Position {
            Schema,
            Container,
            Value,
        }
        let mut at = self.definitions_value;
        let mut position = Position::Container;
        let mut crosses_resource = false;
        for token in tokens {
            position = match position {
                Position::Container => Position::Schema,
                Position::Schema => match at.and_then(Value::as_object) {
                    Some(schema) => {
                        crosses_resource |= schema.get("$id").is_some_and(Value::is_string);
                        match subschema_kind(token) {
                            Some(SubschemaKind::Schema) => Position::Schema,
                            None => Position::Value,
                            Some(_) => Position::Container,
                        }
                    }
                    None => Position::Value,
                },
                Position::Value => Position::Value,
            };
            at = match at {
                Some(Value::Object(map)) => map.get(token),
                Some(Value::Array(items)) => talia_json::array_index(token)
                    .and_then(|index| items.get(usize::try_from(index).ok()?)),
                _ => None,
            };
        }
        let target = at
            .filter(|value| value.is_object() || value.is_boolean())
            .ok_or(Refused)?;
        self.pointers.insert(
            key.clone(),
            Pointer {
                target,
                crosses_resource,
            },
        );
        Ok(key)
    }

    fn intersect_all(&mut self, types: &[Node]) -> Res<Node> {
        let mut out = types.first().unwrap_or(&self.unknown).clone();
        for ty in types.iter().skip(1) {
            out = self.intersect(&out, ty)?;
        }
        Ok(out)
    }

    fn lower_object(&mut self, scopes: Vec<Rc<Scope>>, checks: Vec<Check>, ann: Ann) -> Res<Node> {
        let mut names: Vec<&str> = Vec::new();
        let mut seen = HashSet::new();
        let mut finite_keys = false;
        let mut requires_finite = false;
        let maps: Vec<HashMap<&str, (&Option<Node>, bool)>> = scopes
            .iter()
            .map(|scope| {
                scope
                    .properties
                    .iter()
                    .map(|(name, ty, optional)| (name.as_str(), (ty, *optional)))
                    .collect()
            })
            .collect();
        for scope in &scopes {
            for (name, _, _) in &scope.properties {
                if seen.insert(name.as_str()) {
                    names.push(name);
                }
            }
            let closed = matches!(scope.additional.kind, Kind::Never);
            finite_keys |= closed;
            requires_finite |= closed
                || (!matches!(scope.additional.kind, Kind::Unknown)
                    && scope.properties.iter().any(|(_, ty, _)| {
                        ty.as_ref()
                            .is_some_and(|ty| !is_covered_by(ty, &scope.additional))
                    }));
        }
        if !finite_keys && requires_finite {
            return Err(Refused);
        }

        let mut properties = Vec::with_capacity(names.len());
        for name in names {
            let mut optional = true;
            let mut types = Vec::new();
            for (scope, map) in scopes.iter().zip(&maps) {
                self.budget = self.budget.checked_sub(1).ok_or(Refused)?;
                let property = map.get(name);
                if let Some((ty, is_optional)) = property {
                    optional &= *is_optional;
                    types.extend((*ty).clone());
                }
                if property.is_none_or(|(ty, _)| ty.is_none()) {
                    types.push(scope.additional.clone());
                }
            }
            let ty = self.intersect_all(&types)?;
            if !optional && matches!(ty.kind, Kind::Never) {
                return Ok(self.never.clone());
            }
            properties.push(Property {
                name: name.to_owned(),
                ty,
                optional,
            });
        }

        let index = if !finite_keys {
            let types: Vec<Node> = scopes
                .iter()
                .map(|scope| scope.additional.clone())
                .collect();
            Some(self.intersect_all(&types)?)
        } else {
            properties.is_empty().then(|| self.never.clone())
        };
        Ok(node(
            Kind::Objects {
                properties,
                index,
                scopes,
            },
            ann,
            checks,
        ))
    }

    fn has_choices(&mut self, representation: &Node) -> Res<bool> {
        self.enter()?;
        let choices = match &representation.kind {
            Kind::Reference { key } => {
                if matches!(self.cache.get(key), Some(Definition::Translating))
                    || !self.resolving_choices.insert(key.clone())
                {
                    true
                } else {
                    let definition = self.translate_definition(key)?;
                    let choices = self.has_choices(&definition)?;
                    self.resolving_choices.remove(key);
                    choices
                }
            }
            Kind::Union { types, one_of } => {
                !is_literal_set(types, *one_of)
                    && (types.len() > 1 || self.any_has_choices(types)?)
            }
            Kind::Arrays { elements, rest } => {
                let types: Vec<Node> = elements
                    .iter()
                    .map(|element| element.ty.clone())
                    .chain(rest.clone())
                    .collect();
                self.any_has_choices(&types)?
            }
            Kind::Objects {
                properties, index, ..
            } => {
                let types: Vec<Node> = properties
                    .iter()
                    .map(|property| property.ty.clone())
                    .chain(index.clone())
                    .collect();
                self.any_has_choices(&types)? || self.checks_have_choices(&representation.checks)?
            }
            _ => false,
        };
        self.leave();
        Ok(choices)
    }

    fn any_has_choices(&mut self, types: &[Node]) -> Res<bool> {
        for ty in types {
            if self.has_choices(ty)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn checks_have_choices(&mut self, checks: &[Check]) -> Res<bool> {
        for check in checks {
            let choices = match check {
                Check::Group(checks) => self.checks_have_choices(checks)?,
                Check::Filter {
                    test: Test::PropertyNames(names),
                    ..
                } => self.has_choices(names)?,
                Check::Filter { .. } => false,
            };
            if choices {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn make_union(&mut self, source: &Node, mut types: Vec<Node>, one_of: bool) -> Node {
        if types.is_empty() {
            return self.never.clone();
        }
        if types.len() == 1 && source.checks.is_empty() {
            return annotate(types.remove(0), source.ann);
        }
        node(
            Kind::Union { types, one_of },
            source.ann,
            source.checks.clone(),
        )
    }

    fn are_disjoint(&mut self, left: &Node, right: &Node) -> Res<bool> {
        self.budget = self.budget.checked_sub(1).ok_or(Refused)?;
        if root_mask(left) & root_mask(right) == 0 {
            return Ok(true);
        }
        let mut sides = [left.clone(), right.clone()];
        for side in &mut sides {
            if let Kind::Reference { key } = &side.kind
                && !matches!(self.cache.get(key), Some(Definition::Translating))
            {
                *side = self.resolved(side)?;
            }
        }
        let [left, right] = sides;
        if root_mask(&left) & root_mask(&right) == 0 {
            return Ok(true);
        }
        let (
            Kind::Objects {
                properties: ours, ..
            },
            Kind::Objects {
                properties: theirs, ..
            },
        ) = (&left.kind, &right.kind)
        else {
            return Ok(false);
        };
        Ok(ours.iter().any(|property| {
            if property.optional {
                return false;
            }
            let Some(value) = literal_value(&property.ty) else {
                return false;
            };
            theirs
                .iter()
                .find(|other| other.name == property.name && !other.optional)
                .and_then(|other| literal_value(&other.ty))
                .is_some_and(|other| other != value)
        }))
    }

    fn is_disjoint_union(&mut self, types: &[Node]) -> Res<bool> {
        for (index, ty) in types.iter().enumerate() {
            for other in &types[..index] {
                if !self.are_disjoint(ty, other)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn intersect_literal_unions(&mut self, left: &Node, right: &Node) -> Res<Option<Node>> {
        let (
            Kind::Union {
                types: ours,
                one_of,
            },
            Kind::Union {
                types: theirs,
                one_of: their_mode,
            },
        ) = (&left.kind, &right.kind)
        else {
            return Ok(None);
        };
        if !is_literal_set(ours, *one_of) || !is_literal_set(theirs, *their_mode) {
            return Ok(None);
        }
        let mut types = Vec::new();
        for ty in ours {
            self.budget = self.budget.checked_sub(theirs.len()).ok_or(Refused)?;
            let found = theirs
                .iter()
                .rev()
                .find(|other| literal_value(other) == literal_value(ty));
            if let Some(found) = found {
                let found = annotate(found.clone(), right.ann);
                types.push(self.intersect(ty, &found)?);
            }
        }
        Ok(Some(self.make_union(left, types, *one_of)))
    }

    fn intersect_union_with_type(
        &mut self,
        union: &Node,
        ty: &Node,
        union_on_left: bool,
    ) -> Res<Node> {
        let Kind::Union { types, one_of } = &union.kind else {
            return self.intersect(union, ty);
        };
        let mut members = Vec::new();
        for member in types {
            if !self.are_disjoint(member, ty)? {
                members.push(member.clone());
            }
        }
        if members.len() > 1 && self.has_choices(ty)? {
            return Err(Refused);
        }
        if members.len() == 1 && union.checks.is_empty() {
            let member = annotate(members.remove(0), union.ann);
            return if union_on_left {
                self.intersect(&member, ty)
            } else {
                self.intersect(ty, &member)
            };
        }
        if members.len() > 1 && matches!(ty.kind, Kind::Reference { .. }) {
            let resolved = self.resolved(ty)?;
            let resolved = annotate(resolved, ty.ann);
            self.enter()?;
            let out =
                self.intersect_union_with_type(union, &without_examples(&resolved), union_on_left)?;
            self.leave();
            return Ok(annotate(out, resolved.ann & EXAMPLES));
        }
        let mut out = Vec::new();
        for member in members {
            let next = if union_on_left {
                self.intersect(&member, ty)?
            } else {
                self.intersect(ty, &member)?
            };
            if !matches!(next.kind, Kind::Never) {
                out.push(next);
            }
        }
        Ok(self.make_union(union, out, *one_of))
    }

    fn intersect_partition(
        &mut self,
        partition: &Node,
        other: &Node,
        partition_on_left: bool,
    ) -> Res<Node> {
        let (
            Kind::Union { types, one_of },
            Kind::Union {
                types: other_types, ..
            },
        ) = (&partition.kind, &other.kind)
        else {
            return Err(Refused);
        };
        for ty in other_types {
            let mut matches = 0;
            for member in types {
                matches += usize::from(!self.are_disjoint(member, ty)?);
            }
            if matches > 1 && self.has_choices(ty)? {
                return Err(Refused);
            }
        }
        let mut out = Vec::new();
        for member in types {
            let ty = self.intersect_union_with_type(other, member, !partition_on_left)?;
            if !matches!(ty.kind, Kind::Never) {
                out.push(ty);
            }
        }
        Ok(self.make_union(partition, out, *one_of))
    }

    fn intersect_unions(&mut self, left: &Node, right: &Node) -> Res<Node> {
        if let Some(literals) = self.intersect_literal_unions(left, right)? {
            return Ok(literals);
        }
        if let Kind::Union { types, .. } = &left.kind
            && self.is_disjoint_union(types)?
        {
            return self.intersect_partition(left, right, true);
        }
        if let Kind::Union { types, .. } = &right.kind
            && self.is_disjoint_union(types)?
        {
            return self.intersect_partition(right, left, false);
        }
        Err(Refused)
    }

    fn intersect(&mut self, left: &Node, right: &Node) -> Res<Node> {
        let left_key = key_of(left);
        let right_key = key_of(right);
        if !self
            .active
            .entry(left_key.clone())
            .or_default()
            .insert(right_key.clone())
        {
            return Err(Refused);
        }
        self.enter()?;
        let out = self.intersect_nodes(left, right)?;
        self.leave();
        if let Some(active) = self.active.get_mut(&left_key) {
            active.remove(&right_key);
        }
        Ok(out)
    }

    fn intersect_nodes(&mut self, left: &Node, right: &Node) -> Res<Node> {
        let both = |out: Node| annotate(annotate(out, left.ann), right.ann);
        match (&left.kind, &right.kind) {
            (Kind::Never, _) => return Ok(left.clone()),
            (_, Kind::Never) => return Ok(right.clone()),
            (Kind::Unknown, _) => return Ok(both(right.clone())),
            (_, Kind::Unknown) => return Ok(both(left.clone())),
            (Kind::Reference { key }, Kind::Reference { key: other }) if key == other => {
                if matches!(self.cache.get(key), Some(Definition::Translating)) {
                    self.aliased.insert(key.clone());
                } else {
                    self.validate_aliases(left, &mut HashSet::new())?;
                }
                return Ok(both(left.clone()));
            }
            (Kind::Reference { .. }, _) => {
                if left.ann != 0 && matches!(right.kind, Kind::Reference { .. }) && right.ann == 0 {
                    let resolved = self.resolved(right)?;
                    return self.intersect(left, &resolved);
                }
                let resolved = self.resolved(left)?;
                return Ok(annotate(self.intersect(&resolved, right)?, left.ann));
            }
            (_, Kind::Reference { .. }) => {
                let resolved = self.resolved(right)?;
                return Ok(annotate(self.intersect(left, &resolved)?, right.ann));
            }
            _ => {}
        }
        let unions = [left, right].map(|side| matches!(side.kind, Kind::Union { .. }));
        if (left.ann | right.ann) & EXAMPLES != 0 && (unions[0] || unions[1]) {
            let (left, right) = (without_examples(left), without_examples(right));
            self.enter()?;
            let out = self.intersect_nodes(&left, &right)?;
            self.leave();
            return Ok(annotate(out, EXAMPLES));
        }
        match unions {
            [true, true] => return self.intersect_unions(left, right),
            [true, false] => return self.intersect_union_with_type(left, right, true),
            [false, true] => return self.intersect_union_with_type(right, left, false),
            [false, false] => {}
        }

        let never = self.never.clone();
        let joined = || [left.checks.clone(), right.checks.clone()].concat();
        Ok(match (&left.kind, &right.kind) {
            (Kind::Null, Kind::Null) => both(node(Kind::Null, 0, joined())),
            (Kind::String | Kind::Number | Kind::Boolean, Kind::Literal(literal)) => {
                let satisfies = match left.kind {
                    Kind::Boolean => matches!(literal, Literal::Boolean(_)),
                    _ => satisfies_literal(left, literal),
                };
                if satisfies {
                    annotate(annotate(right.clone(), left.ann), right.ann)
                } else {
                    never
                }
            }
            (Kind::String, Kind::String) => {
                let (checks, ann) = intersect_checks(left, right, &[]);
                node(Kind::String, ann, checks)
            }
            (Kind::Number, Kind::Number) => {
                let dedupe: [fn(&Test) -> bool; 2] = [
                    |test| matches!(test, Test::Finite),
                    |test| matches!(test, Test::Int),
                ];
                let (checks, ann) = intersect_checks(left, right, &dedupe);
                node(Kind::Number, ann, checks)
            }
            (Kind::Boolean, Kind::Boolean) => both(node(Kind::Boolean, 0, joined())),
            (Kind::Literal(value), Kind::Literal(other)) => {
                if value == other {
                    both(node(left.kind.clone(), left.ann, joined()))
                } else {
                    never
                }
            }
            (Kind::Literal(literal), Kind::String | Kind::Number)
                if satisfies_literal(right, literal) =>
            {
                both(left.clone())
            }
            (Kind::Literal(Literal::Boolean(_)), Kind::Boolean) => both(left.clone()),
            (
                Kind::Arrays { elements, rest },
                Kind::Arrays {
                    elements: other_elements,
                    rest: other_rest,
                },
            ) => {
                let arrays = self.intersect_arrays(
                    (elements, rest.as_ref()),
                    (other_elements, other_rest.as_ref()),
                )?;
                match arrays {
                    Some((elements, rest)) => {
                        let dedupe: [fn(&Test) -> bool; 1] = [|test| matches!(test, Test::Unique)];
                        let (checks, ann) = intersect_checks(left, right, &dedupe);
                        node(Kind::Arrays { elements, rest }, ann, checks)
                    }
                    None => never,
                }
            }
            (
                Kind::Objects { scopes, .. },
                Kind::Objects {
                    scopes: other_scopes,
                    ..
                },
            ) => {
                let scopes = [scopes.clone(), other_scopes.clone()].concat();
                let (checks, ann) = intersect_checks(left, right, &[]);
                self.lower_object(scopes, checks, ann)?
            }
            _ => never,
        })
    }

    #[allow(clippy::type_complexity)]
    fn intersect_arrays(
        &mut self,
        left: (&[Element], Option<&Node>),
        right: (&[Element], Option<&Node>),
    ) -> Res<Option<(Vec<Element>, Option<Node>)>> {
        let mut elements = Vec::new();
        for index in 0..left.0.len().max(right.0.len()) {
            let ours = left.0.get(index);
            let theirs = right.0.get(index);
            let optional = ours.is_none_or(|element| element.optional)
                && theirs.is_none_or(|element| element.optional);
            let ours = ours.map(|element| &element.ty).or(left.1);
            let theirs = theirs.map(|element| &element.ty).or(right.1);
            let (Some(ours), Some(theirs)) = (ours, theirs) else {
                return Ok(optional.then_some((elements, None)));
            };
            let ty = self.intersect(ours, theirs)?;
            if matches!(ty.kind, Kind::Never) {
                return Ok(optional.then_some((elements, None)));
            }
            elements.push(Element { optional, ty });
        }
        let (Some(ours), Some(theirs)) = (left.1, right.1) else {
            return Ok(Some((elements, None)));
        };
        let rest = self.intersect(ours, theirs)?;
        let rest = (!matches!(rest.kind, Kind::Never)).then_some(rest);
        Ok(Some((elements, rest)))
    }
}

fn make_literal(value: &Value) -> Res<Node> {
    Ok(plain(match value {
        Value::Null => Kind::Null,
        Value::String(text) => Kind::Literal(Literal::String(text.clone())),
        Value::Number(number) => Kind::Literal(Literal::Number(number.as_f64().ok_or(Refused)?)),
        Value::Bool(value) => Kind::Literal(Literal::Boolean(*value)),
        Value::Array(_) | Value::Object(_) => return Err(Refused),
    }))
}

/// `normalizeCardinality`.
fn cardinality(value: f64) -> f64 {
    value.floor().max(0.0)
}

#[allow(clippy::cast_precision_loss)] // Lengths of a schema of at most 32,000 characters.
fn as_number(length: usize) -> f64 {
    length as f64
}

fn string_checks(schema: &Map<String, Value>) -> Res<Vec<Check>> {
    let mut checks = Vec::new();
    if let Some(min) = schema.get("minLength").and_then(Value::as_f64) {
        checks.push(Check::of(if min == 1.0 {
            Test::MinLength(1.0)
        } else {
            Test::MinCodePoints(cardinality(min))
        }));
    }
    if let Some(max) = schema.get("maxLength").and_then(Value::as_f64) {
        checks.push(Check::of(Test::MaxCodePoints(cardinality(max))));
    }
    if schema.get("pattern").is_some_and(Value::is_string) {
        return Err(Refused);
    }
    Ok(checks)
}

type MakeTest = fn(f64) -> Test;

fn number_checks(schema: &Map<String, Value>, checks: &mut Vec<Check>) -> Res<()> {
    let number = |key: &str| schema.get(key).and_then(Value::as_f64);
    let tests: [(&str, MakeTest); 4] = [
        ("minimum", Test::Gte),
        ("maximum", Test::Lte),
        ("exclusiveMinimum", Test::Gt),
        ("exclusiveMaximum", Test::Lt),
    ];
    for (key, test) in tests {
        if let Some(value) = number(key) {
            checks.push(Check::of(test(value)));
        }
    }
    if let Some(divisor) = number("multipleOf") {
        if divisor == 0.0 {
            return Err(Refused);
        }
        checks.push(Check::of(Test::MultipleOf(divisor.abs())));
    }
    Ok(())
}

fn intersect_checks(left: &Node, right: &Node, dedupe: &[fn(&Test) -> bool]) -> (Vec<Check>, Ann) {
    let mut checks = right.checks.clone();
    for same in dedupe {
        let direct = |check: &Check| matches!(check, Check::Filter { test, .. } if same(test));
        if left.checks.iter().any(direct) {
            checks.retain(|check| !direct(check));
        }
    }
    let ann = if checks.is_empty() {
        left.ann | right.ann
    } else {
        left.ann
    };
    if !checks.is_empty() && right.ann != 0 {
        checks = match checks.as_slice() {
            [
                Check::Filter {
                    test,
                    annotated: false,
                },
            ] => vec![Check::Filter {
                test: test.clone(),
                annotated: true,
            }],
            _ => vec![Check::Group(checks)],
        };
    }
    ([left.checks.clone(), checks].concat(), ann)
}

fn satisfies_literal(representation: &Node, literal: &Literal) -> bool {
    let typed = match representation.kind {
        Kind::String => matches!(literal, Literal::String(_)),
        _ => matches!(literal, Literal::Number(_)),
    };
    typed
        && representation
            .checks
            .iter()
            .all(|check| satisfies(check, literal))
}

fn satisfies(check: &Check, literal: &Literal) -> bool {
    match check {
        Check::Group(checks) => checks.iter().all(|check| satisfies(check, literal)),
        Check::Filter { test, .. } => match literal {
            Literal::String(text) => test.holds_for_string(text),
            Literal::Number(number) => test.holds_for_number(*number),
            Literal::Boolean(_) => false,
        },
    }
}

fn root_mask(representation: &Node) -> u32 {
    match &representation.kind {
        Kind::Never => 0,
        Kind::Unknown | Kind::Reference { .. } => 63,
        Kind::Literal(Literal::String(_)) | Kind::String => 2,
        Kind::Literal(Literal::Number(_)) | Kind::Number => 4,
        Kind::Literal(Literal::Boolean(_)) | Kind::Boolean => 8,
        Kind::Null => 1,
        Kind::Objects { .. } => 16,
        Kind::Arrays { .. } => 32,
        Kind::Union { types, .. } => types.iter().fold(0, |mask, ty| mask | root_mask(ty)),
    }
}

fn is_covered_by(ty: &Node, covering: &Node) -> bool {
    if matches!(covering.kind, Kind::Unknown)
        || matches!(ty.kind, Kind::Never)
        || Rc::ptr_eq(ty, covering)
    {
        return true;
    }
    if let Kind::Union { types, .. } = &ty.kind {
        return types.iter().all(|member| is_covered_by(member, covering));
    }
    match &covering.kind {
        Kind::Reference { key } => {
            matches!(&ty.kind, Kind::Reference { key: other } if other == key)
        }
        Kind::Union { types, one_of } => {
            !one_of
                && covering.checks.is_empty()
                && types.iter().any(|member| is_covered_by(ty, member))
        }
        Kind::Null | Kind::String | Kind::Number | Kind::Boolean => {
            let finite_only = covering.checks.iter().all(|check| {
                matches!(
                    check,
                    Check::Filter {
                        test: Test::Finite,
                        ..
                    }
                )
            });
            let same = std::mem::discriminant(&ty.kind) == std::mem::discriminant(&covering.kind);
            finite_only
                && (same
                    || (matches!(ty.kind, Kind::Literal(_))
                        && root_mask(ty) & root_mask(covering) != 0))
        }
        _ => false,
    }
}
