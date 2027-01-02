use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser};

use crate::graph::Site;
use crate::search::Span;

mod evidence;
mod guards;
pub(crate) mod lookup;
mod search;
use evidence::{describe, result_target};
use lookup::{Using, dotted};

pub(crate) type Types = BTreeMap<String, Class>;

// The entry of a file that declares `InternalsVisibleTo`. No type has this name.
pub(crate) const FRIEND: &str = "`friend";

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Class {
    pub fields: BTreeMap<String, String>,
    pub bases: Vec<String>,
    pub contract: bool,
    pub channel: Option<String>,
    pub controls: BTreeMap<String, Control>,
    pub commands: BTreeMap<String, BTreeMap<String, Command>>,
    pub methods: Vec<Method>,
    // Another file can hold more of this class.
    #[serde(skip)]
    pub partial: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, String>,
    // Fields and properties that are `static` or `const`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub statics: BTreeSet<String>,
    // Fields, properties and events that derived classes cannot see.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub private: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub events: BTreeSet<String>,
    // The class's type parameters, which hide a type of the same name in it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden: BTreeSet<String>,
    // Nested types, which hide that name here and in derived types.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub nested: BTreeSet<String>,
    // An interface takes members from those it extends; a class does not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interface: bool,
    // A part of it is declared `public`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public: bool,
    // A `file` type, which only its own file can name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub file_local: bool,
    // The positions in `bases` that can name a base class: the first entry of a
    // class, unless it is named like an interface.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extends: Vec<usize>,
    // The class's type parameters in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_params: Vec<String>,
    // The type arguments that each of `bases` was written with, where any was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub base_args: Vec<Vec<String>>,
    // A `delegate` declaration, whose members C# can call.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delegate: bool,
    // The directives that this file's declaration can see.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usings: Vec<Using>,
    // The full types of fields and properties, where lookup found them.
    #[serde(skip)]
    pub members: BTreeMap<String, String>,
}

// Parts a `file` type's name from the file that makes it a type of its own.
const LOCAL: char = '#';

// Keeps apart the parts of one class that one file declares under other
// directives, as `Name~2`, until their names are looked up.
pub(crate) const PART: char = '~';

// The name that the sources write.
pub(crate) fn plain(name: &str) -> &str {
    name.split([LOCAL, PART]).next().unwrap_or(name)
}

// The identity that the parts of one class share.
pub(crate) fn whole(name: &str) -> Cow<'_, str> {
    let Some((first, rest)) = name.split_once(PART) else {
        return Cow::Borrowed(name);
    };
    match rest.find(LOCAL) {
        Some(at) => Cow::Owned(format!("{first}{}", &rest[at..])),
        None => Cow::Borrowed(first),
    }
}

// Two files can each declare a `file` type of one name, also beside an ordinary
// type of that name. Each is a type of its own, so its identity names its file.
pub(crate) fn localize(file: &str, types: Types) -> Types {
    if !types.values().any(|class| class.file_local) {
        return types;
    }
    let path: String = file.bytes().map(|byte| format!("{byte:02x}")).collect();
    types
        .into_iter()
        .map(|(name, class)| match class.file_local {
            true => (format!("{name}{LOCAL}{path}"), class),
            false => (name, class),
        })
        .collect()
}

// `global::Shop.Repo<Order>` names the type `Shop.Repo\`1`.
pub(crate) fn base_type(base: &str) -> String {
    let name = dotted(base).unwrap_or_else(|| base.to_owned());
    name.trim_start_matches("global::").to_owned()
}

// The same type without its namespace and type arguments, as constructors and
// `using` aliases name it.
pub(crate) fn base_name(base: &str) -> &str {
    let name = base.split('<').next().unwrap_or(base);
    let name = name.trim_start_matches("global::");
    let name = name.rsplit('.').next().unwrap_or(name);
    name.split(['`', LOCAL, PART]).next().unwrap_or(name)
}

// A name as reports show it: `Box\`2` reads `Box<,>`.
pub(crate) fn readable(name: &str) -> Cow<'_, str> {
    let name = plain(name);
    let mut parts = name.split('`');
    let first = parts.next().unwrap_or(name);
    if first.len() == name.len() {
        return Cow::Borrowed(name);
    }
    let mut shown = first.to_owned();
    for part in parts {
        let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
        let count: usize = part[..part.len() - rest.len()].parse().unwrap_or(1);
        shown.push('<');
        shown.push_str(&",".repeat(count.saturating_sub(1)));
        shown.push('>');
        shown.push_str(rest);
    }
    Cow::Owned(shown)
}

// A wired control, or a declared button whose click another part may wire.
fn declared(name: &str, control: &Control, fields: &BTreeMap<String, String>) -> bool {
    !control.clicks.is_empty()
        || fields
            .get(name)
            // `Button?` and `Button ?` are still buttons.
            .map(|ty| ty.trim_end_matches('?').trim_end())
            .is_some_and(|ty| ty.ends_with("Button") || ty.ends_with("ButtonItem"))
}

impl Class {
    // Text assigned to a status field is an ordinary value, not a button name.
    // Only the whole class shows which controls are buttons, so call this after
    // every partial declaration is merged.
    pub fn finish_controls(&mut self) {
        let fields = &self.fields;
        self.controls
            .retain(|name, control| declared(name, control, fields));
        self.drop_caption_writes();
    }

    // Another part can wire a control that this file does not declare, so its
    // caption waits for the merge. A control declared here as something else
    // than a button and not wired here goes now, so its text is never stored.
    fn drop_declared_non_buttons(&mut self) {
        let fields = &self.fields;
        self.controls
            .retain(|name, control| !fields.contains_key(name) || declared(name, control, fields));
    }

    // Setting a button's caption is not reported as a written value.
    fn drop_caption_writes(&mut self) {
        for method in &mut self.methods {
            method.effects.retain(|effect| {
                let Some((name, "Text" | "Caption")) =
                    effect.target.trim_start_matches("this.").rsplit_once('.')
                else {
                    return true;
                };
                !self.controls.get(name).is_some_and(|control| {
                    declared(name, control, &self.fields)
                        && control
                            .label
                            .as_ref()
                            .is_some_and(|(_, site)| site == &effect.site)
                })
            });
        }
    }

    pub fn set_file(&mut self, file: &str) {
        let fix = |site: &mut Site| {
            if site.file != file {
                site.file = file.to_owned();
            }
        };
        for control in self.controls.values_mut() {
            for (_, site) in control.label.iter_mut().chain(&mut control.clicks) {
                fix(site);
            }
        }
        for command in self
            .commands
            .values_mut()
            .flat_map(|commands| commands.values_mut())
        {
            if let Some((_, site)) = &mut command.procedure {
                fix(site);
            }
            for (_, _, site) in &mut command.bindings {
                fix(site);
            }
        }
        for method in &mut self.methods {
            fix(&mut method.site);
            for call in &mut method.calls {
                fix(&mut call.site);
            }
            for effect in &mut method.effects {
                fix(&mut effect.site);
            }
        }
    }

    // Fields, properties and events that other classes can see.
    fn shown(&self) -> impl Iterator<Item = &String> {
        (self.fields.keys())
            .chain(self.properties.keys())
            .chain(&self.events)
            .filter(|name| !self.private.contains(*name))
    }

    fn drop_members(&mut self, names: &[String]) {
        for name in names {
            self.private.remove(name);
            self.fields.remove(name);
            self.properties.remove(name);
            self.statics.remove(name);
            self.events.remove(name);
            self.members.remove(name);
        }
    }

    // Two parts declare one member only in sources that are not valid C#. What
    // others can see wins over a private one, so that a part read without its
    // private members merges the same way. Then a static member wins over an
    // instance one, so that the type it gives is one that a refresh reads.
    fn yield_duplicates(&mut self, other: &mut Self) {
        let theirs: Vec<_> = (other.shown())
            .filter(|name| self.private.contains(*name))
            .cloned()
            .collect();
        self.drop_members(&theirs);
        let mine: Vec<_> = (self.shown())
            .filter(|name| other.private.contains(*name))
            .cloned()
            .collect();
        other.drop_members(&mine);
        let theirs: Vec<_> = (other.shown())
            .filter(|name| self.statics.contains(*name) && !other.statics.contains(*name))
            .cloned()
            .collect();
        other.drop_members(&theirs);
        let mine: Vec<_> = (self.shown())
            .filter(|name| other.statics.contains(*name) && !self.statics.contains(*name))
            .cloned()
            .collect();
        self.drop_members(&mine);
    }

