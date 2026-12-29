use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::symlink,
    path::Path,
    process::{Command, Stdio},
};

const PHOTO: &[u8] = include_bytes!("../../test/flower.jpg");

fn index(data: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_biv-index"));
    cmd.env("BIV_INDEX_DIR", data)
        .env("BIV_VAULT_HELPER", data.join("no-fabric"))
        .env("BIV_FABRIC_STATE", data.join("no-state"));
    cmd
}

fn run(data: &Path, args: &[&str]) -> String {
    let out = index(data).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn local_collection_is_opt_in_incremental_and_scoped() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let photos = temp.path().join("photos");
    let other = temp.path().join("other");
    fs::create_dir_all(photos.join("Trip")).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(photos.join("Trip/sunset.jpg"), PHOTO).unwrap();
    fs::write(photos.join(".hidden.jpg"), PHOTO).unwrap();
    fs::write(other.join("sunset.jpg"), PHOTO).unwrap();
    symlink(&other, photos.join("other")).unwrap();
    symlink(other.join("sunset.jpg"), photos.join("link.jpg")).unwrap();
    assert_eq!(run(&data, &["roots"]), "");
    assert_eq!(run(&data, &["serve"]), "end\n");
    assert!(!data.exists());
    let add = |path: &Path| run(&data, &["add", "Travel", path.to_str().unwrap()]);
    assert!(add(&photos).contains("1 processed"));
    assert!(run(&data, &["scan", "1"]).contains("0 processed"));
    assert!(
        !index(&data)
            .args(["add", "Another"])
            .arg(photos.join("Trip"))
            .output()
            .unwrap()
            .status
            .success()
    );
    add(&other);
    assert_eq!(run(&data, &["serve", "Travel"]).lines().count(), 3);
    assert_eq!(run(&data, &["serve", "Different"]), "end\n");
    assert_eq!(run(&data, &["search", "sunset"]).lines().count(), 2);
    assert_eq!(
        run(&data, &["search", "Trip AND sunset"]).lines().count(),
        1
    );
    run(&data, &["forget", "2"]);
    assert!(other.join("sunset.jpg").exists());
    assert_eq!(run(&data, &["search", "sunset"]).lines().count(), 1);
    fs::remove_file(photos.join("Trip/sunset.jpg")).unwrap();
    run(&data, &["scan", "1"]);
    assert_eq!(run(&data, &["search", "sunset"]), "");
}

#[test]
fn disconnected_sources_keep_previews_and_changed_files_require_rescan() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let photos = temp.path().join("photos");
    let detached = temp.path().join("detached");
    fs::create_dir(&photos).unwrap();
    let path = photos.join("summer.jpg");
    fs::write(&path, PHOTO).unwrap();
    run(&data, &["add", "Travel", photos.to_str().unwrap()]);
    fs::rename(&photos, &detached).unwrap();
    assert!(
        !index(&data)
            .args(["scan", "1"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(run(&data, &["roots"]).contains("Previous index retained"));
    let mut child = index(&data)
        .arg("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut entry = String::new();
    output.read_line(&mut entry).unwrap();
    let token = entry.split('\t').nth(1).unwrap();
    let mut end = String::new();
    output.read_line(&mut end).unwrap();
    assert_eq!(end, "end\n");
    let mut ask = |op| {
        writeln!(child.stdin.as_mut().unwrap(), "{op}\t{token}").unwrap();
        let mut header = String::new();
        output.read_line(&mut header).unwrap();
        if header.starts_with("error\t") {
            return None;
        }
        let mut bytes = vec![0; header.trim().parse().unwrap()];
        output.read_exact(&mut bytes).unwrap();
        Some(bytes)
    };
    assert!(ask("thumb").unwrap().starts_with(b"\xff\xd8"));
    assert!(ask("read").is_none());
    fs::rename(&detached, &photos).unwrap();
    assert_eq!(ask("read").unwrap(), PHOTO);
    fs::write(&path, b"replaced").unwrap();
    assert!(ask("read").is_none());
    fs::write(&path, PHOTO).unwrap();
    assert!(run(&data, &["scan", "1"]).contains("1 processed"));
    assert!(ask("thumb").is_none());
    assert!(ask("read").is_none());
    assert!(child.wait().unwrap().success());
}
