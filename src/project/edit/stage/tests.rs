use super::{Stage, publish};
use crate::project::{
    Index,
    edit::{Change, Edit},
    files,
};
use std::fs;

fn setup() -> (tempfile::TempDir, Index, [Edit; 2]) {
    let tmp = tempfile::tempdir().unwrap();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(tmp.path())
            .status()
            .unwrap()
            .success()
    );
    let edits = ["one", "two"].map(|path| {
        fs::write(tmp.path().join(path), "original").unwrap();
        Edit {
            path: path.to_string(),
            expected_sha256: files::digest("original"),
            changes: vec![Change {
                old: "original".into(),
                new: "ours".into(),
            }],
        }
    });
    let index = Index::load(tmp.path()).unwrap();
    (tmp, index, edits)
}

#[test]
fn later_conflict_restores_first_inode_and_leaves_the_writers_bytes() {
    use std::os::unix::fs::MetadataExt;
    let (tmp, index, edits) = setup();
    let original = tmp.path().join("one");
    let before = fs::metadata(&original).unwrap();
    let ready = edits.each_ref().map(|e| index.prepare(e).unwrap());
    let mut stages = ready.each_ref().map(|c| Stage::create(c).unwrap());
    fs::write(tmp.path().join("two"), "theirs").unwrap();
    let error = publish(&index, &mut stages).unwrap_err();
    assert!(error.to_string().contains("no replacements left applied"));
    drop(stages);
    assert_eq!(fs::read_to_string(&original).unwrap(), "original");
    assert_eq!(fs::metadata(&original).unwrap().ino(), before.ino());
    assert_eq!(
        fs::read_to_string(tmp.path().join("two")).unwrap(),
        "theirs"
    );
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 3);
}

#[test]
fn refuse_rollback_over_an_uncooperative_writer_and_retain_original() {
    let (tmp, index, edits) = setup();
    let ready = index.prepare(&edits[0]).unwrap();
    let mut stage = Stage::create(&ready).unwrap();
    stage.exchange(&index).unwrap();
    let hidden = tmp.path().join(&stage.temp);
    let target = tmp.path().join("one");
    fs::write(&target, "other writer").unwrap();
    assert!(stage.exchange(&index).is_err());
    drop(stage);
    assert_eq!(fs::read_to_string(&target).unwrap(), "other writer");
    assert_eq!(fs::read_to_string(&hidden).unwrap(), "original");
}
