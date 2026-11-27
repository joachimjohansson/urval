use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};
use urval_core::{db, query};

#[test]
fn groups_use_destination_folder_and_keep_flat_import_pairs() {
    let temp = std::env::temp_dir().join(format!(
        "urval-nested-groups-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    ));
    fs::create_dir_all(&temp).unwrap();
    let mut conn = db::open(&temp).unwrap();
    conn.execute_batch(
        "INSERT INTO source (id, volume, root, path) VALUES
             (1, 'a', '/', '/card-a'), (2, 'b', '/', '/card-b');
         INSERT INTO camera (id, make, model, serial) VALUES (1, 'Canon', 'R5', '');
         INSERT INTO file (id, source_id, rel_path, name, size, mtime_ns, state, camera_id, capture_ns, capture_estimated, dest_rel) VALUES
             (1, 1, 'DCIM/100/IMG_0001.JPG', 'IMG_0001.JPG', 1, 0, 'committed', 1, 1000000000, 0, 'IMG_0001.JPG'),
             (2, 2, 'IMG_0001.CR3', 'IMG_0001.CR3', 1, 0, 'committed', 1, 1000000000, 0, 'IMG_0001.CR3'),
             (3, 1, 'A/IMG_0002.JPG', 'IMG_0002.JPG', 1, 0, 'committed', 1, 2000000000, 0, 'A/IMG_0002.JPG'),
             (4, 1, 'B/IMG_0002.JPG', 'IMG_0002.JPG', 1, 0, 'committed', 1, 2000000000, 0, 'B/IMG_0002.JPG');"
    ).unwrap();

    let units = query::units(&conn).unwrap();
    assert_eq!(units[&1], units[&2], "flat imports from separate cards still pair RAW+JPEG");
    assert_ne!(units[&3], units[&4], "same-stem photos in nested folders stay independent");
    drop(conn);
    fs::remove_dir_all(temp).unwrap();
}
