//! The folder that trv-cdn makes, from a game folder and from a stand-in for Glyph's server.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

use libretrv_cdn::glyph::Glyph;
use libretrv_cdn::store::Source;
use libretrv_cdn::{Entry, Store};

fn game(root: &Path, build: &str, files: &[(&str, &str)]) {
    let mut list = format!("version {build}\r\n");
    for (path, text) in files {
        let at = root.join(path);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(&at, text).unwrap();
        let (path, size) = (path.replace('/', "\\"), text.len());
        list.push_str(&format!("{path}:{}:{size}\r\n", mark(text)));
    }
    list.push_str("f\n");
    fs::write(root.join("manifest.txt"), list).unwrap();
}

/// A hash of Glyph's kind: not the file's own.
fn mark(text: &str) -> String {
    let sum = text
        .bytes()
        .fold(7u64, |sum, b| sum * 31 % 1_000_003 + u64::from(b));
    format!("{sum:040x}")
}

fn entry<'a>(files: &'a [Entry], path: &str) -> &'a Entry {
    files.iter().find(|file| file.path == path).unwrap()
}

#[test]
fn builds_share_their_files() {
    let folder = tempfile::tempdir().unwrap();
    let (old, new) = (folder.path().join("old"), folder.path().join("new"));
    let mine = folder.path().join("originals");
    let same = [("a.exe", "one"), ("ui/b.txt", "both"), ("ui/c.txt", "both")];
    game(
        &old,
        "B-1",
        &[same[0], same[1], same[2], ("Trove.cfg", "x")],
    );
    game(&new, "B-2", &[("a.exe", "two"), same[1], same[2]]);
    fs::write(old.join("a.exe"), "one, changed").unwrap();
    fs::write(old.join("mod.txt"), "a player's own").unwrap();
    fs::write(old.join("Trove.cfg"), "xyz").unwrap();
    fs::create_dir_all(&mine).unwrap();
    fs::write(mine.join("a.exe"), "one").unwrap();

    let store = Store::open(&folder.path().join("store")).unwrap();
    let added = store.add(&old, Some(&mine)).unwrap();
    assert_eq!((added.files, added.new_files, added.new_bytes), (4, 3, 10));
    assert_eq!(added.odd, ["Trove.cfg"]);
    let files = store.build("B-1").unwrap().files;
    assert_eq!(files.len(), 4, "the player's own file stays out");
    assert!(entry(&files, "Trove.cfg").changes && !entry(&files, "a.exe").changes);
    assert_eq!(entry(&files, "a.exe").size, 3);
    assert_eq!(
        entry(&files, "ui/b.txt").sha256,
        entry(&files, "ui/c.txt").sha256
    );

    let added = store.add(&new, None).unwrap();
    assert_eq!((added.files, added.new_files), (3, 1));
    assert_eq!(store.builds().unwrap(), ["B-1", "B-2"]);
    assert!(store.check(None).unwrap().is_empty());
    assert_eq!(store.remove("B-1").unwrap(), 2, "a.exe and Trove.cfg");
    assert!(store.check(None).unwrap().is_empty());

    let files = store.build("B-2").unwrap().files;
    let sha256 = &entry(&files, "a.exe").sha256;
    let objects = folder.path().join("store/objects");
    fs::write(objects.join(&sha256[..2]).join(sha256), "tw0").unwrap();
    assert_eq!(store.check(Some("B-2")).unwrap(), ["a.exe"]);
    let game = |folder: &Path| store.repair(None, &Source::Game(folder)).unwrap();
    assert_eq!(game(&folder.path().join("none")), ["a.exe"]);
    assert_eq!(store.check(None).unwrap(), ["a.exe"]);
    assert!(game(&new).is_empty());
    assert!(store.check(None).unwrap().is_empty());
    assert!(store.build("../B-2").is_err());
    assert!(
        Store::open(&folder.path().join("store")).is_err(),
        "one at a time"
    );
}

