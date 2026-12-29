use crate::Reason::{self, *};
use semver::{Version, VersionReq};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};
use walkdir::WalkDir;

// §4.3 区分 MB 与 MiB。V1 接入后从已锁定的引擎读取实际版本。
const MAX_BYTES: u64 = 512_000_000;
const ENGINE_VERSION: Version = Version::new(10, 0, 0);

#[derive(Deserialize)]
struct Manifest {
    id: String,
    display_name: String,
    engine: String,
    engine_version_range: String,
    languages: Vec<String>,
    default_lang: String,
    files: Vec<Entry>,
    license: License,
    source: Source,
}

#[derive(Deserialize)]
struct Entry {
    path: String,
    sha256: String,
    size_bytes: u64,
}

#[derive(Deserialize)]
struct License {
    name: String,
    author: String,
    source_url: String,
}

#[derive(Deserialize)]
struct Source {
    url: String,
    revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Location {
    Directory(PathBuf),
    // 根目录散包只使用内置清单的同名权重与共享件，不信任旁置清单。
    Loose { file: PathBuf, builtin: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub id: String,
    pub display_name: String,
    pub default_lang: String,
    pub languages: Vec<String>,
    pub total_bytes: u64,
    pub license_name: String,
    pub source_revision: String,
    pub files: Vec<PathBuf>,
    checksums: Vec<String>,
    pub(crate) location: Location,
}

fn permitted(name: &str) -> bool {
    [
        ".tzf.gz", ".onnx.gz", ".bin.gz", ".tpar.gz", ".json", ".txt",
    ]
    .iter()
    .any(|ext| name.ends_with(ext))
}

fn check_metadata(meta: &fs::Metadata) -> Result<(), Reason> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT 还覆盖目录联接点。
        if meta.file_attributes() & 0x400 != 0 {
            return Err(UnsafeFile);
        }
    }
    if !meta.is_file() && !meta.is_dir() {
        return Err(UnsafeFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
            return Err(UnsafeFile);
        }
    }
    Ok(())
}

fn metadata(path: &Path) -> Result<fs::Metadata, Reason> {
    let meta = fs::symlink_metadata(path).map_err(|_| MissingFile)?;
    check_metadata(&meta)?;
    Ok(meta)
}

fn add_bytes(total: &mut u64, size: u64) -> Result<(), Reason> {
    *total = total
        .checked_add(size)
        .filter(|n| *n <= MAX_BYTES)
        .ok_or(TooLarge)?;
    Ok(())
}

pub(crate) type Snapshot = Vec<(PathBuf, u64, SystemTime)>;

