//! Declaration-only facts for receiver and inheritance lookups.
//! The content key is shared across paths. Attach paths when merging the
//! selected project, just as for a complete class body.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    csharp::{Access, Class, Method, Types, is_zero, lookup::Scopes},
    graph::Site,
};

#[derive(Serialize, Deserialize)]
struct Declaration {
    bases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    extends: Vec<usize>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    public: bool,
    contract: bool,
    channel: Option<String>,
    methods: Vec<Signature>,
    // Members that other classes can reach, and what lookup needs to type them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    properties: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    statics: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    events: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    hidden: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    file_local: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    nested: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    interface: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    type_params: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    base_args: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    delegate: bool,
}

#[derive(Serialize, Deserialize)]
struct Signature {
    name: String,
    line: usize,
    params: Vec<String>,
    param_names: Vec<String>,
    constructor: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    static_constructor: bool,
    inheritable: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_static: bool,
    #[serde(default, skip_serializing_if = "Access::is_open")]
    access: Access,
    operation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    explicit: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    overrides: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    optional: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    variadic: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    type_params: Vec<String>,
}

pub(super) fn encode(types: &Types) -> serde_json::Result<Vec<u8>> {
    let declarations: BTreeMap<_, _> = types
        .iter()
        .map(|(name, class)| {
            let methods = class
                .methods
                .iter()
                .map(|m| Signature {
                    name: m.name.clone(),
                    line: m.site.line,
                    params: m.params.clone(),
                    param_names: m.param_names.clone(),
                    constructor: m.constructor,
                    static_constructor: m.static_constructor,
                    inheritable: m.inheritable,
                    is_static: m.is_static,
                    access: m.access,
                    operation: m.operation,
                    explicit: m.explicit.clone(),
                    overrides: m.overrides,
                    optional: m.optional,
                    variadic: m.variadic,
                    type_params: m.type_params.clone(),
                })
                .collect();
            let reachable = |member: &&String| !class.private.contains(*member);
            let typed = |members: &BTreeMap<String, String>| {
                (members.iter())
                    .filter(|(member, _)| reachable(member))
                    .map(|(member, ty)| (member.clone(), ty.clone()))
                    .collect()
            };
            let named =
                |members: &BTreeSet<String>| members.iter().filter(reachable).cloned().collect();
            (
                name,
                Declaration {
                    bases: class.bases.clone(),
                    extends: class.extends.clone(),
                    public: class.public,
                    contract: class.contract,
                    channel: class.channel.clone(),
                    methods,
                    fields: typed(&class.fields),
                    properties: typed(&class.properties),
                    statics: named(&class.statics),
                    events: named(&class.events),
                    hidden: class.hidden.clone(),
                    file_local: class.file_local,
                    nested: class.nested.clone(),
                    interface: class.interface,
                    type_params: class.type_params.clone(),
                    base_args: class.base_args.clone(),
                    delegate: class.delegate,
                },
            )
        })
        .collect();
    serde_json::to_vec(&declarations)
}

// `scopes` holds the directives, by the position of each class.
pub(super) fn decode(bytes: &[u8], scopes: &Scopes) -> serde_json::Result<Types> {
    let declarations: BTreeMap<String, Declaration> = serde_json::from_slice(bytes)?;
    Ok(declarations
        .into_iter()
        .enumerate()
        .map(|(at, (name, class))| {
            let methods = class
                .methods
                .into_iter()
                .map(|m| Method {
                    name: m.name,
                    site: Site::new("", m.line),
                    params: m.params,
                    param_names: m.param_names,
                    constructor: m.constructor,
                    setup: false,
                    static_constructor: m.static_constructor,
                    inheritable: m.inheritable,
                    is_static: m.is_static,
                    access: m.access,
                    operation: m.operation,
                    explicit: m.explicit,
                    overrides: m.overrides,
                    optional: m.optional,
                    variadic: m.variadic,
                    type_params: m.type_params,
                    calls: Vec::new(),
                    effects: Vec::new(),
                })
                .collect();
            (
                name,
                Class {
                    bases: class.bases,
                    extends: class.extends,
                    public: class.public,
                    contract: class.contract,
                    channel: class.channel,
                    methods,
                    fields: class.fields,
                    properties: class.properties,
                    statics: class.statics,
                    events: class.events,
                    hidden: class.hidden,
                    file_local: class.file_local,
                    nested: class.nested,
                    interface: class.interface,
                    type_params: class.type_params,
                    base_args: class.base_args,
                    delegate: class.delegate,
                    usings: scopes.get(at).to_vec(),
                    ..Class::default()
                },
            )
        })
        .collect())
}