#[test]
fn the_newest_build_comes_from_glyph() {
    let folder = tempfile::tempdir().unwrap();
    let game_folder = folder.path().join("game");
    game(
        &game_folder,
        "B-1",
        &[("a.exe", "one"), ("ui/b c.txt", "both")],
    );
    let store = Store::open(&folder.path().join("store")).unwrap();
    store.add(&game_folder, None).unwrap();
    launcher(&folder.path().join("store"));

    let (base, asked) = glyph(&[
        (
            "/public/kiwi-live-us.txt",
            "B-2|content/live|x|hello\n".to_owned(),
        ),
        (
            "/content/live/B-2.manifest",
            format!(
                "version B-2\na.exe:{}:3\nui\\b c.txt:{}:4\nnew.txt:{}:5\n",
                mark("two"),
                mark("both"),
                mark("fresh")
            ),
        ),
        ("/content/live/recovery/a.exe", "two".to_owned()),
        ("/content/live/recovery/new.txt", "fresh".to_owned()),
    ]);
    let added = store.add_newest(&Glyph::at(&base)).unwrap();
    assert_eq!((added.build.as_str(), added.files), ("B-2", 3));
    assert_eq!((added.new_files, added.new_bytes), (2, 8));
    assert!(store.check(None).unwrap().is_empty());
    let asked = std::mem::take(&mut *asked.lock().unwrap());
    assert!(
        !asked.iter().any(|path| path.contains("b%20c")),
        "it is here already"
    );
    assert_eq!(store.builds().unwrap(), ["B-1", "B-2", "launcher"]);

    let (base, _) = glyph(&[
        ("/public/kiwi-live-us.txt", "B-3|content/live".to_owned()),
        (
            "/content/live/B-3.manifest",
            format!("version B-3\na.exe:{}:9\n", mark("3")),
        ),
        ("/content/live/recovery/a.exe", "short".to_owned()),
    ]);
    let refused = store.add_newest(&Glyph::at(&base)).unwrap_err().to_string();
    assert_eq!(refused, "a.exe came with 5 bytes in place of 9");
    assert_eq!(store.builds().unwrap(), ["B-1", "B-2", "launcher"]);
}

/// A list that trv-cdn did not make, of one file, as the launcher's own.
fn launcher(store: &Path) -> String {
    use sha2::{Digest, Sha256};
    let sha256 = hex::encode(Sha256::digest("launcher"));
    let object = store.join("objects").join(&sha256[..2]).join(&sha256);
    fs::create_dir_all(object.parent().unwrap()).unwrap();
    fs::write(object, "launcher").unwrap();
    let list = format!(
        r#"{{"build":"2030.01.01a","files":[{{"path":"L.exe","size":8,"sha256":"{sha256}"}}],"signature":"ab"}}"#
    );
    fs::write(store.join("builds/launcher.json"), &list).unwrap();
    list
}

#[test]
fn files_get_compressed_copies() {
    let folder = tempfile::tempdir().unwrap();
    let (game_folder, root) = (folder.path().join("game"), folder.path().join("store"));
    let long = "many words ".repeat(5000);
    game(
        &game_folder,
        "B-1",
        &[("a.txt", &long), ("b.txt", "short"), ("c.txt", &long)],
    );
    let store = Store::open(&root).unwrap();
    store.add(&game_folder, None).unwrap();
    let signed = launcher(&root);
    let list = || fs::read_to_string(root.join("builds/B-1.json")).unwrap();
    assert!(!list().contains("packed"));

    let packed = store.pack(None).unwrap();
    assert_eq!((packed.files, packed.of), (1, 2));
    assert!(packed.from == long.len() as u64 && packed.bytes < packed.from / 10);
    let files = store.build("B-1").unwrap().files;
    assert_eq!(entry(&files, "a.txt").packed, Some(packed.bytes));
    assert_eq!(entry(&files, "a.txt").packed, entry(&files, "c.txt").packed);
    assert_eq!(entry(&files, "b.txt").packed, None);
    assert_eq!(
        fs::read_to_string(root.join("builds/launcher.json")).unwrap(),
        signed,
        "its signature stays"
    );
    assert!(store.pack(Some("launcher")).is_err() && store.remove("launcher").is_err());
    let sha256 = &entry(&files, "a.txt").sha256;
    let copy = root.join(format!("objects/{}/{sha256}.packed", &sha256[..2]));
    assert_eq!(fs::metadata(&copy).unwrap().len(), packed.bytes);
    assert!(store.check(None).unwrap().is_empty());

    let before = list();
    store.add(&game_folder, None).unwrap();
    assert_eq!(list(), before, "a build added again knows its copies");

    fs::write(&copy, "broken").unwrap();
    assert_eq!(store.check(None).unwrap().len(), 1);
    let source = Source::Game(&game_folder);
    assert!(store.repair(None, &source).unwrap().is_empty());
    assert!(store.check(None).unwrap().is_empty());

    assert_eq!(store.remove("B-1").unwrap(), 2);
    assert!(!copy.exists());
    assert_eq!(store.builds().unwrap(), ["launcher"]);
}

