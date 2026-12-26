//! Stage a migration and probe the candidate before the manager commits it.
use super::{package, ActivationPreparation, DataMigrationPreparation, PathBuf};

impl DataMigrationPreparation {
    pub(crate) fn execute(self) -> Result<(Option<String>, String), String> {
        let (candidate_dir, source_digest) = crate::app_data::stage_candidate(
            &self.apps_root,
            &self.app_id,
            &self.candidate,
            self.source_revision_id.as_deref(),
        )?;
        if let Some(migration_revision) = self.migration_revision {
            let payload_dir = PathBuf::from(&migration_revision.payload_dir);
            let document = package::read_document(&payload_dir)?;
            let migration = match &document.data {
                package::AppData::Versioned { migration, .. } => migration,
                package::AppData::None => {
                    return Err("selected migration revision declares no app-owned data".into())
                }
                package::AppData::HostManaged { .. } => {
                    return Err(
                        "host-managed data does not use publisher migration commands".into(),
                    )
                }
            };
            let from = self
                .source_format_version
                .ok_or_else(|| "app-data migration source format is missing".to_string())?;
            if !migration.transitions.iter().any(|transition| {
                transition.from == from && transition.to == self.candidate.format_version
            }) {
                return Err(format!(
                    "migration revision no longer declares app-data transition {from} -> {}",
                    self.candidate.format_version
                ));
            }
            crate::app_data::run_migration_command(
                &payload_dir,
                &candidate_dir,
                &self.app_id,
                &document.backend,
                migration,
                from,
                self.candidate.format_version,
            )?;
        }

        let digest_apps_root = self.apps_root.clone();
        let digest_app_id = self.app_id.clone();
        let digest_candidate_id = self.candidate.revision_id.clone();
        let prepared = ActivationPreparation {
            id: self.app_id,
            revision: self.target_revision,
            apps_root: self.apps_root,
            allow_unsafe_native_backends: self.allow_unsafe_native_backends,
            lifecycle_generation: self.lifecycle_generation,
            kernel_invoker: None,
            data_dir_override: Some(candidate_dir),
            app_config: None,
            surface_files: Default::default(),
        }
        .prepare()?;
        if let Some(client) = prepared.client() {
            client.shutdown();
        }
        let candidate_digest = crate::app_data::revision_digest(
            &digest_apps_root,
            &digest_app_id,
            &digest_candidate_id,
        )?;
        Ok((source_digest, candidate_digest))
    }
}
