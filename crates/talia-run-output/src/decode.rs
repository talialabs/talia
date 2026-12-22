//! What does not fit a schema, told as upstream tells it: Effect's parser with
//! `errors: "all"` and `onExcessProperty: "error"`, and the default formatter
//! of its issues. No value is ever quoted.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use serde_json::{Map, Value};

use crate::import::{Check, Kind, Literal, Node, Refused, Res, Test, js_keys};

/// The most nodes one schema may build.
const MAX_NODES: usize = 100_000;

/// Enough for the 2,000 code units that are told.
const MAX_TOLD_BYTES: usize = 8_000;

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

enum Shape {
    Never,
    Null,
    String,
    Number,
    Boolean,
    /// Any JSON value.
    Json,
    Literal(Literal),
    Arrays {
        elements: Vec<(bool, usize)>,
        rest: Option<usize>,
    },
    Objects {
        properties: Vec<(String, usize, bool)>,
        index: Option<usize>,
    },
    Union {
        types: Vec<usize>,
        one_of: bool,
    },
    /// A definition met inside itself (`Schema.suspend`).
    Suspend(usize),
}

#[derive(Clone)]
enum Filter {
    Test(Test),
    PropertyNames(usize),
}

struct Compiled {
    shape: Rc<Shape>,
    identifier: Option<Rc<str>>,
    filters: Vec<Filter>,
    candidates: OnceCell<Candidates>,
}

pub(crate) struct Schema {
    nodes: Vec<Compiled>,
    /// The body of each definition that is referred to.
    bodies: Vec<Option<usize>>,
    slots: HashMap<Rc<str>, usize>,
    root: usize,
}

/// What a definition is to the builder of a [`Schema`].
pub(crate) trait Definitions {
    fn definition(&mut self, key: &Rc<str>) -> Res<Node>;
    fn check_reference(&mut self, reference: &Node) -> Res<()>;
}

impl Schema {
    /// `finalize`, then the refusal of `hasUnguardedCycle`.
    pub(crate) fn build(root: &Node, definitions: &mut impl Definitions) -> Res<Self> {
        let mut schema = Self {
            nodes: Vec::new(),
            bodies: Vec::new(),
            slots: HashMap::new(),
            root: 0,
        };
        schema.root = schema.finalize(root, definitions, 0)?;
        if schema.has_unguarded_cycle() {
            return Err(Refused);
        }
        Ok(schema)
    }

    fn push(&mut self, shape: Shape, filters: Vec<Filter>) -> Res<usize> {
        self.add(Rc::new(shape), None, filters)
    }

    fn add(
        &mut self,
        shape: Rc<Shape>,
        identifier: Option<Rc<str>>,
        filters: Vec<Filter>,
    ) -> Res<usize> {
        if self.nodes.len() >= MAX_NODES {
            return Err(Refused);
        }
        self.nodes.push(Compiled {
            shape,
            identifier,
            filters,
            candidates: OnceCell::new(),
        });
        Ok(self.nodes.len() - 1)
    }

