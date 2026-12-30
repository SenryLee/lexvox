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

fn check_metadata_detailed(path: &Path, meta: &fs::Metadata) -> Result<(), (Reason, String)> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("<unknown>");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT 还覆盖目录联接点。
        if meta.file_attributes() & 0x400 != 0 {
            return Err((
                UnsafeFile,
                format!("安全检查失败：发现符号链接或目录联接点（{name}）"),
            ));
        }
    }
    if !meta.is_file() && !meta.is_dir() {
        return Err((
            UnsafeFile,
            format!("安全检查失败：包含符号链接或非常规文件（{name}）"),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
            return Err((
                UnsafeFile,
                format!("安全检查失败：数据文件带有可执行权限位（{name}）"),
            ));
        }
    }
    Ok(())
}

fn metadata_detailed(path: &Path) -> Result<fs::Metadata, (Reason, String)> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("<unknown>");
    let meta = fs::symlink_metadata(path)
        .map_err(|e| (MissingFile, format!("文件缺失或无法访问（{name}）：{e}")))?;
    check_metadata_detailed(path, &meta)?;
    Ok(meta)
}

fn add_bytes_detailed(total: &mut u64, size: u64, file_label: &str) -> Result<(), (Reason, String)> {
    *total = total
        .checked_add(size)
        .filter(|n| *n <= MAX_BYTES)
        .ok_or_else(|| {
            (
                TooLarge,
                format!("体积校验失败：累计体积超过 512 MB 上限（触发文件：{file_label}）"),
            )
        })?;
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
    pub(crate) fn snapshot(&self) -> Result<Snapshot, (Reason, String)> {
        let mut total = 0;
        let mut files = Vec::new();
        let root = self.path();
        for entry in WalkDir::new(root)
            .follow_root_links(false)
            .sort_by_file_name()
        {
            let entry = entry.map_err(|e| {
                (
                    MissingFile,
                    format!("目录遍历失败（{}）：{e}", root.display()),
                )
            })?;
            let path = entry.path();
            let meta = metadata_detailed(path)?;
            if meta.is_dir() {
                continue;
            }
            let name = entry.file_name().to_str().ok_or_else(|| {
                (
                    UnsafeFile,
                    format!("安全检查失败：文件名包含非 UTF-8 字符（{}）", path.display()),
                )
            })?;
            if name != "SHA256SUMS" && name != ".DS_Store" && !permitted(name) {
                return Err((
                    UnsafeFile,
                    format!("安全检查失败：存在不支持或可执行文件（{name}）"),
                ));
            }
            if path != root.join("manifest.json") {
                add_bytes_detailed(&mut total, meta.len(), name)?;
            }
            let modified = meta
                .modified()
                .map_err(|e| (MissingFile, format!("读取修改时间失败（{name}）：{e}")))?;
            files.push((entry.into_path(), meta.len(), modified));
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

    pub(crate) fn validate_detailed(&self) -> Result<Package, (Reason, String)> {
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
            let actual_len = metadata_detailed(&path)?.len();
            if actual_len != entry.size_bytes {
                return Err((
                    ChecksumMismatch,
                    format!(
                        "文件大小校验失败（{}）：实际 {} 字节，清单声明 {} 字节",
                        entry.path, actual_len, entry.size_bytes
                    ),
                ));
            }
            let mut file = File::open(&path).map_err(|e| {
                (
                    MissingFile,
                    format!("打开模型文件失败（{}）：{e}", entry.path),
                )
            })?;
            let mut hash = Sha256::new();
            let bytes = io::copy(&mut file.by_ref().take(entry.size_bytes + 1), &mut hash)
                .map_err(|e| {
                    (
                        MissingFile,
                        format!("读取模型文件失败（{}）：{e}", entry.path),
                    )
                })?;
            let actual_sha = format!("{:x}", hash.finalize());
            if bytes != entry.size_bytes || !actual_sha.eq_ignore_ascii_case(&entry.sha256) {
                return Err((
                    ChecksumMismatch,
                    format!(
                        "SHA-256 校验失败（{}）：实际 {}…，预期 {}…",
                        entry.path,
                        &actual_sha[..12.min(actual_sha.len())],
                        &entry.sha256[..12.min(entry.sha256.len())]
                    ),
                ));
            }
            paths.push(path);
        }
        if matches!(self, Self::Loose { .. }) && !matched {
            return Err((
                ManifestInvalid,
                "散包匹配失败：文件名与内置清单中的主权重 (.tzf.gz) 不匹配".to_owned(),
            ));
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

fn read_manifest(root: &Path) -> Result<Manifest, (Reason, String)> {
    metadata_detailed(root)?;
    let path = root.join("manifest.json");
    let meta = metadata_detailed(&path).map_err(|(e, detail)| {
        if e == MissingFile {
            (
                ManifestInvalid,
                "清单校验失败：目录中缺少 manifest.json".to_owned(),
            )
        } else {
            (e, detail)
        }
    })?;
    if !meta.is_file() {
        return Err((
            ManifestInvalid,
            "清单校验失败：manifest.json 不是常规文件".to_owned(),
        ));
    }
    if meta.len() > MAX_BYTES {
        return Err((TooLarge, "清单校验失败：manifest.json 体积超限".to_owned()));
    }
    let file = File::open(&path)
        .map_err(|e| (ManifestInvalid, format!("打开 manifest.json 失败：{e}")))?;
    let m: Manifest = serde_json::from_reader(BufReader::new(file))
        .map_err(|e| (ManifestInvalid, format!("解析 manifest.json 失败：{e}")))?;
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
        return Err((
            ManifestInvalid,
            "清单校验失败（manifest.json）：必填字段缺失或格式无效（id/languages/default_lang/files）"
                .to_owned(),
        ));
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
            return Err((
                ManifestInvalid,
                format!("清单校验失败（manifest.json）：文件项路径或 sha256 格式非法（{name}）"),
            ));
        }
        if !permitted(name) {
            return Err((
                UnsafeFile,
                format!("安全检查失败（manifest.json）：声明了不允许的扩展名（{name}）"),
            ));
        }
        add_bytes_detailed(&mut total, entry.size_bytes, name)?;
    }
    if m.engine != "tinyasr" {
        return Err((
            UnknownEngine,
            format!(
                "引擎不适配（manifest.json）：engine={}（当前仅支持 tinyasr）",
                m.engine
            ),
        ));
    }
    // semver 默认使用逗号，定稿示例使用空格分隔比较式。
    let range = &m.engine_version_range;
    let req = VersionReq::parse(range)
        .or_else(|_| VersionReq::parse(&range.split_whitespace().collect::<Vec<_>>().join(", ")))
        .map_err(|_| {
            (
                ManifestInvalid,
                format!("清单校验失败（manifest.json）：engine_version_range 无法解析（{range}）"),
            )
        })?;
    if !req.matches(&ENGINE_VERSION) {
        return Err((
            IncompatVersion,
            format!(
                "引擎版本不兼容（manifest.json）：要求 {range}，当前运行时为 TinyASR v{}",
                ENGINE_VERSION.major
            ),
        ));
    }
    Ok(m)
}
