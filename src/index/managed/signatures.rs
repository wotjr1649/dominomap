//! Declaration-only facts for receiver and inheritance lookups.
//! The content key is shared across paths. Attach paths when merging the
//! selected project, just as for a complete class body.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    csharp::{Class, Method, Types},
    graph::Site,
};

#[derive(Serialize, Deserialize)]
struct Declaration {
    bases: Vec<String>,
    contract: bool,
    channel: Option<String>,
    methods: Vec<Signature>,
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
    operation: bool,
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
                    operation: m.operation,
                })
                .collect();
            (
                name,
                Declaration {
                    bases: class.bases.clone(),
                    contract: class.contract,
                    channel: class.channel.clone(),
                    methods,
                },
            )
        })
        .collect();
    serde_json::to_vec(&declarations)
}

pub(super) fn decode(bytes: &[u8]) -> serde_json::Result<Types> {
    let declarations: BTreeMap<String, Declaration> = serde_json::from_slice(bytes)?;
    Ok(declarations
        .into_iter()
        .map(|(name, class)| {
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
                    operation: m.operation,
                    calls: Vec::new(),
                    effects: Vec::new(),
                })
                .collect();
            (
                name,
                Class {
                    bases: class.bases,
                    contract: class.contract,
                    channel: class.channel,
                    methods,
                    ..Class::default()
                },
            )
        })
        .collect())
}
