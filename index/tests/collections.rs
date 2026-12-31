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
fn first_setup_remembers_storage_and_folder_scope() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("profile");
    let photos = temp.path().join("photos");
    let storage = temp.path().join("custom storage");
    fs::create_dir_all(photos.join("Trip")).unwrap();
    fs::create_dir(&storage).unwrap();
    fs::write(photos.join("top.jpg"), PHOTO).unwrap();
    fs::write(photos.join("Trip/nested.jpg"), PHOTO).unwrap();
    let helper = || {
        let mut cmd = index(&base);
        cmd.env_remove("BIV_INDEX_DIR").env("XDG_DATA_HOME", &base);
        cmd
    };
    let run = |args: &[&str]| {
        let output = helper().args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(run(&["setup"]).starts_with("1\t"));
    assert_eq!(run(&["roots"]), "");
    assert!(!base.exists());
    let invalid = helper()
        .args(["add", "Photos", "/", "--store-in"])
        .arg(&storage)
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(!storage.join("biv/collections.sqlite").exists());
    assert!(run(&["setup"]).starts_with("1\t"));
    run(&[
        "add",
        "Photos",
        photos.to_str().unwrap(),
        "--folder-only",
        "--store-in",
        storage.to_str().unwrap(),
    ]);
    let path = storage.join("biv/collections.sqlite");
    assert!(path.is_file());
    assert_eq!(run(&["path"]).trim(), path.to_str().unwrap());
    assert!(run(&["setup"]).starts_with("0\t"));
    assert!(run(&["roots"]).contains("This folder only"));
    run(&["scan", "1"]);
    let listing = run(&["serve"]);
    assert!(listing.contains("top.jpg"));
    assert!(!listing.contains("nested.jpg"));
    run(&["add", "Photos", photos.join("Trip").to_str().unwrap()]);
    assert!(run(&["serve"]).contains("nested.jpg"));
    assert!(!base.join("biv/collections.sqlite").exists());
    fs::rename(&storage, temp.path().join("offline")).unwrap();
    assert!(
        !helper()
            .arg("add")
            .arg("Photos")
            .arg(&photos)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!storage.exists());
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
    assert_eq!(run(&data, &["names"]), "");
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
    assert_eq!(run(&data, &["names"]), "Travel\n");
    assert_eq!(run(&data, &["serve", "Travel"]).lines().count(), 3);
    assert_eq!(run(&data, &["serve", "Different"]), "end\n");
    assert_eq!(run(&data, &["search", "sunset"]).lines().count(), 2);
    assert_eq!(
        run(&data, &["search", "Trip AND sunset"]).lines().count(),
        1
    );
    run(&data, &["forget", "2"]);
    assert_eq!(run(&data, &["names"]), "Travel\n");
    assert!(other.join("sunset.jpg").exists());
    assert_eq!(run(&data, &["search", "sunset"]).lines().count(), 1);
    fs::remove_file(photos.join("Trip/sunset.jpg")).unwrap();
    run(&data, &["scan", "1"]);
    assert_eq!(run(&data, &["search", "sunset"]), "");
    assert_eq!(run(&data, &["names"]), "Travel\n");
    run(&data, &["forget", "1"]);
    assert_eq!(run(&data, &["names"]), "");
}

#[test]
fn stopped_scans_resume_pending_work_and_completed_scans_offer_rescan() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let photos = temp.path().join("photos");
    fs::create_dir(&photos).unwrap();
    for name in ["a.jpg", "b.jpg"] {
        fs::write(photos.join(name), PHOTO).unwrap();
    }
    run(&data, &["add", "Gallery", photos.to_str().unwrap()]);
    let status = || run(&data, &["roots", "--status"]);
    assert!(status().ends_with("\trescan\n"));

    // Model a stop after one of two jobs, without racing the thumbnail worker.
    let path = data.join("collections.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "UPDATE roots SET report='Scan in progress or interrupted · Rescan to resume';
         INSERT INTO pending SELECT field,object,revision,0 FROM records LIMIT 1;
         DELETE FROM artifacts WHERE object IN (SELECT object FROM pending);
         DELETE FROM records WHERE object IN (SELECT object FROM pending);",
    )
    .unwrap();
    assert!(status().contains("Scan stopped · 1 pending\tresume"));
    db.execute("UPDATE roots SET report=''", []).unwrap();
    drop(db);
    let writer = fs::File::open(path).unwrap();
    writer.try_lock().unwrap();
    assert!(status().ends_with("\tbusy\n"));
    drop(writer);
    assert!(status().contains("Scan stopped · 1 pending\tresume"));
    assert!(run(&data, &["scan", "1"]).contains("1 processed"));
    assert!(status().ends_with("\trescan\n"));
    assert!(run(&data, &["scan", "1"]).contains("0 processed"));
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