    fn finalize(
        &mut self,
        input: &Node,
        definitions: &mut impl Definitions,
        depth: usize,
    ) -> Res<usize> {
        if depth > 400 {
            return Err(Refused);
        }
        let annotated = input.is_annotated();
        let shape = match &input.kind {
            Kind::Reference { key } => {
                if annotated {
                    definitions.check_reference(input)?;
                }
                let slot = if let Some(slot) = self.slots.get(key) {
                    *slot
                } else {
                    let slot = self.bodies.len();
                    self.bodies.push(None);
                    self.slots.insert(key.clone(), slot);
                    let definition = definitions.definition(key)?;
                    let body = self.finalize(&definition, definitions, depth + 1)?;
                    let shape = self.nodes[body].shape.clone();
                    let filters = self.nodes[body].filters.clone();
                    let named = self.add(shape, Some(key.clone()), filters)?;
                    self.bodies[slot] = Some(named);
                    slot
                };
                return match self.bodies[slot] {
                    Some(body) if !annotated => Ok(body),
                    _ => self.push(Shape::Suspend(slot), Vec::new()),
                };
            }
            Kind::Unknown => return self.push(Shape::Json, Vec::new()),
            Kind::Never => Shape::Never,
            Kind::Null => Shape::Null,
            Kind::String => Shape::String,
            Kind::Number => Shape::Number,
            Kind::Boolean => Shape::Boolean,
            Kind::Literal(literal) => Shape::Literal(literal.clone()),
            Kind::Arrays { elements, rest } => Shape::Arrays {
                elements: elements
                    .iter()
                    .map(|element| {
                        let ty = self.finalize(&element.ty, definitions, depth + 1)?;
                        Ok((element.optional, ty))
                    })
                    .collect::<Res<_>>()?,
                rest: match rest {
                    Some(rest) => Some(self.finalize(rest, definitions, depth + 1)?),
                    None => None,
                },
            },
            Kind::Objects {
                properties, index, ..
            } => {
                let mut properties = properties
                    .iter()
                    .map(|property| {
                        let ty = self.finalize(&property.ty, definitions, depth + 1)?;
                        Ok((property.name.clone(), ty, property.optional))
                    })
                    .collect::<Res<Vec<_>>>()?;
                // Upstream builds them into an object, which orders its
                // array indices ahead.
                properties.sort_by_key(|(name, _, _)| key_order(name));
                Shape::Objects {
                    properties,
                    index: match index {
                        Some(index) => Some(self.finalize(index, definitions, depth + 1)?),
                        None => None,
                    },
                }
            }
            Kind::Union { types, one_of } => Shape::Union {
                types: types
                    .iter()
                    .map(|ty| self.finalize(ty, definitions, depth + 1))
                    .collect::<Res<_>>()?,
                one_of: *one_of,
            },
        };
        let mut filters = Vec::new();
        self.filters(&input.checks, &mut filters, definitions, depth)?;
        self.push(shape, filters)
    }

    fn filters(
        &mut self,
        checks: &[Check],
        out: &mut Vec<Filter>,
        definitions: &mut impl Definitions,
        depth: usize,
    ) -> Res<()> {
        for check in checks {
            match check {
                Check::Group(checks) => self.filters(checks, out, definitions, depth)?,
                Check::Filter {
                    test: Test::PropertyNames(names),
                    ..
                } => {
                    let names = self.finalize(names, definitions, depth + 1)?;
                    out.push(Filter::PropertyNames(names));
                }
                Check::Filter { test, .. } => out.push(Filter::Test(test.clone())),
            }
        }
        Ok(())
    }

    /// Whether a definition leads to itself without stepping into a value.
    fn has_unguarded_cycle(&self) -> bool {
        let mut checked = HashSet::new();
        let mut active = HashSet::new();
        let mut roots = vec![self.root];
        let mut queued: HashSet<usize> = roots.iter().copied().collect();
        while let Some(start) = roots.pop() {
            let mut stack = vec![(start, false)];
            while let Some((at, exit)) = stack.pop() {
                let shape = &*self.nodes[at].shape;
                if exit {
                    if matches!(shape, Shape::Suspend(_)) {
                        active.remove(&at);
                    }
                    checked.insert(at);
                    continue;
                }
                let mut enqueue = |child: usize, checked: &HashSet<usize>| {
                    if !checked.contains(&child) && queued.insert(child) {
                        roots.push(child);
                    }
                };
                match shape {
                    Shape::Suspend(slot) => {
                        if active.contains(&at) {
                            return true;
                        }
                        if !checked.contains(&at) {
                            active.insert(at);
                            stack.push((at, true));
                            stack.extend(self.bodies[*slot].map(|body| (body, false)));
                        }
                    }
                    Shape::Union { types, .. } => {
                        if !checked.contains(&at) {
                            stack.push((at, true));
                            stack.extend(types.iter().map(|ty| (*ty, false)));
                        }
                    }
                    Shape::Objects { properties, index } => {
                        if checked.insert(at) {
                            for (_, ty, _) in properties {
                                enqueue(*ty, &checked);
                            }
                            if let Some(index) = index {
                                enqueue(*index, &checked);
                            }
                        }
                    }
                    Shape::Arrays { elements, rest } if checked.insert(at) => {
                        for (_, ty) in elements {
                            enqueue(*ty, &checked);
                        }
                        if let Some(rest) = rest {
                            enqueue(*rest, &checked);
                        }
                    }
                    _ => {}
                }
            }
        }
        false
    }

