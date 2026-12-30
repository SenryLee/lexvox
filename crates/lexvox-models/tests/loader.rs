use lexvox_models::{ModelDirs, ModelSlot, Reason::*, Scanner, Status, preferred};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const DATA: &[u8] = b"fixture";
const WEIGHT: &str = "zh.tzf.gz";
const ID: &str = "tinyasr-zh";

fn fixture() -> (TempDir, ModelDirs, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = ModelDirs {
        builtin: tmp.path().join("builtin"),
        user: tmp.path().join("models"),
    };
    dirs.ensure_user().unwrap();
    let user = dirs.user.join("replacement");
    write_package(&user);
    (tmp, dirs, user)
}

fn write_package(dir: &Path) -> Value {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join(WEIGHT), DATA).unwrap();
    let m = json!({
        "id": ID, "display_name": "普通话夹具", "engine": "tinyasr",
        "engine_version_range": ">=10.0 <11.0", "languages": ["zh-Hans"], "default_lang": "zh-Hans",
        "files": [{"path": WEIGHT, "sha256": format!("{:x}", Sha256::digest(DATA)), "size_bytes": DATA.len()}],
        "license": {"name": "测试", "author": "测试", "source_url": "https://example.invalid"},
        "source": {"url": "https://example.invalid", "revision": "fixture"}
    });
    save(dir, &m);
    m
}

fn save(dir: &Path, m: &Value) {
    fs::write(dir.join("manifest.json"), m.to_string()).unwrap();
}

#[test]
fn valid_user_wins_without_hiding_builtin() {
    let (_tmp, dirs, user) = fixture();
    write_package(&dirs.builtin);
    let mut scanner = Scanner::new(dirs.clone());
    let rows = scanner.rescan();
    assert_eq!(rows.len(), 2);
    assert_eq!(preferred(&rows, ID).unwrap().files, [user.join(WEIGHT)]);
    assert!(
        rows.iter()
            .any(|r| r.builtin && matches!(r.status, Status::Ready(_)))
    );
    fs::write(user.join(WEIGHT), b"broken!").unwrap();
    let rows = scanner.rescan();
    assert_eq!(rows[0].status, Status::Rejected(ChecksumMismatch));
    assert_eq!(
        preferred(&rows, ID).unwrap().files,
        [dirs.builtin.join(WEIGHT)]
    );
}

#[test]
fn loose_package_uses_builtin_template_and_shared_file() {
    let (_tmp, dirs, user) = fixture();
    fs::remove_dir_all(user).unwrap();
    let mut m = write_package(&dirs.builtin);
    let mut shared = m["files"][0].clone();
    shared["path"] = json!("silero_vad.onnx.gz");
    m["files"].as_array_mut().unwrap().push(shared);
    save(&dirs.builtin, &m);
    let vad = dirs.builtin.join("silero_vad.onnx.gz");
    fs::write(&vad, DATA).unwrap();
    fs::write(dirs.user.join("notes.txt"), b"ignored").unwrap();
    let file = dirs.user.join(WEIGHT);
    fs::write(&file, DATA).unwrap();
    let rows = Scanner::new(dirs).rescan();
    assert_eq!(rows.len(), 2);
    assert_eq!(preferred(&rows, ID).unwrap().files, [file, vad]);
}

