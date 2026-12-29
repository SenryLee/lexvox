use crate::{
    Package, Reason,
    manifest::{Location, Snapshot, loose_names},
};
use std::{
    collections::HashMap,
    env, fs, io,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct ModelDirs {
    pub builtin: PathBuf,
    pub user: PathBuf,
}

impl ModelDirs {
    pub fn platform() -> io::Result<Self> {
        let exe = env::current_exe()?;
        let bin = exe
            .parent()
            .ok_or_else(|| io::Error::other("无法定位程序目录"))?;
        #[cfg(target_os = "macos")]
        {
            let contents = bin
                .parent()
                .ok_or_else(|| io::Error::other("无法定位应用资源"))?;
            Ok(Self {
                builtin: contents.join("Resources/models/builtin"),
                user: env::home_dir()
                    .ok_or_else(|| io::Error::other("无法定位用户目录"))?
                    .join("Library/Application Support/LexVox/models"),
            })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                builtin: bin.join("models/builtin"),
                user: PathBuf::from(
                    env::var_os("LOCALAPPDATA")
                        .filter(|p| !p.is_empty())
                        .ok_or_else(|| io::Error::other("无法定位 LOCALAPPDATA"))?,
                )
                .join("LexVox/models"),
            })
        }
    }

    pub fn ensure_user(&self) -> io::Result<()> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&self.user)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum Status {
    Waiting,
    Ready(Package),
    Rejected(Reason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: PathBuf,
    pub builtin: bool,
    pub status: Status,
}

/// 用户包优先，拒绝或等待中的包不遮挡内置回退项。
pub fn preferred<'a>(rows: &'a [Row], id: &str) -> Option<&'a Package> {
    rows.iter()
        .filter_map(|row| match &row.status {
            Status::Ready(pkg) if pkg.id == id => Some((row.builtin, pkg)),
            _ => None,
        })
        .min_by_key(|(builtin, _)| *builtin)
        .map(|(_, pkg)| pkg)
}

struct Observation {
    snapshot: Snapshot,
    since: Instant,
    status: Status,
}

pub struct Scanner {
    dirs: ModelDirs,
    observed: HashMap<PathBuf, Observation>,
}

impl Scanner {
    pub fn new(dirs: ModelDirs) -> Self {
        Self {
            dirs,
            observed: HashMap::new(),
        }
    }

    /// 手动兜底立即全量重验，不沿用轮询缓存。
    pub fn rescan(&mut self) -> Vec<Row> {
        self.scan(Instant::now(), true)
    }

    /// 由调用方提供单调时钟。轮询期间每个包独立计时，文件移除即忘记。
    pub fn poll(&mut self, now: Instant) -> Vec<Row> {
        self.scan(now, false)
    }

    fn scan(&mut self, now: Instant, force: bool) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut next = HashMap::new();
        let mut visit = |location: Location, builtin: bool| {
            let path = location.path().to_owned();
            let status = match location.snapshot() {
                Err(reason) => Status::Rejected(reason),
                Ok(snapshot) => {
                    let mut state = self
                        .observed
                        .remove(&path)
                        .filter(|old| old.snapshot == snapshot)
                        .unwrap_or(Observation {
                            snapshot,
                            since: now,
                            status: Status::Waiting,
                        });
                    if force
                        || (state.status == Status::Waiting
                            && (builtin
                                || now.saturating_duration_since(state.since)
                                    >= Duration::from_secs(1)))
                    {
                        state.status = match location.validate() {
                            Ok(pkg) => Status::Ready(pkg),
                            Err(reason) => Status::Rejected(reason),
                        };
                    }
                    let status = state.status.clone();
                    next.insert(path.clone(), state);
                    status
                }
            };
            rows.push(Row {
                path,
                builtin,
                status,
            });
        };

        let builtin = &self.dirs.builtin;
        if builtin.try_exists().unwrap_or(true) {
            visit(Location::Directory(builtin.clone()), true);
        }
        let templates = loose_names(builtin);
        let user = &self.dirs.user;
        let mut read_error = false;
        match fs::read_dir(user) {
            Ok(entries) => {
                for entry in entries {
                    let Ok(entry) = entry else {
                        read_error = true;
                        continue;
                    };
                    let path = entry.path();
                    if entry
                        .file_type()
                        .is_ok_and(|t| t.is_dir() || t.is_symlink())
                    {
                        visit(Location::Directory(path), false);
                    } else if templates
                        .iter()
                        .any(|name| entry.file_name() == name.as_str())
                    {
                        visit(
                            Location::Loose {
                                file: path,
                                builtin: builtin.clone(),
                            },
                            false,
                        );
                    }
                }
            }
            Err(_) => read_error = true,
        }
        if read_error {
            rows.push(Row {
                path: user.clone(),
                builtin: false,
                status: Status::Rejected(Reason::MissingFile),
            });
        }
        self.observed = next;
        rows.sort_by(|a, b| (a.builtin, &a.path).cmp(&(b.builtin, &b.path)));
        rows
    }
}
