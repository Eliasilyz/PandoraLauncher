use std::{collections::BTreeSet, sync::Arc};

use serde::{Deserialize, Serialize};

pub type ModProfileId = u64;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModProfile {
    pub id: ModProfileId,
    pub name: Arc<str>,
    #[serde(default)]
    pub disabled_mods: BTreeSet<Arc<str>>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ModProfiles {
    #[serde(default)]
    pub profiles: Vec<ModProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<ModProfileId>,
    #[serde(default)]
    next_id: ModProfileId,
}

impl ModProfiles {
    pub fn create_profile(&mut self, name: Arc<str>, disabled_mods: BTreeSet<Arc<str>>) -> ModProfileId {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.profiles.push(ModProfile { id, name, disabled_mods });
        id
    }

    pub fn delete_profile(&mut self, id: ModProfileId) -> bool {
        let len_before = self.profiles.len();
        self.profiles.retain(|p| p.id != id);
        if self.active_profile == Some(id) {
            self.active_profile = None;
        }
        self.profiles.len() != len_before
    }

    pub fn rename_profile(&mut self, id: ModProfileId, name: Arc<str>) -> bool {
        if let Some(p) = self.profiles.iter_mut().find(|p| p.id == id) {
            p.name = name;
            true
        } else {
            false
        }
    }

    pub fn active(&self) -> Option<&ModProfile> {
        self.active_profile
            .and_then(|id| self.profiles.iter().find(|p| p.id == id))
    }
}
