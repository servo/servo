/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::path::{Path, PathBuf};

use tempfile::TempDir;

/// The directory where Servo should store data such as client storage,
/// web storage, caches, and cookies.
pub enum DataDirectory {
    /// A persistent directory.
    Persistent(PathBuf),
    /// A temporary directory only persisted during this execution.
    Temporary(TempDir),
}

impl DataDirectory {
    /// Return a [`DataDirectory`] that corresponds to a temporary directory. If the system
    /// temporary directory is unwritable, this writes to the given fallback location (typically the
    /// supplied cache directory).
    pub fn temporary_with_fallback(fallback: Option<&Path>) -> Self {
        if let Ok(temp_dir) = TempDir::new() {
            return Self::Temporary(temp_dir);
        };
        let Some(fallback) = fallback else {
            panic!("Cannot write temporary storage directory and no cache directory supplied");
        };

        let fallback = fallback.join("temporary");
        std::fs::create_dir_all(&fallback).expect("Could not write to cache directory");
        let Ok(temp_dir) = TempDir::new_in(&fallback) else {
            panic!("Could not write to cache directory.");
        };
        Self::Temporary(temp_dir)
    }

    /// Create a [`DataDirectory`] from a [`PathBuf`].
    pub fn from_path(path: PathBuf) -> Self {
        std::fs::create_dir_all(&path).expect("Could not create storage directory");
        Self::Persistent(path)
    }

    /// Return a [`PathBuf`] to the root of this data directory.
    pub fn path(&self) -> PathBuf {
        match self {
            DataDirectory::Persistent(path) => path.clone(),
            DataDirectory::Temporary(temp_dir) => temp_dir.path().to_owned(),
        }
    }

    /// Return a [`PathBuf`] to a subdirectory of the root of this data directory.
    pub fn subdirectory(&self, name: &str) -> PathBuf {
        self.path().join(name)
    }
}
