/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::io::Read;
#[cfg(not(target_os = "android"))]
use std::path::PathBuf;
#[cfg(not(any(target_os = "android", target_env = "ohos")))]
use std::sync::Mutex;

#[cfg(not(target_os = "android"))]
pub(crate) fn open_resource_protocol_file(path: &str) -> Option<Box<dyn Read + Send>> {
    let dir = resource_root_dir_path().join("resource_protocol");
    let file_path = dir.join(path);
    if file_path.is_file() {
        return Some(Box::new(std::fs::File::open(file_path).ok()?));
    }
    // Packaged builds ship some large resources gzip-compressed (see `./mach package`).
    let file_path = dir.join(format!("{path}.gz"));
    if !file_path.is_file() {
        return None;
    }
    let file = std::fs::File::open(file_path).ok()?;
    Some(Box::new(flate2::read::GzDecoder::new(file)))
}

#[cfg(target_os = "android")]
pub(crate) fn open_resource_protocol_file(path: &str) -> Option<Box<dyn Read + Send>> {
    macro_rules! embed {
        ($($name:literal),* $(,)?) => {
            match path {
                $($name => &include_bytes!(concat!(
                    "../../../resources/resource_protocol/", $name
                ))[..],)*
                _ => return None,
            }
        };
    }
    let bytes: &'static [u8] = embed!(
        "config.css",
        "config.html",
        "license.html",
        "newtab.css",
        "newtab.html",
        "preferences.html",
        "servo-color-negative-no-container.svg",
        "servo-color-positive-no-container.svg",
    );
    Some(Box::new(bytes))
}

#[cfg(target_env = "ohos")]
static RESOURCE_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(target_env = "ohos")]
pub(crate) fn set_resource_dir(resource_dir: PathBuf) {
    if let Err(e) = RESOURCE_DIR.set(resource_dir) {
        log::warn!("Failed to set resource dir: {:?}", e);
    }
}

#[cfg(target_env = "ohos")]
pub(crate) fn resource_root_dir_path() -> PathBuf {
    RESOURCE_DIR
        .get()
        .expect("Attempted to read resources before the resource dir was set")
        .clone()
}

#[cfg(not(any(target_os = "android", target_env = "ohos")))]
static CMD_RESOURCE_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(not(any(target_os = "android", target_env = "ohos")))]
fn resource_root_dir_path() -> PathBuf {
    // This needs to be called before the process is sandboxed
    // as we only give permission to read inside the resources directory,
    // not the permissions the "search" for the resources directory.
    let mut dir = CMD_RESOURCE_DIR.lock().unwrap();
    if let Some(ref path) = *dir {
        return PathBuf::from(path);
    }

    // Try ./resources and ./Resources relative to the directory containing the
    // canonicalized executable path, then each of its ancestors.
    let mut path = std::env::current_exe().unwrap().canonicalize().unwrap();
    while path.pop() {
        path.push("resources");
        if path.is_dir() {
            *dir = Some(path);
            return dir.clone().unwrap();
        }
        path.pop();

        // Check for Resources on mac when using a case sensitive filesystem.
        path.push("Resources");
        if path.is_dir() {
            *dir = Some(path);
            return dir.clone().unwrap();
        }
        path.pop();
    }

    cfg_if::cfg_if! {
        if #[cfg(servo_production)] {
            panic!("Can't find resources directory")
        } else {
            // Static assert that this is really a non-production build, rather
            // than a failure of the build script's production check.
            const _: () = assert!(cfg!(servo_do_not_use_in_production));

            // Try ./resources in the current directory, then each of its ancestors.
            // Not to be used in production builds without considering the security implications!
            let mut path = std::env::current_dir().unwrap();
            loop {
                path.push("resources");
                if path.is_dir() {
                    *dir = Some(path);
                    return dir.clone().unwrap();
                }
                path.pop();

                if !path.pop() {
                    panic!("Can't find resources directory")
                }
            }
        }
    }
}