#[test]
fn invalid_manifest_and_missing_fields() {
    let (_tmp, dirs, user) = fixture();
    let m = write_package(&user);
    let mut scanner = Scanner::new(dirs);
    for field in m.as_object().unwrap().keys() {
        let mut invalid = m.clone();
        invalid.as_object_mut().unwrap().remove(field);
        save(&user, &invalid);
        assert_eq!(
            scanner.rescan()[0].status,
            Status::Rejected(ManifestInvalid),
            "{field}"
        );
    }
    for (field, value) in [
        ("id", json!("bad.id")),
        ("languages", json!(["en"])),
        ("display_name", json!(" ")),
        ("license", json!({})),
        ("source", json!({})),
        ("engine_version_range", json!("???")),
        ("files", json!([])),
        ("default_lang", json!(10)),
    ] {
        let mut invalid = m.clone();
        invalid[field] = value;
        save(&user, &invalid);
        assert_eq!(
            scanner.rescan()[0].status,
            Status::Rejected(ManifestInvalid),
            "{field}"
        );
    }
    fs::write(user.join("manifest.json"), b"{").unwrap();
    assert_eq!(
        scanner.rescan()[0].status,
        Status::Rejected(ManifestInvalid)
    );
}

#[test]
fn missing_file_and_wrong_checksum() {
    let (_tmp, dirs, user) = fixture();
    let mut scanner = Scanner::new(dirs);
    fs::remove_file(user.join(WEIGHT)).unwrap();
    assert_eq!(scanner.rescan()[0].status, Status::Rejected(MissingFile));
    for bytes in [b"fixture!" as &[u8], b"fix", b"broken!"] {
        fs::write(user.join(WEIGHT), bytes).unwrap();
        assert_eq!(
            scanner.rescan()[0].status,
            Status::Rejected(ChecksumMismatch)
        );
    }
}

#[test]
fn unknown_engine_and_incompatible_version() {
    let (_tmp, dirs, user) = fixture();
    let mut scanner = Scanner::new(dirs);
    let mut m = write_package(&user);
    m["engine"] = json!("other");
    save(&user, &m);
    assert_eq!(scanner.rescan()[0].status, Status::Rejected(UnknownEngine));
    m["engine"] = json!("tinyasr");
    m["engine_version_range"] = json!(">=11.0, <12.0");
    save(&user, &m);
    assert_eq!(
        scanner.rescan()[0].status,
        Status::Rejected(IncompatVersion)
    );
}

#[test]
fn limit_checks_declarations_and_actual_aggregate_before_hashing() {
    let (_tmp, dirs, user) = fixture();
    let mut scanner = Scanner::new(dirs);
    let mut m = write_package(&user);
    m["files"][0]["size_bytes"] = json!(u64::MAX);
    save(&user, &m);
    assert_eq!(scanner.rescan()[0].status, Status::Rejected(TooLarge));
    write_package(&user);
    // 稀疏文件，不写入真实权重。
    File::create(user.join("other.bin.gz"))
        .unwrap()
        .set_len(512_000_000)
        .unwrap();
    assert_eq!(scanner.rescan()[0].status, Status::Rejected(TooLarge));
}