#[test]
fn cleaning_deletes_only_what_no_kept_build_needs() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("store");
    let store = Store::open(&root).unwrap();
    let long = "old words ".repeat(1000);
    for (build, own) in [("B-1", long.as_str()), ("B-2", "two"), ("B-3", "three")] {
        let from = folder.path().join(build);
        game(&from, build, &[("a.exe", own), ("same.txt", "same")]);
        store.add(&from, None).unwrap();
    }
    store.pack(None).unwrap();
    launcher(&root);
    let left = root.join("objects/ff").join("f".repeat(64));
    fs::create_dir_all(left.parent().unwrap()).unwrap();
    fs::write(&left, "of no build").unwrap();
    let other = root.join("objects/ff/notes.txt");
    fs::write(&other, "not a file of a build").unwrap();

    let keep = |names: &[&str]| -> Vec<String> { names.iter().map(|&name| name.into()).collect() };
    assert!(store.waste(&keep(&["B-3", "B-9"])).is_err());
    let waste = store.waste(&keep(&["B-3"])).unwrap();
    assert_eq!(waste.kept, ["B-3", "launcher"]);
    assert_eq!(waste.builds, ["B-1", "B-2"]);
    assert_eq!(waste.files.len(), 4, "two files, a copy and what was left");
    assert_eq!(store.builds().unwrap().len(), 4, "nothing went yet");
    assert!(left.exists());

    store.clean(&waste).unwrap();
    assert_eq!(store.builds().unwrap(), ["B-3", "launcher"]);
    assert!(!left.exists() && other.exists());
    assert!(store.check(None).unwrap().is_empty());
    assert!(store.waste(&keep(&["B-3"])).unwrap().files.is_empty());

    fs::write(root.join("builds/B-3.json"), "{").unwrap();
    assert!(store.waste(&keep(&["B-3"])).is_err());
}

#[test]
fn one_file_is_put_into_a_build() {
    let folder = tempfile::tempdir().unwrap();
    let from = folder.path().join("game");
    game(&from, "LIVE-1", &[("Trove_x64.exe", "game")]);
    let store = Store::open(&folder.path().join("store")).unwrap();
    store.add(&from, None).unwrap();
    let client = folder.path().join("client");
    for (text, sum) in [
        (
            "one",
            "7692c3ad3540bb803c020b3aee66cd8887123234ea0c6e7143c0add73ff431ed",
        ),
        (
            "two",
            "3fc4ccfe745870e2c0d99f71f30ff0656c8dedd41cc1d7d3d376b0dbe685e2f3",
        ),
    ] {
        std::fs::write(&client, text).unwrap();
        store.put_file("LIVE-1", "client.exe", &client).unwrap();
        let files = store.build("LIVE-1").unwrap().files;
        assert_eq!(files.len(), 2);
        assert_eq!(entry(&files, "client.exe").sha256, sum);
    }
    assert!(store.check(None).unwrap().is_empty());
    for bad in ["../client.exe", "/client.exe", "a//b", ""] {
        assert!(store.put_file("LIVE-1", bad, &client).is_err(), "{bad}");
    }
}

#[test]
fn a_list_stays_in_its_folder() {
    use libretrv_cdn::glyph::read_list;

    for bad in ["..\\a:0:1", "/a:0:1", "C:\\a:0:1", "a:0", "a:zz:1", "a:0:x"] {
        assert!(read_list(&format!("version B\n{bad}\n")).is_err(), "{bad}");
    }
    assert!(read_list("a:0:1\n").is_err() && read_list("version B\n").is_err());
}

type Asked = Arc<Mutex<Vec<String>>>;

/// Answers `pages` by their path; its address and what it was asked.
fn glyph(pages: &[(&str, String)]) -> (String, Asked) {
    let pages: HashMap<String, String> = pages
        .iter()
        .map(|(path, text)| ((*path).to_owned(), text.clone()))
        .collect();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked = Asked::default();
    let heard = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let first = lines.next().unwrap().unwrap();
            while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
            let path = first.split(' ').nth(1).unwrap().to_owned();
            let page = pages.get(path.split('?').next().unwrap());
            let (status, text) = page.map_or(("404 Not Found", ""), |text| ("200 OK", text));
            heard.lock().unwrap().push(path);
            let length = text.len();
            let head =
                format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close");
            write!(stream, "{head}\r\n\r\n{text}").unwrap();
        }
    });
    (base, asked)
}