    // `other` is one file's part. Parts arrive in path order, so the caption of a
    // button does not depend on what a refresh read again.
    pub fn merge(&mut self, mut other: Self) {
        other.drop_caption_writes();
        for (name, part) in std::mem::take(&mut other.controls) {
            let own = declared(&name, &part, &other.fields);
            let control = self.controls.entry(name).or_default();
            if part.label.is_some() && (own || !control.own_label) {
                control.label = part.label;
                control.own_label = own;
            }
            control.clicks.extend(part.clicks);
        }
        self.yield_duplicates(&mut other);
        self.fields.extend(other.fields);
        self.properties.extend(other.properties);
        self.statics.extend(other.statics);
        self.private.extend(other.private);
        self.events.extend(other.events);
        self.hidden.extend(other.hidden);
        self.nested.extend(other.nested);
        self.interface |= other.interface;
        self.members.extend(other.members);
        self.usings.extend(other.usings);
        let offset = self.bases.len();
        (self.extends).extend(other.extends.iter().map(|at| at + offset));
        if !self.base_args.is_empty() || !other.base_args.is_empty() {
            self.base_args.resize(offset, Vec::new());
            other.base_args.resize(other.bases.len(), Vec::new());
            self.base_args.extend(other.base_args);
        }
        self.bases.extend(other.bases);
        if self.type_params.is_empty() {
            self.type_params = other.type_params;
        }
        self.delegate |= other.delegate;
        self.public |= other.public;
        self.file_local |= other.file_local;
        self.contract |= other.contract;
        self.channel = other.channel.or_else(|| self.channel.take());
        for (adapter, commands) in other.commands {
            let target = self.commands.entry(adapter).or_default();
            for (kind, command) in commands {
                target.entry(kind).or_default().merge(command);
            }
        }
        self.methods.extend(other.methods);
        for call in self.methods.iter_mut().flat_map(|m| &mut m.calls) {
            for (ty, field) in call.arg_types.iter_mut().zip(&call.arg_fields) {
                if ty.is_none() {
                    *ty = field
                        .as_ref()
                        .and_then(|name| self.fields.get(name).cloned());
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Control {
    pub label: Option<(String, Site)>,
    // The label comes from a part that declares or wires this control.
    #[serde(skip)]
    own_label: bool,
    // One entry per registration. An empty name is an expression not followed.
    // Older facts stored a single `click`, which is read as none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clicks: Vec<(String, Site)>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Command {
    pub procedure: Option<(String, Site)>,
    pub stored: bool,
    pub ambiguous: bool,
    #[serde(default)]
    pub bindings: Vec<(String, String, Site)>,
}

impl Command {
    fn merge(&mut self, other: Self) {
        self.ambiguous |= other.ambiguous
            || matches!(
                (&self.procedure, &other.procedure),
                (Some((left, _)), Some((right, _))) if left != right
            );
        self.stored |= other.stored;
        self.bindings.extend(other.bindings);
        if other.procedure.is_some() {
            self.procedure = other.procedure;
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub(crate) enum RowState {
    Added,
    Modified,
    Deleted,
}

// Who may call a method. `internal` counts as open, and `File` is a member of a
// `file` type.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum Access {
    #[default]
    Open,
    Protected,
    Private,
    File,
}

impl Access {
    pub fn is_open(&self) -> bool {
        *self == Self::Open
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct Method {
    pub name: String,
    pub site: Site,
    pub params: Vec<String>,
    #[serde(default)]
    pub param_names: Vec<String>,
    #[serde(default)]
    pub inheritable: bool,
    #[serde(default)]
    pub constructor: bool,
    // A constructor that takes nothing, writes nothing and only constructs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub setup: bool,
    // Runs once before the class is first used. A construction does not call it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub static_constructor: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_static: bool,
    #[serde(default, skip_serializing_if = "Access::is_open")]
    pub access: Access,
    // The interface of an explicit implementation, which only that type reaches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overrides: bool,
    // How many of `params` a call may leave out.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub optional: usize,
    // It ends with a `params` array, which `params` does not list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub variadic: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_params: Vec<String>,
    #[serde(default)]
    pub effects: Vec<Effect>,
    pub operation: bool,
    pub calls: Vec<Call>,
}

pub(crate) fn is_zero(count: &usize) -> bool {
    *count == 0
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct Effect {
    // Written inside a lambda or local function, which may not run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
    pub site: Site,
    pub target: String,
    pub reason: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct Call {
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub construction: bool,
    // Made inside a lambda or local function, which may not run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
    pub receiver: String,
    pub local_type: Option<String>,
    pub name: String,
    pub arity: usize,
    pub first_argument: Option<String>,
    pub arg_types: Vec<Option<String>>,
    pub state: Option<RowState>,
    pub forwards: bool,
    pub site: Site,
    arg_fields: Vec<Option<String>>,
    // The receiver starts with a name that this method declares.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    // The type parameters of the method and its local functions around this
    // call, which hide a type of the same name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generics: Vec<String>,
    // The receiver is written `this.X`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub this_member: bool,
    // How many type arguments the called name was written with.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub type_args: usize,
    // `local_type` is what a cast or `as` wrote.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cast: bool,
    // The full names of `local_type`, and of the type and member that a static
    // receiver can mean. Both are looked up when a file's facts are merged.
    #[serde(skip)]
    pub target: Option<String>,
    #[serde(skip)]
    pub static_type: Option<(String, String)>,
    // Where a construction means no type: the ones it would mean if the
    // internal types of referenced projects were visible.
    #[serde(skip)]
    pub hidden_target: Option<String>,
}

impl Call {
    // A receiver that can start with a type name: all of it for `Type.Method()`,
    // or a type and a member for `Type.Member.Method()`.
    pub fn static_receiver(&self) -> Option<(&str, Option<(&str, &str)>)> {
        let receiver = self.receiver.as_str();
        (!self.construction
            && self.local_type.is_none()
            && !self.hidden
            && !self.this_member
            && !matches!(receiver, "this" | "base" | "Channel" | "base.Channel"))
        .then(|| (receiver, receiver.rsplit_once('.')))
    }
}

fn children(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    (0..node.named_child_count()).filter_map(move |i| node.named_child(i as u32))
}

fn child<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    children(node).find(|n| n.kind() == kind)
}

fn text<'s>(node: Node<'_>, source: &'s str) -> &'s str {
    &source[node.byte_range()]
}

fn field<'s>(node: Node<'_>, key: &str, source: &'s str) -> &'s str {
    node.child_by_field_name(key)
        .map_or("", |n| text(n, source))
}

fn attribute(node: Node<'_>, name: &str, source: &str) -> bool {
    children(node)
        .filter(|n| n.kind() == "attribute_list")
        .any(|list| attributed(list, name, source))
}

fn attributed(list: Node<'_>, name: &str, source: &str) -> bool {
    children(list).filter(|n| n.kind() == "attribute").any(|n| {
        let qualified = field(n, "name", source);
        let short = qualified.rsplit(['.', ':']).next().unwrap_or_default();
        short.strip_suffix("Attribute").unwrap_or(short) == name
    })
}

fn variables(decl: Node<'_>, source: &str, names: &mut BTreeMap<String, String>) {
    let ty = field(decl, "type", source);
    for v in children(decl).filter(|n| n.kind() == "variable_declarator") {
        let ty = if ty == "var" {
            let Some(new) = child(v, "object_creation_expression") else {
                continue;
            };
            field(new, "type", source)
        } else {
            ty
        };
        names.insert(field(v, "name", source).into(), ty.into());
    }
}

fn handler<'s>(rhs: Node<'_>, source: &'s str) -> Option<&'s str> {
    let target = if rhs.kind() == "object_creation_expression" {
        let args = rhs.child_by_field_name("arguments")?;
        child(args, "argument")?.named_child(0)?
    } else {
        rhs
    };
    if !matches!(target.kind(), "identifier" | "member_access_expression") {
        return None;
    }
    Some(text(target, source).trim_start_matches("this."))
}

// The inline body of an event registration, with the name its method takes.
fn click_lambda<'a>(node: Node<'a>, source: &str) -> Option<(String, Node<'a>)> {
    let lhs = field(node, "left", source).trim_start_matches("this.");
    let mut rhs = node.child_by_field_name("right")?;
    if rhs.kind() == "object_creation_expression" {
        let args = rhs.child_by_field_name("arguments")?;
        rhs = child(args, "argument")?.named_child(0)?;
    }
    matches!(
        rhs.kind(),
        "lambda_expression" | "anonymous_method_expression"
    )
    .then(|| {
        let line = node.start_position().row + 1;
        (format!("{lhs} lambda at line {line}"), rhs)
    })
}

fn body_of(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("body")
        .or_else(|| child(node, "block"))
}

// The local functions that a block or switch body declares for itself.
fn local_functions(node: Node<'_>, source: &str, names: &mut BTreeSet<String>) {
    for part in children(node) {
        match part.kind() {
            "local_function_statement" => {
                names.insert(field(part, "name", source).into());
            }
            "switch_section" | "labeled_statement" => local_functions(part, source, names),
            _ => {}
        }
    }
}

// `Load<Order>` calls the method named `Load`.
fn simple_name<'s>(node: Node<'_>, source: &'s str) -> &'s str {
    if node.kind() == "generic_name" {
        child(node, "identifier").map_or("", |name| text(name, source))
    } else {
        text(node, source)
    }
}

fn unwrapped(mut node: Node<'_>) -> Node<'_> {
    while node.kind() == "parenthesized_expression" {
        // A keyword such as `this` is not a named child.
        let inner = (0..node.child_count())
            .filter_map(|i| node.child(i))
            .find(|n| !n.is_extra() && !matches!(n.kind(), "(" | ")"));
        let Some(inner) = inner else { break };
        node = inner;
    }
    node
}

// `a.B<int, string>()` writes two.
fn type_arguments(name: Node<'_>) -> usize {
    if name.kind() != "generic_name" {
        return 0;
    }
    child(name, "type_argument_list")
        .map_or(0, |list| children(list).filter(|n| !n.is_extra()).count())
}

// The type arguments that end a written name: `A.Repo<int,List<T>>` has two.
fn base_arguments(name: &str) -> Vec<String> {
    let Some(inner) = name.strip_suffix('>') else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let (mut depth, mut end) = (0usize, inner.len());
    for (at, c) in inner.char_indices().rev() {
        match c {
            '>' | ')' | ']' => depth += 1,
            '<' | ',' if depth == 0 => {
                found.push(inner[at + 1..end].to_owned());
                end = at;
                if c == '<' {
                    found.reverse();
                    return found;
                }
            }
            '<' | '(' | '[' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Vec::new()
}

// `(T)x` and `x as T` have the written type `T`.
fn cast_type<'s>(node: Node<'_>, source: &'s str) -> Option<&'s str> {
    let key = match node.kind() {
        "cast_expression" => "type",
        "as_expression" => "right",
        _ => return None,
    };
    let ty = field(node, key, source).trim_end_matches('?').trim_end();
    (!ty.is_empty()).then_some(ty)
}

fn conditional_access(mut node: Node<'_>) -> Option<Node<'_>> {
    while node.kind() != "conditional_access_expression" {
        node = node.parent()?;
    }
    Some(node)
}

fn assignment(node: Node<'_>, source: &str, site: Site, nested: bool, class: &mut Class) {
    let lhs = field(node, "left", source).trim_start_matches("this.");
    let Some((receiver, property)) = lhs.rsplit_once('.') else {
        return;
    };
    if receiver.contains(['[', '(', '"']) {
        return;
    }
    let Some(rhs) = node.child_by_field_name("right") else {
        return;
    };
    let value = text(rhs, source);
    let literal = || {
        if rhs.kind() != "string_literal" || child(rhs, "escape_sequence").is_some() {
            return None;
        }
        value.strip_prefix('"')?.strip_suffix('"')
    };

    if matches!(property, "Click" | "ItemClick") && field(node, "operator", source) == "+=" {
        let name = match click_lambda(node, source) {
            Some((name, _)) => name,
            None => handler(rhs, source).unwrap_or_default().into(),
        };
        let control = class.controls.entry(receiver.into()).or_default();
        control.clicks.push((name, site));
    } else if matches!(property, "Text" | "Caption")
        // A lambda can change a caption later. The declared one names the button.
        && !nested
        // `+=` adds to a caption. It does not name the button.
        && field(node, "operator", source) == "="
        && let Some(label) = literal()
    {
        let control = class.controls.entry(receiver.into()).or_default();
        control.label = Some((
            label.into(),
            Site::new(&site.file, rhs.start_position().row + 1),
        ));
    } else if let Some((adapter, kind)) = receiver.rsplit_once('.')
        && matches!(
            kind,
            "InsertCommand" | "UpdateCommand" | "DeleteCommand" | "SelectCommand"
        )
    {
        let command = class
            .commands
            .entry(adapter.into())
            .or_default()
            .entry(kind.into())
            .or_default();
        match property {
            "CommandType" => {
                let stored = value == "CommandType.StoredProcedure"
                    || value.ends_with(".CommandType.StoredProcedure");
                command.ambiguous |= !stored;
                command.stored = stored;
            }
            "CommandText" => {
                let target = literal();
                command.merge(Command {
                    procedure: target.map(|proc| (proc.into(), site)),
                    ambiguous: target.is_none(),
                    ..Command::default()
                });
            }
            _ => {}
        }
    }
}

#[derive(Clone, Default, PartialEq)]
struct Flow {
    fresh_table: bool,
    state: Option<RowState>,
    forwards: bool,
}

#[derive(Clone)]
struct Local {
    ty: Option<String>,
    flow: Flow,
}

// One written call: `a.B(x)`, `new T(x)` or a constructor initializer.
struct Callee<'s, 't> {
    node: Node<'t>,
    written: Node<'t>,
    construction: bool,
    receiver: &'s str,
    local_type: Option<String>,
    name: &'s str,
    target: Option<Node<'t>>,
    type_args: usize,
    cast: bool,
}

struct Body<'s, 'c> {
    file: &'s str,
    source: &'s str,
    blocks: &'c guards::Blocks,
    class: &'c mut Class,
    locals: BTreeMap<String, Local>,
    calls: Vec<Call>,
    effects: Vec<Effect>,
    local_functions: BTreeSet<String>,
    // The names that the scopes around the walked node declare.
    visible: Vec<String>,
    // The type parameters in scope.
    generics: Vec<String>,
    // Inside any lambda or local function.
    nested: bool,
    // Inside one that is not known to run.
    deferred: bool,
}

fn argument_value(arg: Node<'_>) -> Option<Node<'_>> {
    children(arg).last()
}

fn positional(arg: Node<'_>, source: &str) -> bool {
    arg.child_by_field_name("name").is_none()
        && !["ref", "out", "in"].iter().any(|modifier| {
            text(arg, source)
                .strip_prefix(modifier)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace))
        })
}

fn receiver_name<'s>(node: Node<'_>, source: &'s str) -> Option<&'s str> {
    match node.kind() {
        "identifier" => Some(text(node, source)),
        "member_access_expression" | "element_access_expression" => {
            receiver_name(node.child_by_field_name("expression")?, source)
        }
        _ => None,
    }
}

impl Body<'_, '_> {
    // Order within one method, including multiple occurrences on the same line.
    // This records source evidence, not a claim that any branch executed.
    fn context(&self, node: Node<'_>, description: String) -> String {
        let order = self.calls.len() + self.effects.len() + 1;
        let mut parts = vec![format!("#{order:03} {description}")];
        if self.deferred {
            parts.push("inside a lambda or local function".into());
        }
        parts.extend(guards::conditions(node, self.source, self.blocks));
        parts.join(" | ")
    }

    fn effect(&mut self, node: Node<'_>, target: String, description: String) {
        self.effects.push(Effect {
            deferred: self.deferred,
            site: Site::new(self.file, node.start_position().row + 1),
            target,
            reason: self.context(node, description),
        });
    }

    fn field_name(&self, node: Node<'_>) -> Option<String> {
        let value = text(node, self.source);
        match node.kind() {
            "identifier" if !self.locals.contains_key(value) => Some(value.into()),
            "member_access_expression" if field(node, "expression", self.source) == "this" => {
                Some(field(node, "name", self.source).into())
            }
            _ => None,
        }
    }

    fn type_of(&self, node: Node<'_>) -> Option<String> {
        let src = self.source;
        let ty = match node.kind() {
            "identifier" => {
                if let Some(local) = self.locals.get(text(node, src)) {
                    return local.ty.clone();
                }
                return self.class.fields.get(text(node, src)).cloned();
            }
            "object_creation_expression" | "cast_expression" => field(node, "type", src),
            "as_expression" => field(node, "right", src),
            "parenthesized_expression" => {
                let inner = unwrapped(node);
                return (inner != node).then(|| self.type_of(inner)).flatten();
            }
            "string_literal" | "verbatim_string_literal" | "raw_string_literal" => "string",
            "character_literal" => "char",
            "boolean_literal" => "bool",
            "integer_literal" => match text(node, src).trim_end_matches(['l', 'L', 'u', 'U']) {
                digits
                    if digits.len() == text(node, src).len() && digits.parse::<i32>().is_ok() =>
                {
                    "int"
                }
                digits if text(node, src)[digits.len()..].eq_ignore_ascii_case("l") => "long",
                digits if text(node, src)[digits.len()..].eq_ignore_ascii_case("u") => "uint",
                digits
                    if ["ul", "lu"]
                        .iter()
                        .any(|s| text(node, src)[digits.len()..].eq_ignore_ascii_case(s)) =>
                {
                    "ulong"
                }
                _ => return None,
            },
            "real_literal" => match text(node, src).as_bytes().last()? {
                b'f' | b'F' => "float",
                b'm' | b'M' => "decimal",
                _ => "double",
            },
            "invocation_expression" => return self.filtered_rows(node).map(|(ty, _)| ty),
            _ => {
                return self
                    .field_name(node)
                    .and_then(|name| self.class.fields.get(&name).cloned());
            }
        };
        (!ty.is_empty()).then(|| ty.to_owned())
    }

    fn filtered_rows(&self, node: Node<'_>) -> Option<(String, RowState)> {
        if node.kind() != "invocation_expression" {
            return None;
        }
        let src = self.source;
        let func = node.child_by_field_name("function")?;
        let receiver = func.child_by_field_name("expression")?;
        let ty = self.type_of(receiver)?;
        let short_ty = ty.rsplit('.').next()?;
        let args: Vec<_> = children(node.child_by_field_name("arguments")?)
            .filter(|n| n.kind() == "argument")
            .collect();
        if !args.iter().all(|a| positional(*a, src)) {
            return None;
        }
        let (out_ty, flag, state_type) = match (field(func, "name", src), short_ty, &args[..]) {
            ("GetChanges", "DataTable" | "DataSet", [state]) => {
                (ty, argument_value(*state)?, "DataRowState.")
            }
            ("Select", "DataTable", [_, _, state]) => (
                "DataRow[]".into(),
                argument_value(*state)?,
                "DataViewRowState.",
            ),
            _ => return None,
        };
        let name = text(flag, src);
        let name = name.strip_prefix("System.Data.").unwrap_or(name);
        let state = match name.strip_prefix(state_type)? {
            "Added" => RowState::Added,
            "Modified" | "ModifiedCurrent" | "ModifiedOriginal" => RowState::Modified,
            "Deleted" => RowState::Deleted,
            _ => return None,
        };
        Some((out_ty, state))
    }

    fn new_flow(&self, value: Node<'_>) -> Flow {
        let empty_table = value.kind() == "object_creation_expression"
            && matches!(
                field(value, "type", self.source).rsplit('.').next(),
                Some("DataTable")
            )
            && value.child_by_field_name("initializer").is_none();
        Flow {
            fresh_table: empty_table,
            state: self.filtered_rows(value).map(|(_, state)| state),
            forwards: false,
        }
    }

    fn forget(&mut self, name: &str) {
        if let Some(local) = self.locals.get_mut(name) {
            local.flow = Flow::default();
        }
    }

    fn forget_all(&mut self) {
        for local in self.locals.values_mut() {
            local.flow = Flow::default();
        }
    }

    fn parameters(&mut self, node: Node<'_>) {
        let Some(list) = node.child_by_field_name("parameters") else {
            return;
        };
        let named: Vec<_> = if list.kind() == "implicit_parameter" {
            vec![(text(list, self.source), "")]
        } else {
            children(list)
                .filter(|p| p.kind() == "parameter")
                .map(|p| (field(p, "name", self.source), field(p, "type", self.source)))
                .collect()
        };
        for (name, ty) in named {
            let local = Local {
                ty: Some(ty.into()),
                flow: Flow::default(),
            };
            self.locals.insert(name.into(), local);
        }
    }

    // Follow a body that runs later, if at all, without keeping its row states.
    fn later(&mut self, node: Node<'_>) {
        self.forget_all();
        let locals = self.locals.clone();
        let outer = (self.nested, self.deferred);
        (self.nested, self.deferred) = (true, true);
        self.parameters(node);
        if let Some(body) = body_of(node) {
            self.visit(body);
        }
        (self.nested, self.deferred) = outer;
        self.locals = locals;
    }

    // An inline handler is a method of its own, reached only through its button.
    fn lambda_handler(&mut self, name: String, lambda: Node<'_>) {
        let mut walk = Body {
            file: self.file,
            source: self.source,
            blocks: self.blocks,
            class: &mut *self.class,
            locals: self.locals.clone(),
            calls: Vec::new(),
            effects: Vec::new(),
            local_functions: self.local_functions.clone(),
            visible: self.visible.clone(),
            generics: self.generics.clone(),
            nested: true,
            deferred: false,
        };
        walk.forget_all();
        walk.parameters(lambda);
        declared_names(lambda, walk.source, &mut walk.visible);
        if let Some(body) = body_of(lambda) {
            walk.visit(body);
        }
        let method = Method {
            name,
            site: Site::new(walk.file, lambda.start_position().row + 1),
            params: Vec::new(),
            param_names: Vec::new(),
            inheritable: false,
            constructor: false,
            setup: false,
            static_constructor: false,
            is_static: false,
            access: Access::Private,
            explicit: None,
            overrides: false,
            optional: 0,
            variadic: false,
            type_params: Vec::new(),
            effects: walk.effects,
            operation: false,
            calls: walk.calls,
        };
        self.class.methods.push(method);
    }

    fn invocation(&mut self, node: Node<'_>) {
        let src = self.source;
        let construction = node.kind() == "object_creation_expression";
        let Some(f) = node.child_by_field_name(if construction { "type" } else { "function" })
        else {
            return;
        };
        let Some(arguments) = node.child_by_field_name("arguments") else {
            return;
        };
        let mut target = None;
        let mut written = node;
        let mut called_name = f;
        let mut cast = false;
        let (receiver, local_type, name) = match f.kind() {
            _ if construction => {
                if !matches!(f.kind(), "identifier" | "qualified_name") {
                    return;
                }
                let ty = text(f, src);
                // The constructor is named by the last part, without its type
                // arguments.
                let last = f.child_by_field_name("name").unwrap_or(f);
                (ty, Some(ty.to_owned()), simple_name(last, src))
            }
            "member_access_expression" | "member_binding_expression" => {
                // `a?.B()` keeps its receiver on the enclosing access.
                let value = if f.kind() == "member_binding_expression" {
                    conditional_access(f).and_then(|access| {
                        written = access;
                        access.child_by_field_name("condition")
                    })
                } else {
                    f.child_by_field_name("expression")
                };
                let (Some(value), Some(called)) = (value, f.child_by_field_name("name")) else {
                    return;
                };
                called_name = called;
                let value = unwrapped(value);
                target = Some(value);
                let receiver = text(value, src);
                let bare = receiver.strip_prefix("this.").unwrap_or(receiver);
                let ty = if let Some(written) = cast_type(value, src) {
                    cast = true;
                    Some(written.to_owned())
                } else if receiver == bare && value.kind() == "identifier" {
                    self.locals
                        .get(bare)
                        .map(|local| local.ty.clone().unwrap_or_default())
                } else if value.kind() == "object_creation_expression" {
                    self.type_of(value)
                } else {
                    None
                };
                (bare, ty, simple_name(called, src))
            }
            "identifier" | "generic_name" if !self.locals.contains_key(simple_name(f, src)) => {
                let name = simple_name(f, src);
                if self.local_functions.contains(name) {
                    // Its body is followed where it is declared.
                    self.forget_all();
                    return;
                }
                ("this", None, name)
            }
            _ => return,
        };
        self.record(
            Callee {
                node,
                written,
                construction,
                receiver,
                local_type,
                name,
                target,
                type_args: type_arguments(called_name),
                cast,
            },
            arguments,
        );
    }

    // Without an initializer, an instance constructor runs `base()` first. Another
    // part of a partial class can name the base.
    fn implicit_base(&mut self, node: Node<'_>) {
        let context = self.context(node, "base() without an initializer".into());
        self.calls.push(Call {
            context,
            construction: true,
            deferred: false,
            receiver: "base".into(),
            local_type: None,
            name: "base".into(),
            arity: 0,
            first_argument: None,
            arg_types: Vec::new(),
            state: None,
            forwards: false,
            site: Site::new(self.file, node.start_position().row + 1),
            arg_fields: Vec::new(),
            hidden: false,
            generics: Vec::new(),
            this_member: false,
            type_args: 0,
            cast: false,
            target: None,
            static_type: None,
            hidden_target: None,
        });
    }

    // `base(...)` and `this(...)` run before the body, after their arguments.
    fn initializer(&mut self, node: Node<'_>, class: &str) {
        let Some(arguments) = child(node, "argument_list") else {
            return;
        };
        self.visit(arguments);
        let this = node
            .children(&mut node.walk())
            .any(|part| part.kind() == "this");
        // Another part can name the base class, so the graph chooses it.
        let (receiver, name) = if this {
            ("this", class)
        } else {
            ("base", "base")
        };
        self.record(
            Callee {
                node,
                written: node,
                construction: true,
                receiver,
                local_type: None,
                name,
                target: None,
                type_args: 0,
                cast: false,
            },
            arguments,
        );
    }

    fn record(&mut self, callee: Callee<'_, '_>, arguments: Node<'_>) {
        let Callee {
            node,
            written,
            construction,
            receiver,
            local_type,
            name,
            target,
            type_args,
            cast,
        } = callee;
        let src = self.source;
        let site = Site::new(self.file, node.start_position().row + 1);
        let args: Vec<_> = children(arguments)
            .filter(|a| a.kind() == "argument")
            .collect();
        let first = args.first().copied().and_then(argument_value);
        if name == "Add"
            && let Some(command) = receiver.strip_suffix(".Parameters")
            && let Some((adapter, kind)) = command.rsplit_once('.')
            && matches!(
                kind,
                "InsertCommand" | "UpdateCommand" | "DeleteCommand" | "SelectCommand"
            )
            && let [param, _, _, column] = args.as_slice()
            && let Some(key) = evidence::binding_name(*column, src, false)
            && let Some(parameter) = evidence::binding_name(*param, src, true)
        {
            self.class
                .commands
                .entry(adapter.into())
                .or_default()
                .entry(kind.into())
                .or_default()
                .bindings
                .push((key, parameter, site));
            return;
        }
        let first_argument = first
            .filter(|a| a.kind() == "identifier")
            .map(|a| text(a, src));
        let flow = first_argument
            .and_then(|name| self.locals.get(name))
            .map(|local| &local.flow);
        let ordered_args = args.iter().all(|a| positional(*a, src));
        let simple_call = ordered_args
            && args.iter().skip(1).all(|a| {
                argument_value(*a)
                    .is_some_and(|v| v.kind() == "identifier" || v.kind().ends_with("_literal"))
            });
        let state = simple_call
            .then(|| {
                flow.and_then(|f| f.state)
                    .or_else(|| first.and_then(|a| self.filtered_rows(a).map(|(_, s)| s)))
            })
            .flatten();
        // A constructor initializer starts with its colon.
        let mut expression = describe(written, src).trim_start_matches(':').to_owned();
        if let Some(result) = result_target(written, src) {
            expression.push_str(&format!(" -> {result}"));
        }
        let receiver_label = target
            .map(|value| describe(value, src).trim_start_matches("this.").to_owned())
            .unwrap_or_else(|| receiver.to_owned());
        let this_member = target.is_some_and(|value| text(value, src).starts_with("this."));
        let hidden = !this_member
            && target.is_some()
            && receiver_label
                .split(['.', '<'])
                .next()
                .is_some_and(|first| self.visible.iter().any(|name| name == first));
        self.calls.push(Call {
            context: self.context(node, expression),
            construction,
            deferred: self.deferred,
            receiver: receiver_label,
            local_type,
            name: name.into(),
            arity: args.len(),
            first_argument: first_argument.map(str::to_owned),
            arg_types: args
                .iter()
                .map(|a| {
                    if ordered_args {
                        argument_value(*a).and_then(|v| self.type_of(v))
                    } else {
                        None
                    }
                })
                .collect(),
            arg_fields: args
                .iter()
                .map(|a| {
                    if ordered_args {
                        argument_value(*a).and_then(|v| self.field_name(v))
                    } else {
                        None
                    }
                })
                .collect(),
            state,
            forwards: simple_call && flow.is_some_and(|f| f.forwards),
            site,
            hidden,
            generics: self.generics.clone(),
            this_member,
            type_args,
            cast,
            target: None,
            static_type: None,
            hidden_target: None,
        });

        // Keep state evidence for locally created tables and explicit filtered copies.
        // Other calls can mutate or retain table references.
        if self.filtered_rows(node).is_some() {
            return;
        }
        if name == "Add" {
            if let Some(table) = receiver.strip_suffix(".Rows") {
                if let Some(local) = self.locals.get_mut(table)
                    && local.flow.fresh_table
                {
                    local.flow.state = Some(RowState::Added);
                } else {
                    self.forget(table);
                }
                return;
            }
            if let Some(table) = receiver.strip_suffix(".Columns") {
                if let Some(local) = self.locals.get_mut(table) {
                    local.flow.forwards = false;
                }
                return;
            }
        }
        if let Some(root) = target.and_then(|v| receiver_name(v, src)) {
            self.forget(root);
        }
        for arg in args {
            if let Some(root) = argument_value(arg).and_then(|v| receiver_name(v, src)) {
                self.forget(root);
            }
        }
    }

    fn visit(&mut self, node: Node<'_>) {
        if !scope(node.kind()) {
            return self.walk(node);
        }
        let outer = self.visible.len();
        let locals: Vec<_> = self.locals.keys().cloned().collect();
        declared_names(node, self.source, &mut self.visible);
        self.walk(node);
        self.visible.truncate(outer);
        // A local does not outlive its scope, where a field can have its name.
        self.locals
            .retain(|name, _| locals.binary_search(name).is_ok());
    }

    fn walk(&mut self, node: Node<'_>) {
        let file = self.file;
        let src = self.source;
        let site = || Site::new(file, node.start_position().row + 1);
        match node.kind() {
            "block" | "switch_body" => {
                let outer: Vec<_> = self.locals.keys().cloned().collect();
                // A local function hides a method in this scope, also above it.
                let hidden = self.local_functions.clone();
                local_functions(node, src, &mut self.local_functions);
                for part in children(node) {
                    self.visit(part);
                }
                self.locals
                    .retain(|name, _| outer.binary_search(name).is_ok());
                self.local_functions = hidden;
                return;
            }
            "variable_declaration" => {
                let declared = field(node, "type", src);
                for decl in children(node).filter(|v| v.kind() == "variable_declarator") {
                    let name = field(decl, "name", src);
                    let value = children(decl).find(|n| {
                        Some(*n) != decl.child_by_field_name("name")
                            && n.kind() != "bracketed_argument_list"
                    });
                    let ty = if declared == "var" {
                        value.and_then(|n| self.type_of(n))
                    } else {
                        Some(declared.into())
                    };
                    let flow = value.map_or_else(Flow::default, |n| self.new_flow(n));
                    if let Some(value) = value {
                        self.visit(value);
                        if matches!(
                            value.kind(),
                            "element_access_expression" | "member_access_expression"
                        ) {
                            self.effect(
                                decl,
                                name.into(),
                                format!("Read {} into {name}", describe(value, src)),
                            );
                        }
                        if let Some(alias) = receiver_name(value, src) {
                            self.forget(alias);
                        }
                    }
                    self.locals.insert(name.into(), Local { ty, flow });
                }
                return;
            }
            "assignment_expression" => {
                assignment(node, src, site(), self.nested, self.class);
                if let (Some(lhs), Some(rhs)) = (
                    node.child_by_field_name("left"),
                    node.child_by_field_name("right"),
                ) {
                    if field(node, "operator", src) == "+="
                        && matches!(field(lhs, "name", src), "Click" | "ItemClick")
                    {
                        if let Some((name, lambda)) = click_lambda(node, src) {
                            self.lambda_handler(name, lambda);
                        }
                        return;
                    }
                    let flow = self.new_flow(rhs);
                    if lhs.kind() == "member_access_expression"
                        && let Some(receiver) = lhs.child_by_field_name("expression")
                        && receiver.kind() == "invocation_expression"
                    {
                        self.visit(receiver);
                    }
                    self.visit(rhs);
                    let target = describe(lhs, src);
                    if field(node, "operator", src) == "="
                        && rhs.kind() != "object_creation_expression"
                        && !target.ends_with(".SourceVersion")
                        && !target.ends_with(".CommandText")
                        && !target.ends_with(".CommandType")
                    {
                        let value = describe(rhs, src);
                        self.effect(node, target.clone(), format!("Write {target} from {value}"));
                    }
                    if let Some(alias) = receiver_name(rhs, src) {
                        self.forget(alias);
                    }
                    if lhs.kind() == "identifier" && field(node, "operator", src) == "=" {
                        if let Some(local) = self.locals.get_mut(text(lhs, src)) {
                            local.flow = flow;
                        }
                    } else if let Some(root) = receiver_name(lhs, src) {
                        self.forget(root);
                    }
                    return;
                }
            }
            "if_statement" => {
                if let Some(condition) = node.child_by_field_name("condition") {
                    self.visit(condition);
                }
                let before: BTreeMap<_, _> = self
                    .locals
                    .iter()
                    .map(|(name, v)| (name.clone(), v.flow.clone()))
                    .collect();
                if let Some(then) = node.child_by_field_name("consequence") {
                    self.visit(then);
                }
                let when_true: BTreeMap<_, _> = self
                    .locals
                    .iter_mut()
                    .filter_map(|(name, v)| {
                        before.get(name).map(|flow| {
                            (name.clone(), std::mem::replace(&mut v.flow, flow.clone()))
                        })
                    })
                    .collect();
                self.locals.retain(|name, _| before.contains_key(name));
                if let Some(otherwise) = node.child_by_field_name("alternative") {
                    self.visit(otherwise);
                }
                self.locals.retain(|name, _| before.contains_key(name));
                for (name, local) in &mut self.locals {
                    if when_true.get(name) != Some(&local.flow) {
                        local.flow = Flow::default();
                    }
                }
                return;
            }
            "for_statement"
            | "foreach_statement"
            | "while_statement"
            | "do_statement"
            | "switch_statement"
            | "switch_expression"
            | "conditional_expression"
            | "try_statement" => {
                let outer: Vec<_> = self.locals.keys().cloned().collect();
                self.forget_all();
                for part in children(node) {
                    self.visit(part);
                    self.forget_all();
                }
                self.locals
                    .retain(|name, _| outer.binary_search(name).is_ok());
                return;
            }
            "return_statement" => {
                if let Some(value) = children(node).find(|n| !n.is_extra()) {
                    self.visit(value);
                    if !self.deferred && value.kind() != "invocation_expression" {
                        self.effect(
                            node,
                            "return".into(),
                            format!("Return {}", describe(value, src)),
                        );
                    }
                }
                return;
            }
            "invocation_expression" | "object_creation_expression" => {
                for part in children(node) {
                    self.visit(part);
                }
                self.invocation(node);
                return;
            }
            "lambda_expression" | "anonymous_method_expression" | "local_function_statement" => {
                let outer = self.generics.len();
                self.generics.extend(type_parameters(node, src));
                self.later(node);
                self.generics.truncate(outer);
                return;
            }
            _ => {}
        }
        for part in children(node) {
            self.visit(part);
        }
    }
}

// A node whose variables only its own code sees.
fn scope(kind: &str) -> bool {
    matches!(
        kind,
        "block"
            | "switch_body"
            | "for_statement"
            | "foreach_statement"
            | "while_statement"
            | "using_statement"
            | "fixed_statement"
            | "catch_clause"
            | "lambda_expression"
            | "anonymous_method_expression"
            | "local_function_statement"
            | "query_expression"
            | "switch_expression_arm"
    )
}

// The names that one scope declares, which hide a type or a property in it.
fn declared_names(node: Node<'_>, source: &str, names: &mut Vec<String>) {
    match node.kind() {
        "implicit_parameter" => {
            names.push(text(node, source).into());
        }
        "foreach_statement" => {
            if let Some(left) = node.child_by_field_name("left")
                && left.kind() == "identifier"
            {
                names.push(text(left, source).into());
            }
        }
        "parameter"
        | "variable_declarator"
        | "catch_declaration"
        | "declaration_pattern"
        | "recursive_pattern"
        | "var_pattern"
        | "declaration_expression"
        | "parenthesized_variable_designation"
        | "from_clause"
        | "let_clause"
        | "join_clause"
        | "join_into_clause"
        | "query_expression" => {
            for name in node.children_by_field_name("name", &mut node.walk()) {
                if name.kind() == "identifier" {
                    names.push(text(name, source).into());
                }
            }
        }
        _ => {}
    }
    for part in children(node).filter(|part| !scope(part.kind())) {
        declared_names(part, source, names);
    }
}

// The `using` directives written directly in a file or namespace. `using static`
// and `global using` are not followed.
fn directives(node: Node<'_>, ns: &str, source: &str, usings: &mut Vec<Using>) {
    let depth = if ns.is_empty() {
        0
    } else {
        ns.split('.').count()
    };
    for directive in children(node).filter(|n| n.kind() == "using_directive") {
        if directive
            .children(&mut directive.walk())
            .any(|part| matches!(part.kind(), "static" | "global"))
        {
            continue;
        }
        let alias = directive.child_by_field_name("name");
        let Some(target) = children(directive)
            .filter(|part| Some(*part) != alias && !part.is_extra())
            .last()
            .and_then(|target| dotted(text(target, source)))
        else {
            continue;
        };
        let using = Using {
            depth,
            alias: alias.map(|name| text(name, source).into()),
            target,
        };
        if !usings.contains(&using) {
            usings.push(using);
        }
    }
}

fn type_parameters(node: Node<'_>, source: &str) -> Vec<String> {
    let list = child(node, "type_parameter_list");
    let parameters = list
        .into_iter()
        .flat_map(children)
        .filter(|p| !p.is_extra());
    parameters
        .map(|p| field(p, "name", source).to_owned())
        .collect()
}

// Properties, events and nested names, and which fields are shared or private.
fn members(node: Node<'_>, body: Node<'_>, source: &str, class: &mut Class) {
    let interface = node.kind() == "interface_declaration";
    class.hidden.extend(type_parameters(node, source));
    for member in children(body) {
        let modifiers: Vec<_> = children(member)
            .filter(|n| n.kind() == "modifier")
            .map(|n| text(n, source))
            .collect();
        let shared = modifiers.iter().any(|m| matches!(*m, "static" | "const"));
        let private = !interface
            && !modifiers
                .iter()
                .any(|m| matches!(*m, "public" | "protected" | "internal"));
        let declarators = || {
            child(member, "variable_declaration")
                .into_iter()
                .flat_map(children)
                .filter(|n| n.kind() == "variable_declarator")
                .map(|n| field(n, "name", source))
        };
        let mut found = Vec::new();
        match member.kind() {
            "field_declaration" => found.extend(declarators()),
            "event_field_declaration" => {
                for name in declarators() {
                    class.events.insert(name.into());
                    found.push(name);
                }
            }
            "event_declaration" if child(member, "explicit_interface_specifier").is_none() => {
                class.events.insert(field(member, "name", source).into());
                found.push(field(member, "name", source));
            }
            // An explicit implementation is not a member that a name reaches.
            "property_declaration" if child(member, "explicit_interface_specifier").is_none() => {
                let name = field(member, "name", source);
                class
                    .properties
                    .insert(name.into(), field(member, "type", source).into());
                found.push(name);
            }
            "class_declaration"
            | "interface_declaration"
            | "struct_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "delegate_declaration" => {
                class.nested.insert(type_name(member, source));
            }
            _ => {}
        }
        for name in found {
            if shared {
                class.statics.insert(name.into());
            }
            if private {
                class.private.insert(name.into());
            }
        }
    }
}

fn read_class(
    node: Node<'_>,
    file: &str,
    source: &str,
    blocks: &guards::Blocks,
    class: &mut Class,
) {
    let interface = node.kind() == "interface_declaration";
    class.interface |= interface;
    class.contract |= interface && attribute(node, "ServiceContract", source);
    class.partial |= modified(node, "partial", source);
    class.public |= modified(node, "public", source);
    let file_local = modified(node, "file", source);
    class.file_local |= file_local;
    class.type_params = type_parameters(node, source);
    if let Some(list) = child(node, "base_list") {
        // A primary constructor gives the base class its arguments here.
        let entries = children(list).filter(|n| n.kind() != "argument_list" && !n.is_extra());
        for (position, base) in entries.enumerate() {
            let name = text(base, source).replace(' ', "");
            if position == 0 && node.kind() == "class_declaration" && !interface_name(&name) {
                class.extends.push(class.bases.len());
            }
            if let Some((ty, arg)) = name.split_once('<')
                && ty.rsplit('.').next() == Some("ClientBase")
            {
                class.channel = arg.strip_suffix('>').map(str::to_owned);
            }
            let arguments = base_arguments(&name);
            if !arguments.is_empty() || !class.base_args.is_empty() {
                class.base_args.resize(class.bases.len(), Vec::new());
                class.base_args.push(arguments);
            }
            class.bases.push(name);
        }
    }

    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    members(node, body, source, class);
    for member in children(body).filter(|member| member.kind() == "field_declaration") {
        if let Some(decl) = child(member, "variable_declaration") {
            variables(decl, source, &mut class.fields);
        }
    }
    primary_parameters(node, source, class);
    for member in children(body).filter(|member| {
        matches!(
            member.kind(),
            "method_declaration" | "constructor_declaration"
        )
    }) {
        let mut locals = BTreeMap::new();
        let mut params = Vec::new();
        let mut param_names = Vec::new();
        let mut optional = 0;
        let mut variadic = false;
        if let Some(list) = member.child_by_field_name("parameters") {
            variadic = list
                .children(&mut list.walk())
                .any(|part| part.kind() == "params");
            for p in children(list).filter(|p| p.kind() == "parameter") {
                optional += usize::from(p.children(&mut p.walk()).any(|part| part.kind() == "="));
                let ty = field(p, "type", source);
                locals.insert(
                    field(p, "name", source).into(),
                    Local {
                        ty: Some(ty.into()),
                        flow: Flow {
                            forwards: params.is_empty(),
                            ..Flow::default()
                        },
                    },
                );
                params.push(ty.into());
                param_names.push(field(p, "name", source).into());
            }
        }
        let mut visible = Vec::new();
        declared_names(member, source, &mut visible);
        let mut walk = Body {
            file,
            source,
            blocks,
            class,
            locals,
            calls: Vec::new(),
            effects: Vec::new(),
            local_functions: BTreeSet::new(),
            visible,
            generics: type_parameters(member, source),
            nested: false,
            deferred: false,
        };
        let method = member.kind() == "method_declaration";
        let modifiers: Vec<_> = children(member)
            .filter(|n| n.kind() == "modifier")
            .map(|n| text(n, source))
            .collect();
        let static_constructor = !method && modifiers.contains(&"static");
        let has = |modifier| modifiers.contains(&modifier);
        let access = if static_constructor || has("public") || has("internal") {
            Access::Open
        } else if has("protected") {
            Access::Protected
        } else if has("private") || node.kind() != "interface_declaration" {
            Access::Private
        } else {
            Access::Open
        };
        let access = match access {
            Access::Open | Access::Protected if file_local => Access::File,
            _ => access,
        };
        if let Some(initializer) = child(member, "constructor_initializer") {
            walk.initializer(initializer, field(member, "name", source));
        } else if !method
            && !static_constructor
            && (walk.class.partial || !walk.class.bases.is_empty())
        {
            walk.implicit_base(member);
        }
        if let Some(body) = member.child_by_field_name("body") {
            walk.visit(body);
        }
        if method || !params.is_empty() || !walk.effects.is_empty() || !walk.calls.is_empty() {
            let setup = !method
                && params.is_empty()
                && walk.effects.is_empty()
                && walk.calls.iter().all(|call| call.construction);
            walk.class.methods.push(Method {
                setup,
                static_constructor,
                name: field(member, "name", source).into(),
                site: Site::new(file, member.start_position().row + 1),
                params,
                param_names,
                constructor: !method,
                is_static: method && modifiers.contains(&"static"),
                access,
                explicit: child(member, "explicit_interface_specifier")
                    .map(|name| text(name, source).trim_end_matches('.').trim().to_owned()),
                overrides: has("override"),
                optional,
                variadic,
                type_params: type_parameters(member, source),
                effects: walk.effects,
                inheritable: method
                    && !modifiers.contains(&"static")
                    && modifiers
                        .iter()
                        .any(|m| matches!(*m, "public" | "protected" | "internal")),
                calls: walk.calls,
                operation: attribute(member, "OperationContract", source),
            });
        }
    }
}

// A class's primary constructor parameters are its private members: they hide
// a type of the same name and type a receiver.
fn primary_parameters(node: Node<'_>, source: &str, class: &mut Class) {
    if node.kind() != "class_declaration" {
        return;
    }
    let Some(list) = child(node, "parameter_list") else {
        return;
    };
    for parameter in children(list).filter(|p| p.kind() == "parameter") {
        let name = field(parameter, "name", source);
        // A member of the same name is what the class's code reaches.
        if !class.fields.contains_key(name) && !class.properties.contains_key(name) {
            let ty = field(parameter, "type", source);
            class.fields.insert(name.into(), ty.into());
            class.private.insert(name.into());
        }
    }
}

// The name in a type's identity: `Box\`1` for `Box<T>`.
fn type_name(decl: Node<'_>, source: &str) -> String {
    let name = field(decl, "name", source);
    let Some(list) = child(decl, "type_parameter_list") else {
        return name.into();
    };
    let arity = children(list).filter(|n| !n.is_extra()).count();
    format!("{name}`{arity}")
}

// By convention an interface is `I` and a capital letter.
fn interface_name(base: &str) -> bool {
    let mut letters = base_name(base).chars();
    letters.next() == Some('I') && letters.next().is_some_and(char::is_uppercase)
}

fn modified(node: Node<'_>, modifier: &str, source: &str) -> bool {
    children(node).any(|n| n.kind() == "modifier" && text(n, source) == modifier)
}

// `[assembly: InternalsVisibleTo(..)]`, also inside `#if`.
fn befriends(root: Node<'_>, source: &str) -> bool {
    children(root).any(|node| match node.kind() {
        "global_attribute" => attributed(node, "InternalsVisibleTo", source),
        kind => kind.starts_with("preproc") && befriends(node, source),
    })
}

fn declarations(
    node: Node<'_>,
    ns: &str,
    usings: &[Using],
    file: &str,
    source: &str,
    blocks: &guards::Blocks,
    types: &mut Types,
) {
    let mut ns = ns.to_owned();
    let mut usings = usings.to_vec();
    directives(node, &ns, source, &mut usings);
    for decl in children(node) {
        let name = type_name(decl, source);
        let qualified = if ns.is_empty() {
            name
        } else {
            format!("{ns}.{name}")
        };
        match decl.kind() {
            "class_declaration" | "interface_declaration" => {
                let mut key = qualified.clone();
                let mut part = 1;
                // A part that sees other directives reads its names by itself.
                while types.get(&key).is_some_and(|class| class.usings != usings) {
                    part += 1;
                    key = format!("{qualified}{PART}{part}");
                }
                let class = types.entry(key).or_default();
                class.usings.clone_from(&usings);
                read_class(decl, file, source, blocks, class);
            }
            // Only their names take part in lookup.
            "struct_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "delegate_declaration" => {
                let class = types.entry(qualified).or_default();
                class.public |= modified(decl, "public", source);
                class.file_local |= modified(decl, "file", source);
                class.delegate |= decl.kind() == "delegate_declaration";
            }
            "namespace_declaration" => {
                if let Some(body) = decl.child_by_field_name("body") {
                    declarations(body, &qualified, &usings, file, source, blocks, types);
                }
            }
            "file_scoped_namespace_declaration" => {
                ns = qualified;
                declarations(decl, &ns, &usings, file, source, blocks, types);
            }
            _ => {}
        }
    }
}

pub(crate) fn extract(file: &str, source: &str, types: &mut Types) -> Result<Vec<Span>> {
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into())?;
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| anyhow::anyhow!("Cannot parse {file}"))?;
    ensure!(!tree.root_node().has_error(), "C# syntax error in {file}");
    let blocks = guards::Blocks::default();
    declarations(tree.root_node(), "", &[], file, source, &blocks, types);
    if befriends(tree.root_node(), source) {
        types.entry(FRIEND.into()).or_default();
    }
    // A class that is not partial is complete here, so only the text of its
    // buttons is stored. A partial class is filtered again after its parts are
    // merged.
    for class in types.values_mut() {
        if class.partial {
            class.drop_declared_non_buttons();
        } else {
            class.finish_controls();
        }
    }
    Ok(search::spans(tree.root_node(), source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_call_arguments_and_only_proven_row_states() -> Result<()> {
        let mut types = Types::new();
        extract(
            "Form.cs",
            r#"
            partial class Form {
                Adapter adapter;
                void Send(DataTable rows) {
                    adapter.Update(rows);
                    var added = new DataTable();
                    added.Rows.Add(1);
                    Forward(added);
                    var changed = rows.GetChanges(DataRowState.Modified);
                    adapter.Update(changed);
                    adapter.Update(rows.GetChanges(DataRowState.Deleted));
                    adapter.Update(rows.Select("", "", DataViewRowState.ModifiedCurrent));
                    var mixed = new DataTable();
                    if (flag) mixed.Rows.Add(1);
                    adapter.Update(mixed);
                    Check(1, "label", true, new Parcel(), customer);
                }
            }
        "#,
            &mut types,
        )?;
        let mut designer = Types::new();
        extract(
            "Form.Designer.cs",
            "partial class Form { Customer customer; }",
            &mut designer,
        )?;
        types
            .get_mut("Form")
            .unwrap()
            .merge(designer.remove("Form").unwrap());
        let calls = &types["Form"].methods[0].calls;
        let updates: Vec<_> = calls.iter().filter(|call| call.name == "Update").collect();
        assert!(updates[0].forwards);
        assert_eq!(updates[0].arg_types, [Some("DataTable".into())]);
        assert_eq!(updates[1].state, Some(RowState::Modified));
        assert_eq!(updates[2].state, Some(RowState::Deleted));
        assert_eq!(updates[3].state, Some(RowState::Modified));
        assert_eq!(updates[3].arg_types, [Some("DataRow[]".into())]);
        assert_eq!(updates[4].state, None);
        let forward = calls.iter().find(|call| call.name == "Forward").unwrap();
        assert_eq!(forward.receiver, "this");
        assert_eq!(forward.state, Some(RowState::Added));
        let check = calls.iter().find(|call| call.name == "Check").unwrap();
        assert_eq!(
            check.arg_types,
            ["int", "string", "bool", "Parcel", "Customer"].map(|ty| Some(ty.to_owned()))
        );
        Ok(())
    }

    #[test]
    fn local_functions_are_scoped_and_only_unchained_instance_constructors_call_base() -> Result<()>
    {
        let mut types = Types::new();
        extract(
            "Form.cs",
            r#"
            class Sheet : Base {
                Sheet() {}
                Sheet(int a) : this() {}
                static Sheet() {}
                void Run(int a) {
                    switch (a) {
                        case 1: void Step() { } break;
                        default: Step(); break;
                    }
                    { Stop(); void Stop() { } }
                    Step();
                    Stop();
#if DEBUG
                    void Trace() { }
#endif
                    Trace();
                }
            }
            class Plain { Plain() {} }
        "#,
            &mut types,
        )?;
        let calls: Vec<Vec<_>> = types["Sheet"]
            .methods
            .iter()
            .map(|m| {
                let names = m
                    .calls
                    .iter()
                    .map(|c| (c.receiver.as_str(), c.name.as_str()));
                names.collect()
            })
            .collect();
        assert_eq!(
            calls,
            [
                vec![("base", "base")],
                vec![("this", "Sheet")],
                vec![("this", "Step"), ("this", "Stop")],
            ]
        );
        assert!(types["Plain"].methods.is_empty());
        Ok(())
    }

    #[test]
    fn a_space_before_the_nullable_mark_still_declares_a_button() -> Result<()> {
        let mut types = Types::new();
        extract(
            "Pane.Designer.cs",
            r#"
            partial class Pane {
                private System.Windows.Forms.Button ? spaced;
                void InitializeComponent() { this.spaced.Text = "Spaced"; }
            }
        "#,
            &mut types,
        )?;
        assert!(types["Pane"].controls.contains_key("spaced"));
        Ok(())
    }

    #[test]
    fn merges_partial_command_properties_without_hiding_conflicts() -> Result<()> {
        let mut types = Types::new();
        let mut generated = Types::new();
        extract(
            "Adapter.cs",
            r#"
            partial class Adapter {
                void Wire() {
                    adapter.InsertCommand.CommandType = CommandType.StoredProcedure;
                    adapter.InsertCommand.CommandText = "dbo.Create";
                    adapter.UpdateCommand.CommandType = CommandType.StoredProcedure;
                }
            }
        "#,
            &mut types,
        )?;
        extract(
            "Generated.cs",
            r#"
            partial class Adapter {
                void Init() {
                    adapter.InsertCommand.CommandText = "dbo.Other";
                    adapter.UpdateCommand.CommandText = "dbo.Edit";
                    adapter.DeleteCommand.CommandType = CommandType.StoredProcedure;
                    adapter.SelectCommand.CommandType = CommandType.StoredProcedure;
                }
            }
        "#,
            &mut generated,
        )?;
        let mut generated = generated.remove("Adapter").unwrap();
        generated.set_file("Copy.cs");
        types.get_mut("Adapter").unwrap().merge(generated);
        let commands = &types["Adapter"].commands["adapter"];
        assert_eq!(commands.len(), 4);
        assert!(commands["InsertCommand"].ambiguous);
        assert!(commands["UpdateCommand"].stored);
        let (procedure, site) = commands["UpdateCommand"].procedure.as_ref().unwrap();
        assert_eq!(procedure, "dbo.Edit");
        assert_eq!(site.file, "Copy.cs");
        Ok(())
    }
}
