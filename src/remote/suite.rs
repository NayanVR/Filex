//! What every [`RemoteFs`] must do, run against the fake, a real `sshd` and
//! an FTP server speaking both kinds of listing.

use anyhow::Result;

use super::fake::FakeFs;
use super::fs::{CHUNK, Kind, RemoteError, RemoteFs, join};

fn problem<T: std::fmt::Debug>(result: Result<T>) -> RemoteError {
    let err = result.expect_err("should fail");
    match err.downcast_ref::<RemoteError>() {
        Some(known) => known.clone(),
        None => panic!("not a known error: {err:#}"),
    }
}

fn read(fs: &mut dyn RemoteFs, path: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs.read(path, &mut |chunk| {
        bytes.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(bytes)
}

/// Exercise `fs` inside `base`, an empty folder.
pub fn behaves(fs: &mut dyn RemoteFs, base: &str) {
    let at = |name: &str| join(base, name);
    assert_eq!(fs.list(base).unwrap(), []);
    assert_eq!(fs.stat(base).unwrap().kind, Kind::Dir);
    assert_eq!(fs.stat("/").unwrap().kind, Kind::Dir);

    // Bytes survive, across chunk edges and with line endings of all sorts.
    let big: Vec<u8> = (0..CHUNK * 2 + 77).map(|i| (i % 251) as u8).collect();
    let text = b"unix\nwindows\r\nold mac\r".to_vec();
    for (name, bytes) in [("big.bin", &big), ("text ü.txt", &text), ("empty", &vec![])] {
        fs.write(&at(name), &mut bytes.as_slice(), false).unwrap();
        assert_eq!(&read(fs, &at(name)).unwrap(), bytes, "{name}");
        let stat = fs.stat(&at(name)).unwrap();
        assert_eq!((stat.name.as_str(), stat.kind), (name, Kind::File));
        assert_eq!(stat.size, bytes.len() as u64);
    }

    // New files never replace; an explicit replacement truncates.
    let again = fs.write(&at("big.bin"), &mut &b"x"[..], false);
    assert_eq!(problem(again), RemoteError::Exists);
    assert_eq!(fs.stat(&at("big.bin")).unwrap().size, big.len() as u64);
    fs.write(&at("big.bin"), &mut &b"x"[..], true).unwrap();
    assert_eq!(read(fs, &at("big.bin")).unwrap(), b"x");

    // Folders, listed by exact name and kind.
    fs.make_dir(&at("my dir")).unwrap();
    assert_eq!(problem(fs.make_dir(&at("my dir"))), RemoteError::Exists);
    fs.write(&at("my dir/-rf"), &mut &b"1"[..], false).unwrap();
    let mut names: Vec<_> = fs.list(base).unwrap();
    names.sort_by(|a, b| a.name.cmp(&b.name));
    let names: Vec<_> = names.iter().map(|e| (e.name.as_str(), e.kind)).collect();
    assert_eq!(
        names,
        [
            ("big.bin", Kind::File),
            ("empty", Kind::File),
            ("my dir", Kind::Dir),
            ("text ü.txt", Kind::File),
        ]
    );
    assert_eq!(fs.list(&at("my dir")).unwrap()[0].name, "-rf");

    // Missing things say so.
    assert_eq!(problem(fs.stat(&at("nope"))), RemoteError::NotFound);
    assert_eq!(problem(fs.list(&at("nope"))), RemoteError::NotFound);
    assert_eq!(problem(read(fs, &at("nope"))), RemoteError::NotFound);

    // Renaming moves a whole folder and refuses an occupied name.
    fs.rename(&at("my dir"), &at("moved")).unwrap();
    assert_eq!(read(fs, &at("moved/-rf")).unwrap(), b"1");
    let onto = fs.rename(&at("empty"), &at("big.bin"));
    assert_eq!(problem(onto), RemoteError::Exists);
    assert_eq!(read(fs, &at("big.bin")).unwrap(), b"x");

    // A folder with something in it isn't removed.
    assert!(fs.remove_dir(&at("moved")).is_err());
    fs.remove_file(&at("moved/-rf")).unwrap();
    fs.remove_dir(&at("moved")).unwrap();
    for name in ["big.bin", "text ü.txt", "empty"] {
        fs.remove_file(&at(name)).unwrap();
    }
    assert_eq!(fs.list(base).unwrap(), []);
}

#[test]
fn the_fake_behaves() {
    let mut fake = FakeFs::default();
    fake.make_dir("/base").unwrap();
    behaves(&mut fake, "/base");
    behaves(&mut fake, "/base");
}
