use super::{Location, Storage};

#[test]
fn locations_reject_traversal_and_hidden_names() {
    assert!(Location::public("900123456", "FES-SETP1.pdf").is_some());
    assert!(Location::public("..", "x").is_none());
    assert!(Location::public("900123456", "../secret").is_none());
    assert!(Location::public("900123456", ".env").is_none());
    assert!(Location::public("900123456", "a\\b").is_none());
    assert!(Location::public("900123456", "").is_none());
    assert!(Location::certificate(&"a".repeat(256)).is_none());
    assert_eq!(
        Location::signed(7, "fv.xml").expect("safe").file_name(),
        "fv.xml"
    );
    assert!(Location::packaged(7, "z.zip").is_some());
    assert!(Location::root_file("FES-1.xml").is_some());
}

#[tokio::test]
async fn files_round_trip_and_missing_files_read_as_none() {
    let binary = std::env::current_exe().expect("test binary path");
    let root = binary
        .parent()
        .expect("deps directory")
        .join(format!("storage-unit-test-{}", std::process::id()));
    let storage = Storage::open(&root).await.expect("storage opens");
    let location = Location::public("900123456", "note.txt").expect("safe");
    storage.write(&location, b"hello").await.expect("written");
    assert_eq!(
        storage.read(&location).await.expect("read"),
        Some(b"hello".to_vec())
    );
    std::fs::remove_file(root.join("public").join("900123456").join("note.txt")).expect("removed");
    assert_eq!(storage.read(&location).await.expect("read"), None);
    assert_eq!(
        storage
            .read(&Location::root_file("public").expect("safe"))
            .await
            .expect("directory reads as none"),
        None
    );
    assert_eq!(
        storage
            .read_optional(Location::public("900123456", ".."))
            .await
            .expect("unsafe names read as none"),
        None
    );
    let blocked = Location::public("note.txt", "child").expect("safe");
    storage
        .write(&Location::public("900123456", "x").expect("safe"), b"x")
        .await
        .expect("written");
    std::fs::write(root.join("public").join("note.txt"), b"file").expect("file");
    assert!(storage.write(&blocked, b"x").await.is_err());
    assert_eq!(
        storage
            .read(&blocked)
            .await
            .expect("not a directory reads as none"),
        None
    );
    let locked = Location::public("900123456", "locked.txt").expect("safe");
    storage.write(&locked, b"secret").await.expect("written");
    let path = root.join("public").join("900123456").join("locked.txt");
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o000))
        .expect("permissions");
    assert!(storage.read(&locked).await.is_err());
    let folder = Location::public_folder("900123456").expect("folder");
    std::fs::create_dir(root.join("public").join("900123456").join("nested"))
        .expect("nested folder");
    assert_eq!(storage.files(&folder, 1).await.expect("listed").len(), 1);
    assert_eq!(
        storage.files(&folder, 10).await.expect("listed"),
        ["locked.txt", "x"]
    );
    assert_eq!(
        storage
            .files(&Location::logs(), 10)
            .await
            .expect("missing folder"),
        Vec::<String>::new()
    );
    assert!(Location::public_folder("..").is_none());
    let file = Location::public("900123456", "x").expect("file");
    assert!(storage.files(&file, 10).await.is_err());
    assert_eq!(storage.size(&file).await.expect("size"), 1);
    storage.remove(&file).await.expect("removed");
    assert!(storage.size(&file).await.is_err());
    assert!(Location::log("laravel.log").is_some());
    std::fs::remove_dir_all(&root).expect("cleanup");
}
