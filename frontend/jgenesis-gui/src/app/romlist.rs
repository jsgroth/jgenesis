use jgenesis_native_config::{RecentOpen, RomSearchDirectory};
use jgenesis_native_driver::config::GamePaths;
use jgenesis_native_driver::extensions::{Console, ConsoleWithSize};
use jgenesis_native_driver::{extensions, m3u};
use regex::Regex;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::{fs, io, thread};

#[must_use]
pub fn new_game_paths(open_path: PathBuf, secondary_paths: Vec<PathBuf>) -> Option<GamePaths> {
    match new_game_paths_inner(open_path.clone(), secondary_paths) {
        Ok(paths) => Some(paths),
        Err(err) => {
            log::error!("Error opening paths for '{}': {err}", open_path.display());
            None
        }
    }
}

fn new_game_paths_inner(
    open_path: PathBuf,
    secondary_paths: Vec<PathBuf>,
) -> io::Result<GamePaths> {
    let mut emu_load_path = open_path.clone();
    let mut emu_load_secondary_paths = secondary_paths;

    let disc_change_options = if m3u::is_m3u(&open_path) {
        let playlist_entries = m3u::parse(&open_path)?;
        emu_load_path = playlist_entries
            .first()
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "m3u playlist is empty"))?;

        // Secondary paths don't make sense when loading from a playlist
        emu_load_secondary_paths.clear();

        playlist_entries
            .into_iter()
            .enumerate()
            .map(|(i, path)| (format!("Disc {}", i + 1), path))
            .collect()
    } else {
        find_all_disc_paths(&open_path)
    };

    Ok(GamePaths { open_path, emu_load_path, emu_load_secondary_paths, disc_change_options })
}

fn find_all_disc_paths(path: &Path) -> Vec<(String, PathBuf)> {
    static DISC_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" \(Disc (\d)\)").unwrap());

    let Some(path_name_str) = path.file_name().and_then(OsStr::to_str) else { return Vec::new() };
    let name_without_disc = DISC_RE.replace(path_name_str, "");
    if name_without_disc.as_ref() == path_name_str {
        return Vec::new();
    }

    let Some(parent) = path.parent() else { return Vec::new() };
    let Ok(read_dir) = parent.read_dir() else { return Vec::new() };

    let mut discs = Vec::new();

    for entry in read_dir {
        let Ok(entry) = entry else { continue };
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else { continue };

        if DISC_RE.replace(file_name, "") != name_without_disc.as_ref() {
            continue;
        }

        let Some(captures) = DISC_RE.captures(file_name) else { continue };

        let disc_number = captures.get(1).unwrap();
        let disc_name = format!("Disc {}", disc_number.as_str());
        discs.push((disc_name, entry.path()));
    }

    discs.sort_by(|a, b| a.0.cmp(&b.0));

    discs
}

#[derive(Debug, Clone)]
pub struct RomMetadata {
    pub full_path: PathBuf,
    pub file_name_no_ext: String,
    pub console: Console,
    pub file_size: u64,
}

pub fn build(rom_search_dirs: &[RomSearchDirectory]) -> Vec<RomMetadata> {
    let mut searched = HashSet::new();
    let mut metadata = Vec::new();
    for rom_search_dir in rom_search_dirs {
        let search_path = jgenesis_common::fix_appimage_relative_path(&rom_search_dir.path);
        search_dir(&search_path, rom_search_dir.recursive, &mut searched, &mut metadata);
    }

    // Remove any .bin files that are referenced in .cue files
    let cd_bin_file_names = metadata
        .iter()
        .filter(|metadata| extensions::from_path(&metadata.full_path).as_deref() == Some("cue"))
        .filter_map(|metadata| {
            let path = Path::new(&metadata.full_path);

            let cue_directory = path.parent()?;
            let cue_contents = fs::read_to_string(path).ok()?;

            let file_paths = parse_bin_wav_file_names(&cue_contents)
                .map(|file_name| cue_directory.join(file_name))
                .filter(|file_path| extensions::from_path(file_path).as_deref() == Some("bin"))
                .collect::<Vec<_>>();
            Some(file_paths)
        })
        .flatten()
        .collect::<HashSet<_>>();

    metadata.retain(|metadata| !cd_bin_file_names.contains(&metadata.full_path));

    metadata.sort_by(|a, b| a.file_name_no_ext.cmp(&b.file_name_no_ext));
    metadata
}

fn search_dir(
    path: &Path,
    recursive: bool,
    searched: &mut HashSet<PathBuf>,
    output: &mut Vec<RomMetadata>,
) {
    let Ok(canonical_path) = path.canonicalize() else { return };

    if !searched.insert(canonical_path) {
        // Prevent potential infinite loops due to symlinks, or avoid double-searching a path if
        // it's contained within multiple search paths
        return;
    }

    let Ok(read_dir) = path.read_dir() else { return };

    for dir_entry in read_dir {
        let Ok(dir_entry) = dir_entry else { continue };
        let Ok(metadata) = dir_entry.metadata() else { continue };
        let entry_path = dir_entry.path();

        if metadata.is_file() {
            let file_name = dir_entry.file_name();
            if let Some(rom_metadata) = process_file(&file_name.to_string_lossy(), &entry_path) {
                output.push(rom_metadata);
            }
        } else if recursive && metadata.is_dir() {
            search_dir(&entry_path, recursive, searched, output);
        }
    }
}