impl Location {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Directory(dir) => dir,
            Self::Loose { file, .. } => file,
        }
    }

    // 只读元数据，清单之外的文件不会被打开。拒绝链接，不跟随目录逃逸。
    pub(crate) fn snapshot(&self) -> Result<Snapshot, Reason> {
        let mut total = 0;
        let mut files = Vec::new();
        let root = self.path();
        for entry in WalkDir::new(root)
            .follow_root_links(false)
            .sort_by_file_name()
        {
            let entry = entry.map_err(|_| MissingFile)?;
            let path = entry.path();
            let meta = metadata(path)?;
            if meta.is_dir() {
                continue;
            }
            let name = entry.file_name().to_str().ok_or(UnsafeFile)?;
            if name != "SHA256SUMS" && name != ".DS_Store" && !permitted(name) {
                return Err(UnsafeFile);
            }
            if path != root.join("manifest.json") {
                add_bytes(&mut total, meta.len())?;
            }
            files.push((
                entry.into_path(),
                meta.len(),
                meta.modified().map_err(|_| MissingFile)?,
            ));
        }
        if let Self::Loose { builtin, .. } = self {
            files.extend(Self::Directory(builtin.clone()).snapshot()?);
        }
        Ok(files)
    }

    fn manifest_dir(&self) -> &Path {
        match self {
            Self::Directory(dir) => dir,
            Self::Loose { builtin, .. } => builtin,
        }
    }

    pub(crate) fn validate(&self) -> Result<Package, Reason> {
        self.snapshot()?;
        let root = self.manifest_dir();
        let manifest = read_manifest(root)?;
        let mut paths = Vec::new();
        let mut matched = false;
        for entry in &manifest.files {
            let mut path = root.join(&entry.path);
            if let Self::Loose { file, .. } = self
                && file.file_name() == Some(entry.path.as_ref())
                && entry.path.ends_with(".tzf.gz")
            {
                path = file.clone();
                matched = true;
            }
            if metadata(&path)?.len() != entry.size_bytes {
                return Err(ChecksumMismatch);
            }
            let mut file = File::open(&path).map_err(|_| MissingFile)?;
            let mut hash = Sha256::new();
            let bytes = io::copy(&mut file.by_ref().take(entry.size_bytes + 1), &mut hash)
                .map_err(|_| MissingFile)?;
            if bytes != entry.size_bytes
                || !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&entry.sha256)
            {
                return Err(ChecksumMismatch);
            }
            paths.push(path);
        }
        if matches!(self, Self::Loose { .. }) && !matched {
            return Err(ManifestInvalid);
        }
        let total_bytes: u64 = manifest.files.iter().map(|e| e.size_bytes).sum();
        Ok(Package {
            id: manifest.id,
            display_name: manifest.display_name,
            default_lang: manifest.default_lang,
            languages: manifest.languages,
            total_bytes,
            license_name: manifest.license.name,
            source_revision: manifest.source.revision,
            files: paths,
            checksums: manifest
                .files
                .into_iter()
                .map(|entry| entry.sha256)
                .collect(),
            location: self.clone(),
        })
    }
}

pub(crate) fn loose_names(builtin: &Path) -> Vec<String> {
    read_manifest(builtin)
        .map(|m| {
            m.files
                .into_iter()
                .map(|entry| entry.path)
                .filter(|p| p.ends_with(".tzf.gz") && !p.contains('/'))
                .collect()
        })
        .unwrap_or_default()
}

fn read_manifest(root: &Path) -> Result<Manifest, Reason> {
    metadata(root)?;
    let path = root.join("manifest.json");
    let meta = metadata(&path).map_err(|e| if e == MissingFile { ManifestInvalid } else { e })?;
    if !meta.is_file() {
        return Err(ManifestInvalid);
    }
    if meta.len() > MAX_BYTES {
        return Err(TooLarge);
    }
    let file = File::open(path).map_err(|_| ManifestInvalid)?;
    let m: Manifest = serde_json::from_reader(BufReader::new(file)).map_err(|_| ManifestInvalid)?;
    if m.id.is_empty()
        || !m
            .id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || [
            &m.display_name,
            &m.engine,
            &m.license.name,
            &m.license.author,
            &m.license.source_url,
            &m.source.url,
            &m.source.revision,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
        || !m.languages.contains(&m.default_lang)
        || m.languages.iter().any(|s| s.trim().is_empty())
        || m.files.is_empty()
    {
        return Err(ManifestInvalid);
    }
    let mut seen = HashSet::new();
    let mut total = 0;
    for entry in &m.files {
        let name = &entry.path;
        if name.contains(['\\', ':', '\0'])
            || name
                .split('/')
                .any(|part| part.is_empty() || part.ends_with(['.', ' ']))
            || name == "manifest.json"
            || !seen.insert(name.to_ascii_lowercase())
            || entry.sha256.len() != 64
            || !entry.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ManifestInvalid);
        }
        if !permitted(name) {
            return Err(UnsafeFile);
        }
        add_bytes(&mut total, entry.size_bytes)?;
    }
    if m.engine != "tinyasr" {
        return Err(UnknownEngine);
    }
    // semver 默认使用逗号，定稿示例使用空格分隔比较式。
    let range = &m.engine_version_range;
    let req = VersionReq::parse(range)
        .or_else(|_| VersionReq::parse(&range.split_whitespace().collect::<Vec<_>>().join(", ")))
        .map_err(|_| ManifestInvalid)?;
    if !req.matches(&ENGINE_VERSION) {
        return Err(IncompatVersion);
    }
    Ok(m)
}
