//! Where a [`Workspace`](super::Workspace) keeps its files and whether it
//! runs its app-lifetime services. The app uses [`Environment::from_os`];
//! tests point everything at a temporary folder with services off.

use std::path::PathBuf;

pub(super) struct Environment {
    /// The folder the first tab opens on.
    pub home: PathBuf,
    /// Where each file lives; `None` keeps it for the session only.
    pub settings_file: Option<PathBuf>,
    pub recents_file: Option<PathBuf>,
    pub tags_file: PathBuf,
    /// Run the index daemon probe, watchers and other background chores.
    pub services: bool,
}

impl Environment {
    pub fn from_os() -> Self {
        Self {
            home: std::env::home_dir().unwrap_or_else(|| PathBuf::from("/")),
            settings_file: filex::settings::default_settings_file(),
            recents_file: filex::recents::default_recents_file(),
            tags_file: filex::tags::default_tags_file()
                .unwrap_or_else(|| std::env::temp_dir().join("filex").join("tags.json")),
            services: true,
        }
    }
}
