//! L1：仅校验数据包。真实引擎由后续 lexvox-asr 接入。
mod manifest;
mod scan;
mod switch;

pub use manifest::Package;
pub use scan::{ModelDirs, Row, Scanner, Status, preferred};
pub use switch::{Active, ModelSlot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    ManifestInvalid,
    MissingFile,
    ChecksumMismatch,
    IncompatVersion,
    UnknownEngine,
    TooLarge,
    UnsafeFile,
    LoadFailed,
    SmokeFailed,
}

impl Reason {
    pub fn description(self) -> (&'static str, &'static str) {
        match self {
            Self::ManifestInvalid => (
                "E_MODEL_MANIFEST_INVALID",
                "清单缺失或格式有误，请检查字段和相对路径。",
            ),
            Self::MissingFile => (
                "E_MODEL_MISSING_FILE",
                "无法读取必需的文件，请检查模型包是否完整。",
            ),
            Self::ChecksumMismatch => (
                "E_MODEL_CHECKSUM_MISMATCH",
                "模型文件不完整或已损坏，请重新放入完整文件。",
            ),
            Self::IncompatVersion => (
                "E_MODEL_INCOMPAT_VERSION",
                "当前引擎版本与模型不兼容，请更换模型包。",
            ),
            Self::UnknownEngine => (
                "E_MODEL_UNKNOWN_ENGINE",
                "可放入文件夹，当前引擎尚未适配此模型，无法启用。",
            ),
            Self::TooLarge => ("E_MODEL_TOO_LARGE", "模型超过 512 MB，请换用较小的模型包。"),
            Self::UnsafeFile => (
                "E_MODEL_UNSAFE_FILE",
                "包内含不安全文件，请移除可执行文件、链接或不支持的文件。",
            ),
            Self::LoadFailed => ("E_MODEL_LOAD_FAILED", "加载失败，已保留原活动模型。"),
            Self::SmokeFailed => ("E_MODEL_SMOKE_FAILED", "模型试运行失败，已保留原活动模型。"),
        }
    }
}
