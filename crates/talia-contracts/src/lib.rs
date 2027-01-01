//! Rust types for what the upstream server puts on the wire and stores: the
//! commands, events and projections of orchestration v2, settings, server
//! config and provider types.
//!
//! The types that only RPC methods carry (git, pull requests, terminals, ...)
//! and the typed method list are in `talia-contracts-rpc`, so that a crate
//! which does not speak RPC does not wait for them to compile.
//!
//! `tools/contracts-export` exports upstream's Effect schemas as JSON Schema
//! (`schema/`) and generates [`generated`] from it. What JSON Schema cannot
//! say is written by hand in the other modules. `README.md` in this crate
//! describes the mapping and how to regenerate.
//!
//! Everything in [`generated`] is re-exported here, so
//! `talia_contracts::ThreadId` is the type to use.

pub mod datetime;
pub mod forward;
#[rustfmt::skip]
pub mod generated;
pub mod legacy;
mod literal;
pub mod number;
pub mod option;
pub mod serde_util;
pub mod stored;
pub mod strings;

pub use datetime::DateTimeUtc;
pub use forward::{LenientVec, UnknownUnionMember};
pub use generated::methods::{METHODS, RpcMethod};
pub use generated::*;
pub use legacy::ProviderOptionSelections;
pub use number::Number;
pub use option::EffectOption;
pub use stored::Defaulted;
pub use strings::{
    BlankStringError, CliArgsString, GitRefName, NonBlankString, TrimmedNonEmptyString,
    TrimmedString,
};

/// Methods that the pinned upstream does not have: the first is of its
/// redesign, the others are talia's own. Their messages have no types here.
pub const ADDED_METHODS: &[RpcMethod] = &[
    RpcMethod {
        method: "agentSessions.importWithProgress",
        key: "agentSessionsImportWithProgress",
        stream: true,
    },
    RpcMethod {
        method: "agentSessions.list",
        key: "agentSessionsList",
        stream: false,
    },
    RpcMethod {
        method: "agentSessions.importChosen",
        key: "agentSessionsImportChosen",
        stream: true,
    },
    RpcMethod {
        method: "appImport.allowKeys",
        key: "appImportAllowKeys",
        stream: false,
    },
];

/// The capabilities that upstream's contract does not have: those that go with
/// [`ADDED_METHODS`], the notices on phones (`talia-notices`), the pictures a
/// server keeps as icons (`talia-projects`), GitHub's issues read together
/// (`talia-issues`), limits that the server itself reads again after a reset
/// (`talia-providers`), and a session for another address of the server
/// (`talia-auth`). The contract's type of them drops
/// what it does not know, so whoever tells them adds these after.
pub const ADDED_CAPABILITIES: &[&str] = &[
    "agentSessionImportProgress",
    "agentSessionList",
    "appImport",
    "appImportKeys",
    // While the account service is out (`talia-connect`).
    "connectOutageRenewal",
    "connectOutageTunnel",
    "gitHubIssueSummaries",
    "limitsReadAfterReset",
    "ownKeyPairing",
    "phoneNotices",
    "projectIconUploads",
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::Value;

    use super::{METHODS, UPSTREAM_COMMIT, generated};

    fn schema_file(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn generated_code_matches_the_committed_schema() {
        let upstream = schema_file(include_str!("../schema/upstream.json"));
        assert_eq!(upstream["commit"], UPSTREAM_COMMIT);
        assert_eq!(upstream["methods"], METHODS.len());
        let rpc = schema_file(include_str!("../schema/rpc.json"));
        let exported: Vec<&str> = rpc["methods"]
            .as_array()
            .unwrap()
            .iter()
            .map(|method| method["method"].as_str().unwrap())
            .collect();
        let generated: Vec<&str> = METHODS.iter().map(|method| method.method).collect();
        assert_eq!(exported, generated);
    }

    /// `schema/surface.json` is read by tools outside Cargo, so nothing else
    /// would notice it going stale.
    #[test]
    fn the_surface_list_matches_the_generated_code() {
        let surface = schema_file(include_str!("../schema/surface.json"));
        assert_eq!(surface["commit"], UPSTREAM_COMMIT);
        let listed: Vec<(&str, bool)> = surface["methods"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["method"].as_str().unwrap(),
                    row["stream"].as_bool().unwrap(),
                )
            })
            .collect();
        let generated: Vec<(&str, bool)> = METHODS
            .iter()
            .map(|method| (method.method, method.stream))
            .collect();
        assert_eq!(listed, generated);
    }

    #[test]
    fn method_names_are_unique() {
        let names: BTreeSet<&str> = METHODS.iter().map(|method| method.method).collect();
        assert_eq!(names.len(), METHODS.len());
    }

    /// Each default is JSON that upstream's decoder produced, parsed into the
    /// field's type on first use. This proves none of them fails to parse.
    #[test]
    fn every_decoding_default_decodes() {
        assert!(generated::defaults::evaluate_all() > 0);
    }
}
