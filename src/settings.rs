use crate::gpu::AccelChoice;
use crate::profiles::Profile;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ExistsPolicy {
    Rename,
    Overwrite,
    Skip,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub output_dir: PathBuf,
    pub profile_id: u32,
    pub recent: Vec<u32>,
    pub favorites: Vec<u32>,
    pub custom_profiles: Vec<Profile>,
    /// "Enable GPU Encode Acceleration".
    pub gpu_encode: bool,
    /// "Enable GPU Decode Acceleration".
    pub gpu_decode: bool,
    pub accel: AccelChoice,
    /// "Maximum Simultaneous Running Processes".
    pub max_parallel: u32,
    /// 0 = all cores.
    pub threads: u32,
    pub exists: ExistsPolicy,
    pub snapshot_dir: PathBuf,
    pub snapshot_jpg: bool,
    pub snapshot_deinterlace: bool,
    pub open_folder_after: bool,
    pub same_folder_as_source: bool,
    pub dark: bool,
    /// Cut: bring back the parts marked in a file when it is opened again.
    pub remember_parts: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let videos = dirs::video_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
        let pics = dirs::picture_dir().unwrap_or_else(|| videos.clone());
        Settings {
            output_dir: videos.join("Converted"),
            profile_id: 0,
            recent: vec![],
            favorites: vec![],
            custom_profiles: vec![],
            gpu_encode: true,
            gpu_decode: true,
            accel: AccelChoice::Auto,
            max_parallel: 2,
            threads: 0,
            exists: ExistsPolicy::Rename,
            snapshot_dir: pics.join("Snapshots"),
            snapshot_jpg: false,
            snapshot_deinterlace: false,
            open_folder_after: true,
            same_folder_as_source: false,
            dark: true,
            remember_parts: true,
        }
    }
}

/// Folder of the settings: `REELFORGE_DATA_DIR` when set, else `%APPDATA%\ReelForge`.
pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("REELFORGE_DATA_DIR").map(PathBuf::from).or_else(|| dirs::config_dir().map(|d| d.join("ReelForge")))
}

/// Reads one of ReelForge's own files. A damaged one is put aside as
/// `<name>.damaged`, so saving again does not destroy what is in it.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice(&bytes) {
        Ok(v) => Some(v),
        Err(_) => {
            let mut name = path.file_name().unwrap_or_default().to_os_string();
            name.push(".damaged");
            let _ = std::fs::rename(path, path.with_file_name(name));
            None
        }
    }
}

/// Writes one of ReelForge's own files: complete or not at all.
pub fn write_json<T: Serialize>(path: &Path, value: &T) {
    let Ok(text) = serde_json::to_vec_pretty(value) else { return };
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    let tmp = path.with_file_name(name);
    let whole = std::fs::File::create(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, &text).and_then(|_| f.sync_all()));
    if whole.is_err() || std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

impl Settings {
    /// Neutral settings for documentation pictures (`--screenshot`): nothing
    /// of the person's own setup shows, and nothing is saved.
    pub fn for_screenshot() -> Self {
        Settings { output_dir: PathBuf::from(r"D:\Videos\Converted"), open_folder_after: false, ..Default::default() }
    }
    pub fn load() -> Self {
        data_dir().map(|d| Self::load_from(&d)).unwrap_or_default()
    }
    pub fn load_from(dir: &Path) -> Self {
        read_json(&dir.join("settings.json")).unwrap_or_default()
    }
    pub fn save(&self) {
        if let Some(d) = data_dir() {
            self.save_to(&d);
        }
    }
    pub fn save_to(&self, dir: &Path) {
        write_json(&dir.join("settings.json"), self);
    }
    /// Keeps the 20 most recent profiles.
    pub fn push_recent(&mut self, id: u32) {
        self.recent.retain(|x| *x != id);
        self.recent.insert(0, id);
        self.recent.truncate(20);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_profiles_are_unique_newest_first_and_capped() {
        let mut s = Settings::default();
        for id in 0..30 {
            s.push_recent(id);
        }
        s.push_recent(25);
        assert_eq!(s.recent.len(), 20);
        assert_eq!(s.recent[0], 25);
        assert_eq!(s.recent.iter().filter(|x| **x == 25).count(), 1);
    }

    #[test]
    fn damaged_settings_are_put_aside_not_overwritten() {
        let dir = crate::cut::test_dir("settings");
        let _ = std::fs::remove_dir_all(&dir);
        let s = Settings { max_parallel: 5, ..Default::default() };
        s.save_to(&dir);
        assert_eq!(Settings::load_from(&dir).max_parallel, 5);
        let broken = b"{\"max_parallel\": 5, \"custom_prof";
        std::fs::write(dir.join("settings.json"), broken).unwrap();
        let s = Settings::load_from(&dir);
        assert_eq!(s.max_parallel, Settings::default().max_parallel);
        s.save_to(&dir);
        assert_eq!(std::fs::read(dir.join("settings.json.damaged")).unwrap(), broken);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "no half-written file is left");
    }

    #[test]
    fn settings_from_an_older_version_still_load() {
        // Fields added later fall back to their defaults.
        let s: Settings = serde_json::from_str(r#"{"max_parallel": 3, "dark": false}"#).unwrap();
        assert_eq!(s.max_parallel, 3);
        assert!(!s.dark);
        assert!(s.gpu_encode);
        assert_eq!(s.exists, ExistsPolicy::Rename);
    }

    #[test]
    fn screenshot_settings_show_no_personal_folder() {
        let s = Settings::for_screenshot();
        assert_eq!(s.output_dir, PathBuf::from(r"D:\Videos\Converted"));
    }
}