#[test]
fn rejects_path_escape_and_unlisted_executables() {
    let (_tmp, dirs, user) = fixture();
    let mut scanner = Scanner::new(dirs);
    let mut m = write_package(&user);
    for path in [
        "../outside.txt",
        "/abs.txt",
        "dir/../x.txt",
        "C:/a.txt",
        r"..\x.txt",
        "x.txt:stream.txt",
    ] {
        m["files"][0]["path"] = json!(path);
        save(&user, &m);
        assert_eq!(
            scanner.rescan()[0].status,
            Status::Rejected(ManifestInvalid),
            "{path}"
        );
    }
    write_package(&user);
    let nested = user.join("nested");
    fs::create_dir(&nested).unwrap();
    for ext in ["exe", "DLL", "dylib", "so", "sh", "py", "bat"] {
        let path = nested.join(format!("file.{ext}"));
        fs::write(&path, b"").unwrap();
        assert_eq!(scanner.rescan()[0].status, Status::Rejected(UnsafeFile));
        fs::remove_file(path).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_and_executable_data() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (tmp, dirs, user) = fixture();
    let mut scanner = Scanner::new(dirs);
    let file = user.join(WEIGHT);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(scanner.rescan()[0].status, Status::Rejected(UnsafeFile));
    fs::remove_file(&file).unwrap();
    let external = tmp.path().join("external");
    fs::write(&external, DATA).unwrap();
    symlink(external, file).unwrap();
    assert_eq!(scanner.rescan()[0].status, Status::Rejected(UnsafeFile));
}

#[test]
fn slow_copy_requires_a_full_stable_second_and_valid_hash() {
    let (_tmp, dirs, user) = fixture();
    let mut scanner = Scanner::new(dirs);
    let start = Instant::now();
    let mut poll = |ms| {
        scanner.poll(start + Duration::from_millis(ms))[0]
            .status
            .clone()
    };
    let file = user.join(WEIGHT);
    for (ms, len) in [(0, 1), (800, 2), (1600, 3), (2400, 4)] {
        fs::write(&file, &DATA[..len]).unwrap();
        assert_eq!(poll(ms), Status::Waiting);
        assert_eq!(poll(ms + 799), Status::Waiting);
    }
    assert_eq!(poll(3400), Status::Rejected(ChecksumMismatch));
    fs::write(&file, b"broken!").unwrap();
    assert_eq!(poll(3500), Status::Waiting);
    fs::write(&file, DATA).unwrap();
    // 长度不变，仅修改时间发生变化也必须重新计时。
    File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(10))
        .unwrap();
    assert_eq!(poll(4200), Status::Waiting);
    assert_eq!(poll(5199), Status::Waiting);
    assert!(matches!(poll(5200), Status::Ready(_)));
}

#[test]
fn slow_sparse_37mb_copy_is_never_ready_before_completion() {
    use std::io::{self, Read};
    const SIZE: u64 = 37_000_000;
    let (_tmp, dirs, user) = fixture();
    let mut scanner = Scanner::new(dirs);
    let mut m = write_package(&user);
    let mut hash = Sha256::new();
    io::copy(&mut io::repeat(0).take(SIZE), &mut hash).unwrap();
    m["files"][0]["size_bytes"] = json!(SIZE);
    m["files"][0]["sha256"] = json!(format!("{:x}", hash.finalize()));
    save(&user, &m);
    let file = File::create(user.join(WEIGHT)).unwrap();
    let start = Instant::now();
    for (second, length) in [(0, 1), (2, 12_000_000), (4, 24_000_000), (6, SIZE)] {
        file.set_len(length).unwrap();
        assert_eq!(
            scanner.poll(start + Duration::from_secs(second))[0].status,
            Status::Waiting
        );
    }
    assert!(matches!(
        scanner.poll(start + Duration::from_secs(7))[0].status,
        Status::Ready(_)
    ));
}

#[test]
fn failed_recheck_load_or_smoke_keeps_the_same_active_handle() {
    let (_tmp, dirs, user) = fixture();
    write_package(&dirs.builtin);
    let slot = ModelSlot::new();
    let mut scanner = Scanner::new(dirs);
    let rows = scanner.rescan();
    let Status::Ready(builtin) = &rows[1].status else {
        panic!()
    };
    slot.switch(
        builtin,
        |_| Some("old"),
        |_, lang, data| lang == "zh-Hans" && data == [0.0; 16_000],
    )
    .unwrap()
    .join()
    .unwrap()
    .unwrap();
    let old = slot.current().unwrap();
    let new = preferred(&rows, ID).unwrap();
    for (load, smoke, reason) in [(None, true, LoadFailed), (Some("new"), false, SmokeFailed)] {
        let result = slot
            .switch(new, move |_| load, move |_, _, _| smoke)
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(result, Err(reason));
        assert!(Arc::ptr_eq(&slot.current().unwrap(), &old));
    }
    fs::write(user.join(WEIGHT), b"broken!").unwrap();
    assert_eq!(
        scanner.rescan()[0].status,
        Status::Rejected(ChecksumMismatch)
    );
    assert_eq!(
        slot.switch(new, |_| panic!(), |_, _, _| panic!())
            .unwrap()
            .join()
            .unwrap(),
        Err(ChecksumMismatch)
    );
    assert!(Arc::ptr_eq(&slot.current().unwrap(), &old));
    write_package(&user);
    slot.switch(new, |_| Some("new"), |_, _, _| true)
        .unwrap()
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(slot.current().unwrap().model, "new");
    assert_eq!(old.model, "old");
    assert_eq!(Arc::strong_count(&old), 1);
}