    /// `InternalAnnotations.getExpected`.
    fn expected(&self, at: usize) -> String {
        let node = &self.nodes[at];
        if let Some(identifier) = &node.identifier {
            return identifier.to_string();
        }
        match &*node.shape {
            Shape::Never => "never".into(),
            Shape::Null => "null".into(),
            Shape::String => "string".into(),
            Shape::Number => "number".into(),
            Shape::Boolean => "boolean".into(),
            Shape::Json => "JSON value".into(),
            Shape::Literal(literal) => literal_name(literal),
            Shape::Arrays { .. } => "array".into(),
            Shape::Objects { properties, index } => {
                if properties.is_empty() && index.is_none() {
                    "object | array".into()
                } else {
                    "object".into()
                }
            }
            Shape::Union { types, .. } => {
                if types.is_empty() {
                    return "never".into();
                }
                let mut seen = HashSet::new();
                types
                    .iter()
                    .map(|ty| self.member_name(*ty))
                    .filter(|name| seen.insert(name.clone()))
                    .collect::<Vec<_>>()
                    .join(" | ")
            }
            Shape::Suspend(slot) => match self.bodies[*slot] {
                Some(body) => self.expected(body),
                None => "never".into(),
            },
        }
    }

    /// A union's member, which tells its literals where it has any.
    fn member_name(&self, at: usize) -> String {
        let literal = |ty: usize| matches!(*self.nodes[ty].shape, Shape::Literal(_));
        let optional = |optional: bool| if optional { "?" } else { "" };
        match &*self.nodes[at].shape {
            Shape::Arrays { elements, .. } => {
                let literals: Vec<String> = elements
                    .iter()
                    .filter(|(_, ty)| literal(*ty))
                    .map(|(is_optional, ty)| {
                        format!("{}{}", self.expected(*ty), optional(*is_optional))
                    })
                    .collect();
                if !literals.is_empty() {
                    return format!("readonly [ {}, ... ]", literals.join(", "));
                }
            }
            Shape::Objects { properties, .. } => {
                let literals: Vec<String> = properties
                    .iter()
                    .filter(|(_, ty, _)| literal(*ty))
                    .map(|(name, ty, is_optional)| {
                        format!(
                            "readonly {}{}: {}",
                            quoted(name),
                            optional(*is_optional),
                            self.expected(*ty)
                        )
                    })
                    .collect();
                if !literals.is_empty() {
                    return format!("{{ {}, ... }}", literals.join(", "));
                }
            }
            _ => {}
        }
        self.expected(at)
    }

    /// The lines of what in `value` does not fit; none when it does.
    pub(crate) fn problems(&self, value: &Value) -> Option<String> {
        let mut told = Told::default();
        let mut path = String::new();
        self.decode(self.root, value, &mut path, &mut told);
        (told.count > 0).then(|| told.lines.join("\n"))
    }

    fn decode(&self, at: usize, value: &Value, path: &mut String, told: &mut Told) {
        let before = told.count;
        let node = &self.nodes[at];
        let fits = match &*node.shape {
            Shape::Never => false,
            Shape::Null => value.is_null(),
            Shape::String => value.is_string(),
            Shape::Number => value.is_number(),
            Shape::Boolean => value.is_boolean(),
            Shape::Json => true,
            Shape::Literal(literal) => literal.matches(value),
            Shape::Arrays { elements, rest } => match value.as_array() {
                Some(items) => {
                    self.decode_array(elements, *rest, items, path, told);
                    true
                }
                None => false,
            },
            Shape::Objects { properties, index } => match value.as_object() {
                Some(map) => {
                    self.decode_object(properties, *index, map, path, told);
                    true
                }
                None => false,
            },
            Shape::Union { types, one_of } => {
                self.decode_union(at, types, *one_of, value, path, told);
                true
            }
            Shape::Suspend(slot) => {
                if let Some(body) = self.bodies[*slot] {
                    self.decode(body, value, path, told);
                }
                true
            }
        };
        if !fits {
            told.push(path, &format!("Expected {}", self.expected(at)));
        }
        if told.count != before {
            return;
        }
        for filter in &node.filters {
            match filter {
                Filter::Test(test) => {
                    if !test.holds(value) {
                        told.push(path, &format!("Expected {}", test.expected()));
                    }
                }
                Filter::PropertyNames(names) => {
                    let Some(map) = value.as_object() else {
                        continue;
                    };
                    for key in decoded_keys(&node.shape, map) {
                        let length = push_key(path, key);
                        self.decode(*names, &Value::String(key.clone()), path, told);
                        path.truncate(length);
                    }
                }
            }
        }
    }

