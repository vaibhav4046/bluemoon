use super::*;

/// Reads one line as the agent does.
fn line(text: &str) -> FileAct {
    let (verb, rest) = text.split_once(' ').unwrap();
    parse(verb, rest).unwrap_or_else(|| panic!("{text}"))
}

fn names(folder: &Path) -> Vec<String> {
    let all = entries(folder).unwrap();
    all.into_iter().map(|(name, _)| name).collect()
}

fn put(folder: &Path, some: &[&str]) {
    for name in some {
        fs::write(folder.join(name), name).unwrap();
    }
}

/// Does one line. The person says no to each question.
fn go(folder: &Path, text: &str) -> Result<String, String> {
    let stop = AtomicBool::new(false);
    let known = &mut Known::default();
    run(
        folder,
        &line(text),
        "show the prices",
        &stop,
        known,
        &mut |_| false,
    )
}

#[test]
fn each_line_is_read() {
    let two = |a: &str, b: &str| (a.to_string(), b.to_string());
    let (a, b) = two("a.txt", "b.txt");
    assert_eq!(
        line("rename \"a.txt\" to \"b.txt\""),
        FileAct::Rename(a.clone(), b.clone())
    );
    assert_eq!(
        line("copy \"a.txt\" to \"b.txt\""),
        FileAct::Make(b.clone(), vec![a.clone()], How::default())
    );
    assert_eq!(
        line("move \"a.txt\", \"b.txt\" into \"Old\""),
        FileAct::Move(vec![a.clone(), b.clone()], "Old".into())
    );
    assert_eq!(
        line("make \"n.mp4\" from \"a.txt\" start 4.5 end 1:30 mute size 640x360 turn 90"),
        FileAct::Make(
            "n.mp4".into(),
            vec![a],
            How {
                start: Some(4500),
                end: Some(90_000),
                is_mute: true,
                size: Some((640, 360)),
                turn: Some(90),
            }
        )
    );
    assert_eq!(
        line("write \"b.txt\" \"x,1.5\\ny,\"q\",2.5\""),
        FileAct::Write(b, "x,1.5\ny,\"q\",2.5".into())
    );
}

#[test]
fn a_line_that_is_not_clear_fails_and_a_sentence_is_no_line() {
    for text in [
        "make \"a.mp4\" from \"b.mp4\" fast",
        "make \"a.mp4\" from \"b.mp4\" size big",
        "make \"a.png\" from \"b.png\" turn 45",
        "make \"a.zip\"",
        "move \"a\" \"b\"",
        "rename \"a\" to \"b\" \"c\"",
        "copy \"a\" to \"b\" mute",
    ] {
        assert!(matches!(line(text), FileAct::Unclear(_)), "{text}");
    }
    assert_eq!(parse("Make", "sure that \"Save\" is there"), None);
    assert_eq!(parse("move", "#3"), None);
    for cut in [
        "rename \"a\" to \"b",
        "write \"a.txt\" \"one",
        "write \"a.txt\"",
    ] {
        let (verb, rest) = cut.split_once(' ').unwrap();
        assert!(is_cut(verb, rest) && parse(verb, rest).is_none(), "{cut}");
    }
}

#[test]
fn a_name_never_leaves_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("in");
    fs::create_dir(&inner).unwrap();
    put(dir.path(), &["secret.txt"]);
    put(&inner, &["a.txt"]);
    for text in [
        "read \"..\\secret.txt\"",
        "read \"../secret.txt\"",
        "rename \"a.txt\" to \"..\\b.txt\"",
        "copy \"a.txt\" to \"C:b.txt\"",
        "move \"a.txt\" to \"..\"",
        "folder \"nul\"",
        "write \"b.txt:x\" \"1\"",
        "write \"run.bat\" \"1\"",
        "rename \"a.txt\" to \"a.exe\"",
        "rename \"a.txt\" to \"a.scr\"",
        "copy \"a.txt\" to \"a.com\"",
    ] {
        assert!(go(&inner, text).is_err(), "{text}");
    }
    assert_eq!(names(&inner), ["a.txt"]);
    assert_eq!(names(dir.path()), ["in", "secret.txt"]);
}

