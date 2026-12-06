use std::env;
use std::path::PathBuf;

use mntr_fs::Durability;

use crate::writes::Writes;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Nfs,
    Module,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub backend: Backend,
    pub module: String,
    pub claimed_kinds: Vec<String>,
    pub images_only: bool,
    pub claim_images: bool,
    pub probe_health: bool,
    pub drills: bool,
    pub desktop: bool,
    pub volumes_root: PathBuf,
    pub log_path: PathBuf,
    pub state_dir: PathBuf,
    pub settings_dir: PathBuf,
    pub durability: Durability,
}

impl Config {
    pub fn installed() -> Self {
        Self {
            backend: Backend::Nfs,
            module: "mntr".into(),
            claimed_kinds: vec!["ntfs".into()],
            images_only: false,
            claim_images: false,
            probe_health: true,
            drills: false,
            desktop: true,
            volumes_root: "/Volumes".into(),
            log_path: "/var/log/mntr.log".into(),
            state_dir: "/var/run/mntr".into(),
            settings_dir: "/Library/Application Support/mntr".into(),
            durability: Durability::OnCommit,
        }
    }

    pub fn from_environment() -> Self {
        let mut config = Self::installed();
        if let Ok(module) = env::var("MNTR_MODULE") {
            config.module = module;
            config.backend = Backend::Module;
        }
        if env::var("MNTR_BACKEND").is_ok_and(|v| v == "module") {
            config.backend = Backend::Module;
        }
        if let Ok(kinds) = env::var("MNTR_CLAIM") {
            config.claimed_kinds = kinds.split(',').map(String::from).collect();
        }
        config.images_only = env::var("MNTR_IMAGES_ONLY").is_ok_and(|v| v == "1");
        config.claim_images = config.images_only || env::var("MNTR_CLAIM_IMAGES").is_ok_and(|v| v == "1");
        config.probe_health = env::var("MNTR_PROBE_HEALTH").map_or(true, |v| v != "0");
        config.drills = env::var("MNTR_DRILLS").is_ok_and(|v| v == "1");
        config.desktop = env::var("MNTR_DESKTOP").map_or(!config.images_only, |v| v == "1");
        for (variable, field) in
            [("MNTR_VOLUMES_ROOT", &mut config.volumes_root), ("MNTR_LOG", &mut config.log_path), ("MNTR_STATE_DIR", &mut config.state_dir), ("MNTR_SETTINGS_DIR", &mut config.settings_dir)]
        {
            if let Ok(value) = env::var(variable) {
                *field = value.into();
            }
        }
        config.durability = match env::var("MNTR_FLUSH_WITHIN_MS") {
            Ok(value) if !value.is_empty() => Durability::from_environment(),
            _ => Writes::load(&config.settings_dir).durability(),
        };
        config
    }

    pub fn snapshot_path(&self) -> PathBuf {
        self.state_dir.join("status")
    }

    pub fn exports_path(&self) -> PathBuf {
        self.state_dir.join("exports")
    }

    pub fn socket_path(&self) -> PathBuf {
        self.state_dir.join("control.sock")
    }

    pub fn claims(&self, kind: &str, is_disk_image: bool) -> bool {
        self.claimed_kinds.iter().any(|k| k == kind) && self.wants_source(is_disk_image)
    }

    pub fn wants_source(&self, is_disk_image: bool) -> bool {
        match is_disk_image {
            true => self.claim_images,
            false => !self.images_only,
        }
    }
}