    fn decode_array(
        &self,
        elements: &[(bool, usize)],
        rest: Option<usize>,
        items: &[Value],
        path: &mut String,
        told: &mut Told,
    ) {
        let end = match rest {
            Some(_) => items.len().max(elements.len()),
            None => elements.len(),
        };
        for index in 0..end {
            let length = push_index(path, index);
            match (elements.get(index), items.get(index)) {
                (Some((_, ty)), Some(item)) => self.decode(*ty, item, path, told),
                (Some((optional, _)), None) => {
                    if !optional {
                        told.push(path, "Missing key");
                    }
                }
                (None, Some(item)) => {
                    if let Some(rest) = rest {
                        self.decode(rest, item, path, told);
                    }
                }
                (None, None) => {}
            }
            path.truncate(length);
        }
        if rest.is_none() {
            for index in elements.len()..items.len() {
                let length = push_index(path, index);
                told.push(path, "Expected no excess property");
                path.truncate(length);
                if told.full() {
                    break;
                }
            }
        }
    }

    fn decode_object(
        &self,
        properties: &[(String, usize, bool)],
        index: Option<usize>,
        map: &Map<String, Value>,
        path: &mut String,
        told: &mut Told,
    ) {
        let keys = js_keys(map);
        if index.is_none() {
            let declared: HashSet<&str> = properties
                .iter()
                .map(|(name, _, _)| name.as_str())
                .collect();
            for key in keys.iter().filter(|key| !declared.contains(key.as_str())) {
                let length = push_key(path, key);
                told.push(path, "Expected no excess property");
                path.truncate(length);
            }
        }
        for (name, ty, optional) in properties {
            let length = push_key(path, name);
            match map.get(name) {
                Some(value) => self.decode(*ty, value, path, told),
                None if !optional => told.push(path, "Missing key"),
                None => {}
            }
            path.truncate(length);
        }
        if let Some(index) = index {
            for key in keys {
                if let Some(value) = map.get(key) {
                    let length = push_key(path, key);
                    self.decode(index, value, path, told);
                    path.truncate(length);
                }
            }
        }
    }

    fn decode_union(
        &self,
        at: usize,
        types: &[usize],
        one_of: bool,
        value: &Value,
        path: &mut String,
        told: &mut Told,
    ) {
        let candidates = self.nodes[at]
            .candidates
            .get_or_init(|| Candidates::of(self, types))
            .of_value(value);
        match candidates.as_slice() {
            [] => told.push(path, &format!("Expected {}", self.expected(at))),
            [only] => self.decode(types[*only], value, path, told),
            _ => {
                let start = told.mark();
                let mut successes = 0;
                for candidate in candidates {
                    let before = told.mark();
                    self.decode(types[candidate], value, path, told);
                    if told.count != before.count {
                        continue;
                    }
                    successes += 1;
                    if !one_of {
                        break;
                    }
                    if successes == 2 {
                        told.rewind(start);
                        told.push(path, "Expected exactly one member to match");
                        return;
                    }
                }
                if successes > 0 {
                    told.rewind(start);
                }
            }
        }
    }

