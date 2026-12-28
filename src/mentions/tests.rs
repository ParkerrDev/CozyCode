use super::{
    Kind, attached, file_link, find, for_agent, image_link, machine_link, matched, model_word,
};
use super::{path_link, plain, renamed};

fn paths(text: &str, typing: bool) -> Vec<String> {
    find(text, typing)
        .into_iter()
        .filter_map(|m| match m.kind {
            Kind::Path(path) => Some(path),
            _ => None,
        })
        .collect()
}

fn skills(text: &str, typing: bool) -> Vec<String> {
    find(text, typing)
        .into_iter()
        .filter_map(|m| match m.kind {
            Kind::Skill(name) => Some(name),
            _ => None,
        })
        .collect()
}

#[test]
fn a_path_is_written_as_t3_code_writes_it_and_read_back() {
    assert_eq!(path_link("src/main.rs"), "[main.rs](src/main.rs)");
    assert_eq!(
        path_link("docs/My File.md"),
        "[My File.md](docs/My%20File.md)"
    );
    assert_eq!(
        path_link("app/[id]/(a).ts"),
        "[(a).ts](app/%5Bid%5D/%28a%29.ts)"
    );
    assert_eq!(
        path_link("a/snake_case.py"),
        "[snake\\_case.py](a/snake_case.py)"
    );
    assert_eq!(path_link("Makefile"), "[Makefile](./Makefile)");
    for path in [
        "src/main.rs",
        "docs/My File.md",
        "app/[id]/(a).ts",
        "a/snake_case.py",
        "Makefile",
        "src",
        "note:one.md",
        "/home/me/ü 100%.txt",
        "a#b?c&d.txt",
    ] {
        let text = format!("See {} now", path_link(path));
        assert_eq!(paths(&text, true), [path], "{text}");
        let found = find(&text, true);
        let kept = found.first().and_then(|m| text.get(m.range.clone()));
        assert_eq!(kept, Some(path_link(path).as_str()));
    }
}

#[test]
fn a_word_becomes_a_mention_once_something_follows_it() {
    assert_eq!(paths("look at @src/main.rs", true), [""; 0]);
    // A scoped package reads the same as a short path, so neither is a chip.
    assert_eq!(
        paths("look at @src/main.rs and @babel/core now", true),
        [""; 0]
    );
    assert_eq!(paths("look at @README.md, please", true), ["README.md"]);
    assert_eq!(paths("look at @\"my notes.md\" ", true), ["my notes.md"]);
    assert_eq!(paths("@Component({}) ", true), [""; 0]);
    assert_eq!(paths("[main.rs](src/main.rs)", true), [""; 0]);
    assert_eq!(paths("[main.rs](src/main.rs)", false), ["src/main.rs"]);
    assert_eq!(skills("$prune", true), [""; 0]);
    assert_eq!(skills("$prune:", true), [""; 0]);
    assert_eq!(skills("$prune", false), ["prune"]);
    assert_eq!(skills("use $prune, then $a:b.", true), ["prune", "a:b"]);
    assert_eq!(skills("costs $20k or $50-100k now", true), [""; 0]);
}

#[test]
fn code_and_other_links_stay_words() {
    let code = "`$prune ` and\n```\n@README.md \n$prune \n```\n$prune now";
    assert_eq!(skills(code, true), ["prune"]);
    assert_eq!(paths(code, true), [""; 0]);
    assert_eq!(
        find("[a page](https://example.com/a) and [b](//c) ", true),
        []
    );
    assert_eq!(find("[other](src/main.rs) ", true), []);
}

#[test]
fn what_goes_along_is_named_for_the_agent_and_for_people() {
    let image = image_link("a_b.png", "00ff");
    let file = file_link("log.txt", "11aa");
    let text = format!("Compare {image} with {file} on {}", machine_link("my mac"));
    assert_eq!(attached(&text), ["00ff", "11aa"]);
    assert_eq!(
        for_agent(&text),
        "Compare [Image: a_b.png; ref=00ff] with [File: log.txt; ref=11aa] on [Computer: my mac]"
    );
    assert_eq!(plain(&text), "Compare a_b.png with log.txt on my mac");
    let moved = renamed(&text, &[("00ff".into(), "22bb".into())]);
    assert_eq!(attached(&moved), ["22bb", "11aa"]);
    assert_eq!(
        plain("Fix [main.rs](src/main.rs) $prune"),
        "Fix main.rs $prune"
    );
}

#[test]
fn a_model_and_a_pull_request_are_mentions() {
    let text = format!(
        "Ask {} about [#12](https://github.com/a/b/pull/12) ",
        model_word("My Claude", "x/y")
    );
    let kinds: Vec<Kind> = find(&text, true).into_iter().map(|m| m.kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::Model("My Claude".into(), "x/y".into()),
            Kind::Pull("https://github.com/a/b/pull/12".into())
        ]
    );
}

#[test]
fn files_from_another_computer_get_the_names_of_their_copies() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let store = crate::Store::at(dir.path().join("app"))?;
    let kept = [
        store.stage_bytes("log.txt", b"one")?,
        store.stage_bytes("log.txt", b"two")?,
    ];
    let (first, second) = (file_link("log.txt", "aa"), file_link("log.txt", "bb"));
    let text = format!("{first} {second} {first}");
    let names: Vec<&str> = kept.iter().map(crate::DraftFile::reference).collect();
    let [one, two] = names.as_slice() else {
        anyhow::bail!("two files were kept");
    };
    assert_eq!(attached(&matched(&text, &kept)), [*one, *two, *one]);
    Ok(())
}

#[test]
fn a_thread_from_t3_code_names_the_same_things() {
    let text =
        "See ![a.png](t3-context://v1/image/image_1-x) on [mac](t3-context://v1/environment/e)";
    assert_eq!(plain(text), "See a.png on mac");
    assert_eq!(attached(text), ["image_1-x"]);
}

#[test]
fn a_chip_brings_its_words_back() {
    let text = format!(
        "{} $prune {} {} {} {} [#4](https://github.com/a/b/pull/4) ",
        path_link("src/my notes.md"),
        model_word("My Claude", "a/b"),
        machine_link("my mac"),
        image_link("a_b.png", "00ff"),
        file_link("log.txt", "11aa"),
    );
    let found = find(&text, true);
    assert_eq!(found.len(), 7);
    for mention in found {
        let id = super::chip::id(&mention.kind, &mention.label);
        let words = super::chip::written(&id, &mention.label);
        assert_eq!(words.as_deref(), text.get(mention.range));
    }
    let long = "a-very-long-name-of-a-screenshot-from-yesterday.png";
    let short = super::chip::shortened(long);
    assert_eq!(short, "a-very-long-name-of-a…-yesterday.png");
    assert_eq!(short.chars().count(), 36);
}