#[test]
fn text_files_are_read_and_made_but_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    fs::write(at.join("prices.csv"), "\u{feff}a,1\r\nb,2\r\n").unwrap();
    put(at, &["other.txt", "photo.png"]);
    let text = go(at, "read \"prices\"").unwrap();
    assert!(text.contains("a,1\r\nb,2"), "{text}");
    // The person did not name this file, so there is a question.
    assert!(go(at, "read \"other.txt\"").unwrap_err().contains("agree"));
    assert!(go(at, "read \"photo\"").is_err());
    go(at, "write \"high.csv\" \"a,1\\nb,2.5\"").unwrap();
    assert_eq!(
        fs::read_to_string(at.join("high.csv")).unwrap(),
        "a,1\nb,2.5"
    );
    assert!(go(at, "write \"high.csv\" \"\"").is_err());
    assert_eq!(
        fs::read_to_string(at.join("high.csv")).unwrap(),
        "a,1\nb,2.5"
    );
}

#[test]
fn a_name_without_its_ending_finds_one_file_only() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), &["a.txt", "b.txt", "b.pdf"]);
    assert!(find(dir.path(), "A").is_ok());
    assert!(find(dir.path(), "b").is_err());
    assert!(find(dir.path(), "b.pdf").is_ok());
    let list = listing(dir.path()).unwrap();
    assert!(list.contains("\"b.pdf\", \"b.txt\"") && list.contains("Folders in it: none"));
}

#[cfg(windows)]
#[test]
fn files_are_copied_renamed_and_moved_with_their_endings() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    put(at, &["one.pdf", "two.pdf", "three.txt"]);
    go(at, "copy \"three\" to \"four\"").unwrap();
    assert_eq!(
        fs::read_to_string(at.join("four.txt")).unwrap(),
        "three.txt"
    );
    go(at, "rename \"four\" to \"five.txt\"").unwrap();
    let said = go(at, "move \"*.pdf\" to \"Old\"").unwrap();
    assert!(said.contains("2 moved into \"Old\""), "{said}");
    assert_eq!(names(at), ["five.txt", "Old", "three.txt"]);
    assert_eq!(names(&at.join("Old")), ["one.pdf", "two.pdf"]);
}

#[cfg(windows)]
#[test]
fn nothing_is_replaced_and_no_half_of_the_work_is_done() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    put(at, &["a.txt", "b.txt"]);
    fs::create_dir(at.join("Old")).unwrap();
    fs::write(at.join("Old").join("b.txt"), "keep").unwrap();
    for text in [
        "copy \"a\" to \"b\"",
        "rename \"a\" to \"b.txt\"",
        "move \"a\" \"b\" to \"Old\"",
        "make \"b.txt\" from \"a\"",
        "move \"Old\" to \"Old\"",
    ] {
        assert!(go(at, text).is_err(), "{text}");
    }
    assert_eq!(names(at), ["a.txt", "b.txt", "Old"]);
    let read = |p: PathBuf| fs::read_to_string(p).unwrap();
    assert_eq!(read(at.join("b.txt")), "b.txt");
    assert_eq!(read(at.join("Old").join("b.txt")), "keep");
}

#[cfg(windows)]
#[test]
fn a_copy_to_a_folder_that_is_there_goes_into_it() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    put(at, &["report.txt"]);
    for name in ["Backup", "Photos"] {
        fs::create_dir(at.join(name)).unwrap();
    }
    let said = go(at, "copy \"report.txt\" to \"backup\"").unwrap();
    assert!(said.contains("into \"Backup\""), "{said}");
    assert_eq!(names(at), ["Backup", "Photos", "report.txt"]);
    assert_eq!(names(&at.join("Backup")), ["report.txt"]);
    // A second copy replaces nothing, and a folder does not go into itself.
    fs::write(at.join("Backup").join("report.txt"), "keep").unwrap();
    assert!(go(at, "copy \"report\" to \"Backup\"").is_err());
    let kept = fs::read_to_string(at.join("Backup").join("report.txt")).unwrap();
    assert_eq!(kept, "keep");
    assert!(go(at, "copy \"Backup\" to \"Backup\"").is_err());
    go(at, "copy \"Photos\" to \"Backup\"").unwrap();
    assert!(at.join("Backup").join("Photos").is_dir());
    // A folder with the end of an address in its name is no program.
    go(at, "folder \"example.com\"").unwrap();
}