    /// The runtime types a union member can take (`getCandidateTypes` of
    /// `toCandidate`).
    fn types_of(&self, at: usize) -> u8 {
        match &*self.nodes[at].shape {
            Shape::Null => NULL,
            Shape::String => STRING,
            Shape::Number => NUMBER,
            Shape::Boolean => BOOLEAN,
            Shape::Arrays { .. } => ARRAY,
            Shape::Objects { properties, index } if !properties.is_empty() || index.is_some() => {
                OBJECT
            }
            Shape::Literal(Literal::String(_)) => STRING,
            Shape::Literal(Literal::Number(_)) => NUMBER,
            Shape::Literal(Literal::Boolean(_)) => BOOLEAN,
            Shape::Union { types, .. } => types.iter().fold(0, |all, ty| all | self.types_of(*ty)),
            _ => u8::MAX,
        }
    }

    /// The literals that tell a union member from the others.
    fn sentinels(&self, at: usize) -> Vec<(SentinelKey, Literal)> {
        let literal = |ty: usize| match &*self.nodes[ty].shape {
            Shape::Literal(literal) => Some(literal.clone()),
            _ => None,
        };
        match &*self.nodes[at].shape {
            Shape::Objects { properties, .. } => properties
                .iter()
                .filter(|(_, _, optional)| !optional)
                .filter_map(|(name, ty, _)| Some((SentinelKey::Name(name.clone()), literal(*ty)?)))
                .collect(),
            Shape::Arrays { elements, .. } => elements
                .iter()
                .enumerate()
                .filter(|(_, (optional, _))| !optional)
                .filter_map(|(index, (_, ty))| Some((SentinelKey::Index(index), literal(*ty)?)))
                .collect(),
            Shape::Union { types, .. } => {
                let members: Vec<_> = types.iter().map(|ty| self.sentinels(*ty)).collect();
                let Some((first, others)) = members.split_first() else {
                    return Vec::new();
                };
                first
                    .iter()
                    .filter(|sentinel| others.iter().all(|other| other.contains(sentinel)))
                    .cloned()
                    .collect()
            }
            _ => Vec::new(),
        }
    }
}

const NULL: u8 = 1;
const STRING: u8 = 2;
const NUMBER: u8 = 4;
const BOOLEAN: u8 = 8;
const OBJECT: u8 = 16;
const ARRAY: u8 = 32;

fn runtime_type(value: &Value) -> u8 {
    match value {
        Value::Null => NULL,
        Value::Bool(_) => BOOLEAN,
        Value::Number(_) => NUMBER,
        Value::String(_) => STRING,
        Value::Array(_) => ARRAY,
        Value::Object(_) => OBJECT,
    }
}

#[derive(Clone, PartialEq)]
enum SentinelKey {
    Name(String),
    Index(usize),
}

impl SentinelKey {
    /// What the value holds under this key, when it has it.
    fn of(&self, value: &Value) -> Option<Value> {
        match (self, value) {
            (Self::Name(name), Value::Object(map)) => map.get(name).cloned(),
            (Self::Index(index), Value::Object(map)) => map.get(&index.to_string()).cloned(),
            (Self::Name(name), Value::Array(items)) if name == "length" => {
                Some(Value::from(items.len()))
            }
            (Self::Name(name), Value::Array(items)) => talia_json::array_index(name)
                .and_then(|index| items.get(usize::try_from(index).ok()?))
                .cloned(),
            (Self::Index(index), Value::Array(items)) => items.get(*index).cloned(),
            _ => None,
        }
    }
}

struct Sentinel {
    key: SentinelKey,
    by_value: Vec<(Literal, Vec<usize>)>,
    all: Vec<usize>,
}

impl Sentinel {
    fn matching(&self, value: &Value) -> Option<&[usize]> {
        self.by_value
            .iter()
            .find(|(literal, _)| literal.matches(value))
            .map(|(_, members)| members.as_slice())
    }
}

/// `getCandidateIndex`: which members of a union are tried for a value.
struct Candidates {
    /// The literal each member is.
    literals: Vec<Option<Literal>>,
    only_literals: bool,
    sentinels: Vec<Sentinel>,
    told_apart: usize,
    /// The members without a sentinel and the types each takes.
    others: Vec<(usize, u8)>,
}

