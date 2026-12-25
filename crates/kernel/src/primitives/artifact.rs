//! Artifact: a durable object produced or consumed by work.
//!
//! Artifacts are the medium of composition between apps. Provenance is
//! written by the kernel, never self-reported: apps hand the kernel an
//! `ArtifactDraft` and the kernel stamps run, capability, grant, and
//! producer onto the stored `Artifact`.
//!
//! Memory is not a separate primitive — it is a query over the artifact
//! store and the run ledger.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{AppId, ArtifactId, ArtifactTypeName, GrantId, RunId};
use crate::primitives::capability::CapabilityRef;

/// Kernel-stamped disclosure class.  Missing class data in alpha state is
/// interpreted as `LocalOnly`; this is deliberately the conservative default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ArtifactDataClass {
    #[default]
    LocalOnly,
    Standard,
}

/// Kernel-written origin of an artifact: run, capability, grant, producer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub run_id: RunId,
    pub capability: CapabilityRef,
    pub grant_id: GrantId,
    pub produced_by: AppId,
    pub recorded_at: DateTime<Utc>,
}

/// What an app may propose: content only, never provenance.
///
/// `artifact_type` must name an artifact type the producing app declared;
/// content is validated against that type's schema before storage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDraft {
    pub artifact_type: ArtifactTypeName,
    pub title: String,
    pub content: Value,
}

/// A stored, provenance-carrying durable object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub artifact_id: ArtifactId,
    pub artifact_type: ArtifactTypeName,
    pub title: String,
    pub content: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purge: Option<ArtifactPurge>,
    pub provenance: Provenance,
    #[serde(default, skip_serializing_if = "is_local_only")]
    pub data_class: ArtifactDataClass,
    /// Kernel-derived links to the artifacts read by the producing run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub derived_from: Vec<ArtifactId>,
}

fn is_local_only(class: &ArtifactDataClass) -> bool {
    *class == ArtifactDataClass::LocalOnly
}

/// Only the owner administration path can create this marker. A JSON null
/// from an app is ordinary content and never implies erasure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "version")]
pub enum ArtifactPurge {
    #[serde(rename = "1")]
    V1 {
        at: DateTime<Utc>,
        content_sha256: String,
    },
}

#[cfg(test)]
mod tests;
