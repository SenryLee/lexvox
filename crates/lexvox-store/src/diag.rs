use crate::{LogLevel, StoreError, ensure_private_dir, now_unix_ms, write_atomic};
use std::{
    env,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

const MAX_LOG_BYTES: u64 = 512 * 1024;

/// 本地滚动诊断日志（spec §12.3：默认不记录音频与转写文本，导出前自动脱敏路径中的用户名）。
#[derive(Clone, Debug)]
pub struct DiagnosticLogger {
    path: PathBuf,
    level: LogLevel,
}

impl DiagnosticLogger {
    pub fn new(path: impl Into<PathBuf>, level: LogLevel) -> Self {
        Self {
            path: path.into(),
            level,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn level(&self) -> LogLevel {
        self.level
    }

    pub fn set_level(&mut self, level: LogLevel) {
        self.level = level;
    }

    /// 写入一条按当前日志级别过滤的诊断日志（绝不写入录音或转写内容）。
    pub fn log(&self, level: LogLevel, component: &str, message: &str) {
        if level > self.level {
            return;
        }
        if let Some(parent) = self.path.parent() {
            let _ = ensure_private_dir(parent);
        }
        if let Ok(meta) = fs::metadata(&self.path)
            && meta.len() > MAX_LOG_BYTES
        {
            let rotated = self.path.with_extension("log.1");
            let _ = fs::rename(&self.path, rotated);
        }
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let line = format!(
                "[{}][{}][{}] {}\n",
                now_unix_ms(),
                level.label(),
                component,
                redact_user_paths(message)
            );
            let _ = file.write_all(line.as_bytes());
        }
    }

    /// 导出脱敏诊断报告至指定路径（含环境版本摘要 + 已脱敏的本地诊断日志，不含转写内容与音频）。
    pub fn export_redacted(&self, dest: &Path, header: &str) -> Result<usize, StoreError> {
        let mut out = String::new();
        out.push_str("# LexVox 诊断日志导出（已自动脱敏路径用户名；不含录音与转写内容）\n");
        out.push_str(&redact_user_paths(header));
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("\n--- 运行日志 ---\n");
        let mut lines_written = 0usize;
        if self.path.is_file() {
            let raw = fs::read_to_string(&self.path).map_err(|source| StoreError::Io {
                path: self.path.clone(),
                source,
            })?;
            for line in raw.lines() {
                out.push_str(&redact_user_paths(line));
                out.push('\n');
                lines_written += 1;
            }
        } else {
            out.push_str("（当前暂无额外运行日志）\n");
        }
        write_atomic(dest, &out)?;
        Ok(lines_written)
    }
}

/// 剥离路径中的当前系统用户名与主目录前缀，防止导出诊断日志泄露本机用户名（spec §12.3）。
pub fn redact_user_paths(input: &str) -> String {
    let mut out = input.to_owned();
    if let Some(home) = env::home_dir() {
        let home_str = home.to_string_lossy();
        if !home_str.is_empty() && home_str.len() > 2 {
            out = out.replace(home_str.as_ref(), "<HOME>");
        }
    }
    for var in ["USER", "USERNAME"] {
        if let Ok(name) = env::var(var)
            && name.len() >= 2
        {
            out = out.replace(&format!("/Users/{name}"), "/Users/<USER>");
            out = out.replace(&format!("\\Users\\{name}"), "\\Users\\<USER>");
            out = out.replace(&format!("/home/{name}"), "/home/<USER>");
        }
    }
    out
}