impl Candidates {
    fn of(schema: &Schema, types: &[usize]) -> Self {
        let mut out = Self {
            literals: vec![None; types.len()],
            only_literals: true,
            sentinels: Vec::new(),
            told_apart: 0,
            others: Vec::new(),
        };
        for (member, ty) in types.iter().enumerate() {
            match &*schema.nodes[*ty].shape {
                Shape::Never => continue,
                Shape::Literal(literal) => out.literals[member] = Some(literal.clone()),
                _ => out.only_literals = false,
            }
            let sentinels = schema.sentinels(*ty);
            if sentinels.is_empty() {
                out.others.push((member, schema.types_of(*ty)));
                continue;
            }
            out.told_apart += 1;
            for (key, literal) in sentinels {
                let at = out
                    .sentinels
                    .iter()
                    .position(|sentinel| sentinel.key == key)
                    .unwrap_or_else(|| {
                        out.sentinels.push(Sentinel {
                            key,
                            by_value: Vec::new(),
                            all: Vec::new(),
                        });
                        out.sentinels.len() - 1
                    });
                let sentinel = &mut out.sentinels[at];
                if !sentinel.all.contains(&member) {
                    sentinel.all.push(member);
                }
                match sentinel
                    .by_value
                    .iter_mut()
                    .find(|(value, _)| *value == literal)
                {
                    Some((_, members)) => members.push(member),
                    None => sentinel.by_value.push((literal, vec![member])),
                }
            }
        }
        out
    }

    fn fallback(&self, value: &Value) -> Vec<usize> {
        let ty = runtime_type(value);
        self.others
            .iter()
            .filter(|(_, types)| types & ty != 0)
            .map(|(member, _)| *member)
            .collect()
    }

    fn of_value(&self, value: &Value) -> Vec<usize> {
        let matching_literal = |member: &usize| {
            self.literals[*member]
                .as_ref()
                .is_some_and(|literal| literal.matches(value))
        };
        if self.only_literals && self.literals.iter().any(Option::is_some) {
            return (0..self.literals.len()).filter(matching_literal).collect();
        }
        let is_object = matches!(value, Value::Object(_) | Value::Array(_));
        if let ([sentinel], true) = (self.sentinels.as_slice(), self.others.is_empty()) {
            return sentinel
                .key
                .of(value)
                .and_then(|value| sentinel.matching(&value).map(<[usize]>::to_vec))
                .unwrap_or_default();
        }
        if self.sentinels.is_empty() {
            let mut candidates = self.fallback(value);
            candidates
                .retain(|member| self.literals[*member].is_none() || matching_literal(member));
            return candidates;
        }
        if !is_object {
            return self.fallback(value);
        }
        let mut selected = self.fallback(value);
        // The key every told-apart member has, with the most values.
        let mut common: Option<&Sentinel> = None;
        for sentinel in &self.sentinels {
            if sentinel.all.len() == self.told_apart
                && common.is_none_or(|common| sentinel.by_value.len() > common.by_value.len())
            {
                common = Some(sentinel);
            }
        }
        let mut direct = None;
        if let Some(sentinel) = common
            && let Some(found) = sentinel.key.of(value)
        {
            let Some(members) = sentinel.matching(&found) else {
                return self.fallback(value);
            };
            selected.extend_from_slice(members);
            direct = Some(&sentinel.key);
        }
        if direct.is_none() {
            for sentinel in &self.sentinels {
                if let Some(found) = sentinel.key.of(value) {
                    selected.extend_from_slice(sentinel.matching(&found).unwrap_or_default());
                }
            }
        }
        selected.sort_unstable();
        selected.dedup();
        for sentinel in &self.sentinels {
            if Some(&sentinel.key) == direct {
                continue;
            }
            if let Some(found) = sentinel.key.of(value) {
                let matching = sentinel.matching(&found).unwrap_or_default();
                selected
                    .retain(|member| !sentinel.all.contains(member) || matching.contains(member));
            }
        }
        selected
    }
}

/// The lines of the issues found, of which only the first are kept.
#[derive(Default)]
struct Told {
    lines: Vec<String>,
    bytes: usize,
    count: usize,
}