#[cfg(windows)]
#[test]
fn a_copy_with_a_missing_file_is_no_success() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    fs::create_dir(at.join("Photos")).unwrap();
    put(&at.join("Photos"), &["a.txt", "b.txt", "c.txt"]);
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(at.join("Photos").join("b.txt"))
        .unwrap();
    let said = go(at, "copy \"Photos\" to \"Photos 2\"");
    assert!(said.is_err(), "{said:?}");
    drop(locked);
    go(at, "copy \"Photos\" to \"Photos 3\"").unwrap();
    assert_eq!(names(&at.join("Photos 3")), ["a.txt", "b.txt", "c.txt"]);
}

#[cfg(windows)]
#[test]
fn a_zip_has_all_files_and_a_failed_one_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    fs::create_dir(at.join("pack")).unwrap();
    put(&at.join("pack"), &["a.txt", "\u{65e5}.txt"]);
    put(at, &["@b.txt"]);
    go(at, "make \"all.zip\" from \"pack\" \"@b.txt\"").unwrap();
    let bytes = fs::read(at.join("all.zip")).unwrap();
    let has = |name: &str| bytes.windows(name.len()).any(|w| w == name.as_bytes());
    assert!(has("pack/a.txt") && has("pack/\u{65e5}.txt") && has("@b.txt"));

    let stop = AtomicBool::new(true);
    let act = line("make \"stopped.zip\" from \"pack\"");
    let _ = run(at, &act, "", &stop, &mut Known::default(), &mut |_| false);
    assert!(go(at, "make \"bad.png\" from \"@b.txt\"").is_err());
    put(at, &["broken.png"]);
    assert!(go(at, "make \"bad.png\" from \"broken.png\" turn 90").is_err());
    assert!(!at.join("bad.png").exists());
}

#[cfg(windows)]
#[test]
fn a_picture_turns_and_changes_its_size() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    let pixels = vec![200u8; 40 * 20 * 3];
    jpeg_encoder::Encoder::new_file(at.join("photo.jpg"), 90)
        .unwrap()
        .encode(&pixels, 40, 20, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    go(at, "make \"out.png\" from \"photo\" turn 90").unwrap();
    // A PNG has its width and height at a fixed place.
    let png = fs::read(at.join("out.png")).unwrap();
    let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    assert_eq!((side(16), side(20)), (20, 40));
    go(at, "make \"small.png\" from \"photo\" size 10x30 turn 90").unwrap();
    let png = fs::read(at.join("small.png")).unwrap();
    let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    assert_eq!((side(16), side(20)), (10, 30));
}

#[cfg(windows)]
#[test]
fn a_video_is_cut_joined_made_small_and_made_silent() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    // Some editions of Windows have no video parts.
    if let Err(why) = media::tests::sample(&at.join("clip.mp4"), 6) {
        eprintln!("not tested: {why}");
        return;
    }
    let look = |name: &str| media::tests::look(&at.join(name)).unwrap();
    go(at, "make \"out.mp4\" from \"clip\" start 2").unwrap();
    let (seconds, size, _) = look("out.mp4");
    assert!((seconds - 4.0).abs() < 0.4, "{seconds}");
    assert_eq!(size, (320, 180));
    go(
        at,
        "make \"small.mp4\" from \"clip\" size 160x90 mute end 3",
    )
    .unwrap();
    let (seconds, size, has_sound) = look("small.mp4");
    assert!((seconds - 3.0).abs() < 0.4, "{seconds}");
    assert_eq!((size, has_sound), ((160, 90), false));
    go(at, "make \"both.mp4\" from \"out.mp4\" \"small.mp4\"").unwrap();
    let (seconds, _, _) = look("both.mp4");
    assert!((seconds - 7.0).abs() < 0.6, "{seconds}");
    // The model gave the clips in the wrong order. The new video has the size
    // of the first clip, so the size shows the order.
    let act = line("make \"turned.mp4\" from \"out.mp4\" \"small.mp4\"");
    let stop = AtomicBool::new(false);
    let (task, known) = ("join small and then out", &mut Known::default());
    run(at, &act, task, &stop, known, &mut |_| false).unwrap();
    assert_eq!(look("turned.mp4").1, (160, 90));
    assert!(go(at, "make \"none.mp4\" from \"clip\" start 9").is_err());
    assert!(!at.join("none.mp4").exists());
}

#[test]
fn an_item_without_its_ending_is_still_a_program() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["invoice.scr", "tool.py", "notes.txt"] {
        std::fs::write(dir.path().join(name), "x").unwrap();
    }
    std::fs::create_dir(dir.path().join("setup.exe")).unwrap();
    assert!(super::hides_program(dir.path(), "Invoice"));
    assert!(super::hides_program(dir.path(), "tool"));
    assert!(!super::hides_program(dir.path(), "notes"));
    assert!(!super::hides_program(dir.path(), "setup"));
}