fn process_file(file_name: &str, path: &Path) -> Option<RomMetadata> {
    let ConsoleWithSize { console, file_size: raw_file_size } = Console::from_file(path)?;

    let file_name_no_ext = Path::new(file_name).with_extension("").to_string_lossy().to_string();
    let extension = extensions::from_path(path)?;

    let file_size = match extension.as_str() {
        "cue" => cuebin_file_size(path).ok()?,
        "m3u" => m3u_file_size(path).ok()?,
        _ => raw_file_size,
    };

    Some(RomMetadata { full_path: path.into(), file_name_no_ext, console, file_size })
}

fn cuebin_file_size(cue_path: &Path) -> io::Result<u64> {
    let cue_contents = fs::read_to_string(cue_path)?;
    let cue_directory =
        Path::new(cue_path).parent().expect("Valid file should always have a parent dir");

    let unique_file_names = parse_bin_wav_file_names(&cue_contents).collect::<HashSet<_>>();

    let total_size = unique_file_names
        .iter()
        .map(|file_name| {
            let full_path = cue_directory.join(file_name);
            fs::metadata(full_path).map(|metadata| metadata.len()).unwrap_or(0)
        })
        .sum();
    Ok(total_size)
}

fn m3u_file_size(m3u_path: &Path) -> io::Result<u64> {
    let entries = m3u::parse(m3u_path)?;

    let mut total_size = 0;
    for entry in entries {
        match entry.extension().and_then(OsStr::to_str) {
            Some("cue") => {
                total_size += cuebin_file_size(&entry).unwrap_or(0);
            }
            _ => {
                total_size += fs::metadata(&entry).map(|metadata| metadata.len()).unwrap_or(0);
            }
        }
    }

    Ok(total_size)
}

fn parse_bin_wav_file_names(cue_contents: &str) -> impl Iterator<Item = &str> {
    static LINE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"FILE "(.*)" (?:BINARY|WAVE)"#).unwrap());

    cue_contents
        .lines()
        .filter_map(|line| LINE_RE.captures(line).map(|captures| captures.get(1).unwrap().as_str()))
}

pub fn read_metadata(path: &Path) -> Option<RomMetadata> {
    let file_name = path.file_name().and_then(OsStr::to_str)?;
    process_file(file_name, path)
}

pub fn from_recent_opens(recent_opens: &[RecentOpen]) -> Vec<Option<RomMetadata>> {
    recent_opens
        .iter()
        .map(|RecentOpen { console, path: path_str, .. }| {
            let console = Console::from_str(console).ok()?;
            let path = Path::new(path_str);
            let file_name_no_ext =
                path.with_extension("").file_name()?.to_string_lossy().to_string();
            let metadata = fs::metadata(path).ok()?;

            let file_size = match extensions::from_path(path).as_deref() {
                Some("cue") => cuebin_file_size(path_str).ok()?,
                Some("m3u") => m3u_file_size(path_str).ok()?,
                _ => metadata.len(),
            };

            Some(RomMetadata { full_path: path_str.into(), file_name_no_ext, console, file_size })
        })
        .collect()
}

#[derive(Debug)]
pub struct RomListThreadHandle {
    scan_requests_sender: Sender<Vec<RomSearchDirectory>>,
    scan_request_counter: Arc<AtomicU32>,
}

impl RomListThreadHandle {
    pub fn spawn(rom_list: Arc<Mutex<Vec<RomMetadata>>>, egui_ctx: egui::Context) -> Self {
        let (scan_requests_sender, scan_requests_receiver) =
            mpsc::channel::<Vec<RomSearchDirectory>>();
        let scan_request_counter = Arc::new(AtomicU32::new(0));
        let scan_request_counter_handle = Arc::clone(&scan_request_counter);

        thread::spawn(move || {
            while let Ok(scan_request) = scan_requests_receiver.recv() {
                let new_rom_list = build(&scan_request);
                *rom_list.lock().unwrap() = new_rom_list;

                scan_request_counter.fetch_sub(1, Ordering::SeqCst);
                egui_ctx.request_repaint();
            }
        });

        Self { scan_requests_sender, scan_request_counter: scan_request_counter_handle }
    }

    pub fn request_scan(&self, scan_request: Vec<RomSearchDirectory>) {
        self.scan_request_counter.fetch_add(1, Ordering::SeqCst);
        self.scan_requests_sender.send(scan_request).unwrap();
    }

    pub fn any_scans_in_progress(&self) -> bool {
        self.scan_request_counter.load(Ordering::SeqCst) != 0
    }
}