#[derive(Clone, Copy)]
struct Mark {
    lines: usize,
    bytes: usize,
    count: usize,
}

impl Told {
    fn full(&self) -> bool {
        self.bytes >= MAX_TOLD_BYTES
    }

    fn push(&mut self, path: &str, message: &str) {
        self.count += 1;
        if self.full() {
            return;
        }
        let line = if path.is_empty() {
            message.to_owned()
        } else {
            format!("{message}\n  at {path}")
        };
        self.bytes += line.len() + 1;
        self.lines.push(line);
    }

    fn mark(&self) -> Mark {
        Mark {
            lines: self.lines.len(),
            bytes: self.bytes,
            count: self.count,
        }
    }

    fn rewind(&mut self, mark: Mark) {
        self.lines.truncate(mark.lines);
        self.bytes = mark.bytes;
        self.count = mark.count;
    }
}

/// The keys of an object as the decoded one has them: what the schema
/// declares first, in its order, then the others as given; array indices
/// ahead of all.
fn decoded_keys<'v>(shape: &Shape, map: &'v Map<String, Value>) -> Vec<&'v String> {
    let Shape::Objects { properties, .. } = shape else {
        return js_keys(map);
    };
    let mut declared = HashSet::new();
    let mut keys: Vec<&String> = properties
        .iter()
        .filter_map(|(name, _, _)| map.get_key_value(name))
        .map(|(key, _)| key)
        .inspect(|key| {
            declared.insert(key.as_str());
        })
        .collect();
    keys.extend(
        js_keys(map)
            .into_iter()
            .filter(|key| !declared.contains(key.as_str())),
    );
    keys.sort_by_key(|key| key_order(key));
    keys
}

/// Where JavaScript puts a key among an object's own: the array indices first,
/// ascending, then the rest as they came.
fn key_order(key: &str) -> (bool, u32) {
    talia_json::array_index(key).map_or((true, 0), |index| (false, index))
}

fn quoted(text: &str) -> String {
    talia_json::stringify(&Value::String(text.to_owned()))
}

fn push_key(path: &mut String, key: &str) -> usize {
    let length = path.len();
    path.push('[');
    path.push_str(&quoted(key));
    path.push(']');
    length
}

fn push_index(path: &mut String, index: usize) -> usize {
    let length = path.len();
    path.push('[');
    path.push_str(&index.to_string());
    path.push(']');
    length
}

fn literal_name(literal: &Literal) -> String {
    match literal {
        Literal::String(text) => quoted(text),
        Literal::Number(number) => talia_json::number_to_string(*number),
        Literal::Boolean(value) => value.to_string(),
    }
}

/// A value written so that two that are equal (`Equal.equals`) read the same.
fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for item in items {
                canonical(item, out);
                out.push(',');
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for key in keys {
                out.push_str(&quoted(key));
                out.push(':');
                if let Some(value) = map.get(key) {
                    canonical(value, out);
                }
                out.push(',');
            }
            out.push('}');
        }
        _ => out.push_str(&talia_json::stringify(value)),
    }
}

fn entries(count: f64) -> String {
    if count == 1.0 {
        "1 entry".into()
    } else {
        format!("{} entries", talia_json::number_to_string(count))
    }
}

#[allow(clippy::cast_precision_loss)] // Lengths of a submitted value.
fn as_number(length: usize) -> f64 {
    length as f64
}

impl Test {
    pub(crate) fn holds_for_string(&self, text: &str) -> bool {
        match self {
            Self::MinLength(min) => as_number(talia_json::utf16::utf16_units(text).count()) >= *min,
            Self::MaxLength(max) => as_number(talia_json::utf16::utf16_units(text).count()) <= *max,
            Self::MinCodePoints(min) => as_number(text.chars().count()) >= *min,
            Self::MaxCodePoints(max) => as_number(text.chars().count()) <= *max,
            _ => true,
        }
    }