#[test]
fn all_nine_reasons_have_unique_codes_and_user_messages() {
    let codes = [
        ManifestInvalid,
        MissingFile,
        ChecksumMismatch,
        IncompatVersion,
        UnknownEngine,
        TooLarge,
        UnsafeFile,
        LoadFailed,
        SmokeFailed,
    ]
    .map(|reason| {
        let (code, msg) = reason.description();
        assert!(code.starts_with("E_MODEL_") && !msg.is_empty());
        code
    });
    assert_eq!(
        codes
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        9
    );
}

#[test]
fn builtin_only_loads_when_user_dir_is_empty_and_survives_rescan() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = ModelDirs {
        builtin: tmp.path().join("builtin"),
        user: tmp.path().join("models"),
    };
    dirs.ensure_user().unwrap();
    write_package(&dirs.builtin);
    fs::write(
        dirs.builtin.join("SHA256SUMS"),
        format!("{:x}  {WEIGHT}\n", Sha256::digest(DATA)),
    )
    .unwrap();

    let mut scanner = Scanner::new(dirs.clone());
    let rows = scanner.rescan();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].builtin);
    let Status::Ready(pkg) = &rows[0].status else {
        panic!("空用户目录下内置模型应直接就绪");
    };
    assert_eq!(pkg.id, ID);
    assert_eq!(preferred(&rows, ID).unwrap().files, [dirs.builtin.join(WEIGHT)]);

    let rescanned = scanner.rescan();
    assert_eq!(rescanned, rows);
}

#[test]
fn tampered_builtin_file_is_rejected_with_checksum_mismatch() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = ModelDirs {
        builtin: tmp.path().join("builtin"),
        user: tmp.path().join("models"),
    };
    dirs.ensure_user().unwrap();
    write_package(&dirs.builtin);

    let mut tampered = DATA.to_vec();
    tampered[0] ^= 0x01;
    fs::write(dirs.builtin.join(WEIGHT), &tampered).unwrap();

    let rows = Scanner::new(dirs).rescan();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].builtin);
    assert_eq!(rows[0].status, Status::Rejected(ChecksumMismatch));
    assert!(
        rows[0]
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains(WEIGHT),
        "校验失败详情必须包含具体文件名：{:?}",
        rows[0].detail
    );
    assert!(preferred(&rows, ID).is_none());
}

#[test]
fn switch_detailed_reports_exact_load_and_smoke_error_details() {
    let (_tmp, dirs, _user) = fixture();
    let slot = ModelSlot::new();
    let rows = Scanner::new(dirs).rescan();
    let Status::Ready(pkg) = &rows[0].status else {
        panic!();
    };
    let err = slot
        .switch_detailed(
            pkg,
            |_| Err("解压模型文件 zh.tzf.gz 失败：unexpected EOF".to_owned()),
            |_: &(), _, _| Ok(()),
        )
        .unwrap()
        .join()
        .unwrap()
        .unwrap_err();
    assert_eq!(err.0, LoadFailed);
    assert!(err.1.contains("zh.tzf.gz"));

    let smoke_err = slot
        .switch_detailed(
            pkg,
            |_| Ok(()),
            |_, lang, _| Err(format!("语种 {lang} 会话创建失败")),
        )
        .unwrap()
        .join()
        .unwrap()
        .unwrap_err();
    assert_eq!(smoke_err.0, SmokeFailed);
    assert!(smoke_err.1.contains("zh-Hans"));
}