#[test]
fn clips_are_joined_in_the_order_of_the_words() {
    let order = |clips: &[&str], task: &str| -> Vec<String> {
        let paths = clips.iter().map(PathBuf::from).collect();
        let sorted = in_spoken_order(paths, task);
        sorted.iter().map(|p| name_of(p)).collect()
    };
    let two = ["city.mp4", "sea.mp4"];
    assert_eq!(order(&two, "join sea and city"), ["sea.mp4", "city.mp4"]);
    assert_eq!(order(&two, "join city and sea"), two);
    // A name that the words do not have: the model decides.
    assert_eq!(order(&two, "join the sea video with the other"), two);
    assert_eq!(order(&two, "join my videos"), two);
    // "2" is "two", and "beach" is not found in the words of "beach 2".
    let numbers = ["beach.mp4", "beach2.mp4"];
    assert_eq!(
        order(&numbers, "join beach two, then beach"),
        ["beach2.mp4", "beach.mp4"]
    );
    // The notes about the user are not words of the user.
    assert_eq!(
        order(&two, "join them (facts about the user: likes sea, city)"),
        two
    );
    // An order word says more than the place of a name: the model decides.
    for task in [
        "put city after sea",
        "put the city before the sea",
        "join city and sea, sea first",
        "join city and sea, city last",
        "join city and sea, start with sea",
        "join city and sea, sea at the end",
        "join city and sea, begin with sea",
        "join city and sea in reverse",
    ] {
        let model = ["sea.mp4", "city.mp4"];
        assert_eq!(order(&model, task), model, "{task}");
    }
    // Words that came later can say another order.
    assert_eq!(order(&two, "join sea and city. The user adds: no"), two);
}

#[test]
fn a_second_try_does_not_put_a_folder_inside_its_own_part() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("Photos"), dir.path().join("Photos 2"));
    std::fs::create_dir(&from).unwrap();
    std::fs::create_dir(&to).unwrap();
    for name in ["a.jpg", "b.jpg"] {
        std::fs::write(from.join(name), "x").unwrap();
    }
    std::fs::write(to.join("a.jpg"), "x").unwrap();
    assert!(super::copy_into(&from, &to).is_err());
    assert!(!to.join("Photos").exists());
}

#[cfg(windows)]
#[test]
fn a_zip_skips_a_link_and_nothing_else() {
    // OneDrive files are reparse points too, so the script looks at the link type.
    let script = include_str!("shell.rs");
    assert!(script.contains("$item.LinkType -eq 'Junction'"));
    assert!(!script.contains("[IO.FileAttributes]::ReparsePoint"));
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    fs::create_dir(at.join("pack")).unwrap();
    fs::create_dir(at.join("other")).unwrap();
    put(&at.join("pack"), &["a.txt"]);
    put(&at.join("other"), &["outside.txt"]);
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(at.join("pack").join("link"))
        .arg(at.join("other"))
        .output()
        .unwrap();
    assert!(made.status.success());
    go(at, "make \"all.zip\" from \"pack\"").unwrap();
    let bytes = fs::read(at.join("all.zip")).unwrap();
    let has = |name: &str| bytes.windows(name.len()).any(|w| w == name.as_bytes());
    assert!(has("pack/a.txt") && !has("outside.txt"));
}

/// It puts one small file into the real Recycle Bin:
/// `cargo test -p bluemoon-cli -- --ignored a_real_recycle_bin`.
#[cfg(windows)]
#[test]
#[ignore]
fn a_real_recycle_bin_gets_the_old_version() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    fs::write(at.join("prices.csv"), "tea,9\r\nmilk,2\r\n").unwrap();
    let (stop, known) = (AtomicBool::new(false), &mut Known::default());
    let mut go = |text: &str| {
        let task = "sort the prices file and save it";
        known.show();
        run(at, &line(text), task, &stop, known, &mut |_| false)
    };
    go("read \"prices.csv\"").unwrap();
    let said = go("write \"prices.csv\" \"milk,2\\ntea,9\"").unwrap();
    assert!(said.contains("Recycle Bin"), "{said}");
    let now = fs::read_to_string(at.join("prices.csv")).unwrap();
    assert_eq!(now, "milk,2\r\ntea,9\r\n");
}