    pub(crate) fn holds_for_number(&self, number: f64) -> bool {
        match self {
            Self::Finite => number.is_finite(),
            Self::Int => number.fract() == 0.0 && number.abs() <= MAX_SAFE_INTEGER,
            Self::Gte(min) => number >= *min,
            Self::Gt(min) => number > *min,
            Self::Lte(max) => number <= *max,
            Self::Lt(max) => number < *max,
            Self::MultipleOf(divisor) => divides(*divisor, number),
            _ => true,
        }
    }

    fn holds(&self, value: &Value) -> bool {
        match value {
            Value::String(text) => self.holds_for_string(text),
            Value::Number(number) => number
                .as_f64()
                .is_none_or(|number| self.holds_for_number(number)),
            Value::Array(items) => match self {
                Self::MinLength(min) => as_number(items.len()) >= *min,
                Self::MaxLength(max) => as_number(items.len()) <= *max,
                Self::Unique => {
                    let mut seen = HashSet::new();
                    items.iter().all(|item| {
                        let mut text = String::new();
                        canonical(item, &mut text);
                        seen.insert(text)
                    })
                }
                _ => true,
            },
            Value::Object(map) => match self {
                Self::MinProperties(min) => as_number(map.len()) >= *min,
                Self::MaxProperties(max) => as_number(map.len()) <= *max,
                _ => true,
            },
            Value::Null | Value::Bool(_) => true,
        }
    }

    fn expected(&self) -> String {
        let n = |number: &f64| talia_json::number_to_string(*number);
        match self {
            Self::Finite => "a finite number".into(),
            Self::Int => "an integer".into(),
            Self::Gte(min) => format!("a value greater than or equal to {}", n(min)),
            Self::Gt(min) => format!("a value greater than {}", n(min)),
            Self::Lte(max) => format!("a value less than or equal to {}", n(max)),
            Self::Lt(max) => format!("a value less than {}", n(max)),
            Self::MultipleOf(divisor) => {
                format!("a value that is a multiple of {}", n(divisor))
            }
            Self::MinLength(min) => format!("a value with a length of at least {}", n(min)),
            Self::MaxLength(max) => format!("a value with a length of at most {}", n(max)),
            Self::MinCodePoints(min) => format!("a string with at least {} code points", n(min)),
            Self::MaxCodePoints(max) => format!("a string with at most {} code points", n(max)),
            Self::Unique => "an array with unique items".into(),
            Self::MinProperties(min) => format!("a value with at least {}", entries(*min)),
            Self::MaxProperties(max) => format!("a value with at most {}", entries(*max)),
            Self::PropertyNames(_) => "an object with property names matching the schema".into(),
        }
    }
}

/// Whether `remainder(number, divisor)` of Effect's `Number` is zero: the
/// decimals the two are written as divide exactly. `divisor` is positive.
fn divides(divisor: f64, number: f64) -> bool {
    if !number.is_finite() {
        return false;
    }
    if number.fract() == 0.0 && divisor.fract() == 0.0 {
        return number % divisor == 0.0;
    }
    // `toExponential`: the shortest digits that read back.
    let scientific = |value: f64| -> Option<(u128, i32)> {
        if value.fract() == 0.0 && value.abs() < 1e37 {
            return Some((format!("{:.0}", value.abs()).parse().ok()?, 0));
        }
        let text = format!("{:e}", value.abs());
        let (digits, exponent) = text.split_once('e')?;
        let digits = digits.replace('.', "");
        let exponent = exponent.parse::<i32>().ok()? - i32::try_from(digits.len()).ok()? + 1;
        Some((digits.parse().ok()?, exponent))
    };
    let (Some((mut value, value_exponent)), Some((mut by, by_exponent))) =
        (scientific(number), scientific(divisor))
    else {
        return false;
    };
    if value == 0 {
        return true;
    }
    if by_exponent > value_exponent {
        for _ in 0..(by_exponent - value_exponent) {
            // A divisor above the value leaves it whole.
            let Some(next) = by.checked_mul(10) else {
                return false;
            };
            by = next;
        }
        return value % by == 0;
    }
    value %= by;
    for _ in 0..(value_exponent - by_exponent) {
        let Some(next) = value.checked_mul(10) else {
            return false;
        };
        value = next % by;
    }
    value == 0
}
