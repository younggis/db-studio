use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResourceKind {
    File,
    Directory,
    Table,
    QueryResult,
    Vector,
    Raster,
    Connection,
    Document,
    Image,
    Map,
    Report,
    Archive,
    IssueSet,
    Verification,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Completeness {
    Full,
    Sample,
    Partial,
    Unknown,
}

impl Default for Completeness {
    fn default() -> Self {
        Self::Full
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceView {
    pub id: String,
    pub kind: ResourceKind,
    pub label: String,
    pub version: u64,
    pub completeness: Completeness,
    #[serde(default)]
    pub metadata: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortSpec {
    pub name: String,
    pub kinds: BTreeSet<ResourceKind>,
    pub min: usize,
    pub max: usize,
    #[serde(default)]
    pub requires_complete: bool,
}

impl PortSpec {
    pub fn single(name: impl Into<String>, kind: ResourceKind) -> Self {
        let mut kinds = BTreeSet::new();
        kinds.insert(kind);
        Self {
            name: name.into(),
            kinds,
            min: 1,
            max: 1,
            requires_complete: true,
        }
    }

    pub fn optional(name: impl Into<String>, kind: ResourceKind) -> Self {
        let mut kinds = BTreeSet::new();
        kinds.insert(kind);
        Self {
            name: name.into(),
            kinds,
            min: 0,
            max: 1,
            requires_complete: false,
        }
    }

    pub fn many(name: impl Into<String>, kinds: impl IntoIterator<Item = ResourceKind>, min: usize, max: usize) -> Self {
        Self {
            name: name.into(),
            kinds: kinds.into_iter().collect(),
            min,
            max,
            requires_complete: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InputRef {
    Slot {
        slot: String,
    },
    StepOutput {
        #[serde(rename = "stepId")]
        step_id: String,
        port: String,
    },
}
