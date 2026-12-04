use std::{collections::BTreeSet, path::Path, sync::Arc};

use bridge::{
    instance::{ContentFolder, InstanceID},
    message::MessageToFrontend,
};
use schema::mod_profiles::{ModProfileId, ModProfiles};

use crate::{BackendState, fs::FolderChanges};

fn profiles_path(instance_root: &Path) -> std::path::PathBuf {
    instance_root.join("mod_profiles.json")
}

fn load_profiles(instance_root: &Path) -> ModProfiles {
    let path = profiles_path(instance_root);
    if !path.exists() {
        return ModProfiles::default();
    }
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(e) => {
            log::warn!("Unable to load mod_profiles.json: {:?}", e);
            ModProfiles::default()
        }
    }
}

fn save_profiles(instance_root: &Path, profiles: &ModProfiles) {
    let path = profiles_path(instance_root);
    match serde_json::to_vec_pretty(profiles) {
        Ok(bytes) => {
            if let Err(e) = crate::fs::write_safe(&path, &bytes) {
                log::error!("Unable to save mod_profiles.json: {:?}", e);
            }
        }
        Err(e) => {
            log::error!("Unable to serialize mod_profiles.json: {:?}", e);
        }
    }
}

impl BackendState {
    pub fn handle_request_load_mod_profiles(&self, id: InstanceID) {
        let root = {
            let guard = self.instance_state.read();
            guard.instances.get(id).map(|i| i.root_path.clone())
        };
        let Some(root) = root else { return };
        let profiles = load_profiles(&root);
        self.send.send(MessageToFrontend::ModProfilesUpdated { id, profiles });
    }

    pub fn handle_create_mod_profile(
        &self,
        id: InstanceID,
        name: Arc<str>,
        disabled_mods: BTreeSet<Arc<str>>,
    ) {
        let root = {
            let guard = self.instance_state.read();
            guard.instances.get(id).map(|i| i.root_path.clone())
        };
        let Some(root) = root else { return };
        let mut profiles = load_profiles(&root);
        profiles.create_profile(name, disabled_mods);
        save_profiles(&root, &profiles);
        self.send.send(MessageToFrontend::ModProfilesUpdated { id, profiles });
    }

    pub fn handle_delete_mod_profile(&self, id: InstanceID, profile_id: ModProfileId) {
        let root = {
            let guard = self.instance_state.read();
            guard.instances.get(id).map(|i| i.root_path.clone())
        };
        let Some(root) = root else { return };
        let mut profiles = load_profiles(&root);
        if profiles.delete_profile(profile_id) {
            save_profiles(&root, &profiles);
        }
        self.send.send(MessageToFrontend::ModProfilesUpdated { id, profiles });
    }

    pub fn handle_rename_mod_profile(
        &self,
        id: InstanceID,
        profile_id: ModProfileId,
        name: Arc<str>,
    ) {
        let root = {
            let guard = self.instance_state.read();
            guard.instances.get(id).map(|i| i.root_path.clone())
        };
        let Some(root) = root else { return };
        let mut profiles = load_profiles(&root);
        if profiles.rename_profile(profile_id, name) {
            save_profiles(&root, &profiles);
        }
        self.send.send(MessageToFrontend::ModProfilesUpdated { id, profiles });
    }

    pub fn handle_activate_mod_profile(
        self: &Arc<Self>,
        id: InstanceID,
        profile_id: Option<ModProfileId>,
    ) {
        let (root, mods_dir) = {
            let guard = self.instance_state.read();
            let Some(instance) = guard.instances.get(id) else { return };

            if !instance.processes.is_empty() {
                self.send
                    .send_warning("Cannot switch mod profiles while the instance is running");
                return;
            }

            (
                instance.root_path.clone(),
                instance.content_state[ContentFolder::Mods].path.clone(),
            )
        };

        let mut profiles = load_profiles(&root);
        profiles.active_profile = profile_id;

        let disabled_set: BTreeSet<Arc<str>> = match profile_id {
            None => BTreeSet::new(),
            Some(pid) => profiles
                .profiles
                .iter()
                .find(|p| p.id == pid)
                .map(|p| p.disabled_mods.clone())
                .unwrap_or_default(),
        };

        apply_profile_to_disk(&mods_dir, &disabled_set);

        save_profiles(&root, &profiles);

        self.send.send(MessageToFrontend::ModProfilesUpdated {
            id,
            profiles,
        });

        {
            let mut guard = self.instance_state.write();
            if let Some(instance) = guard.instances.get_mut(id) {
                instance.mark_content_dirty(
                    self,
                    ContentFolder::Mods,
                    FolderChanges::all_dirty(),
                    true,
                );
            }
        }
    }
}

fn apply_profile_to_disk(mods_dir: &Path, disabled_set: &BTreeSet<Arc<str>>) {
    let Ok(entries) = std::fs::read_dir(mods_dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        if file_name.starts_with('.') {
            continue;
        }

        let (stem, currently_disabled) = if let Some(s) = file_name.strip_suffix(".disabled") {
            (s, true)
        } else {
            (file_name, false)
        };

        let should_be_disabled = disabled_set.contains(stem);

        match (currently_disabled, should_be_disabled) {
            (true, false) => {
                let mut new_path = path.clone();
                new_path.set_file_name(stem);
                if let Err(e) = std::fs::rename(&path, &new_path) {
                    log::warn!("Failed to enable mod {:?}: {:?}", path, e);
                }
            }
            (false, true) => {
                let new_name = format!("{}.disabled", stem);
                let new_path = path.with_file_name(new_name);
                if let Err(e) = std::fs::rename(&path, &new_path) {
                    log::warn!("Failed to disable mod {:?}: {:?}", path, e);
                }
            }
            _ => {}
        }
    }
}
