//! What must not be left in a report.

use talia_reports::clean;

/// What the server knows is private to the reporter.
fn private() -> Vec<String> {
    [
        "/srv/build/acme/rocket",
        "Rocket Launchpad",
        "feat/secret-engine",
        "acme/rocket",
        "Quentin",
        "Caf\u{e9} Lumi\u{e8}re",
        "workhorse-9",
        // Whoever works on talia has these too.
        "talia",
        "main",
    ]
    .map(str::to_owned)
    .to_vec()
}

#[test]
fn nothing_private_is_left() {
    let cases = [
        // Paths, with and without a root.
        (
            "opened /home/quentin/plans/engine.txt",
            "quentin plans engine",
        ),
        (
            "opened '/Users/jane doe/My Plans/engine.txt' twice",
            "jane doe Plans engine",
        ),
        ("opened ~/plans/engine.txt", "plans engine"),
        (r"opened C:\Users\jane\plans.txt", "jane plans"),
        ("opened file:///opt/plans/engine.txt", "plans engine"),
        (
            "opened clients/globex/invoices.csv",
            "clients globex invoices",
        ),
        // Names the server knows, however they are written.
        ("the project Rocket Launchpad was gone", "Rocket Launchpad"),
        ("the project rocket launchpad was gone", "rocket launchpad"),
        ("QUENTIN saw it on WorkHorse-9", "QUENTIN WorkHorse"),
        ("the branch feat/secret-engine was gone", "secret engine"),
        ("acme/rocket did not load", "acme rocket"),
        // Addresses.
        (
            "write to jane.doe@globex.example for more",
            "jane doe globex",
        ),
        (
            "https://jane:hunter2@git.globex.example/acme/plans",
            "jane hunter2 globex plans",
        ),
        (
            "https://globex.example/invoices?customer=77",
            "globex invoices customer 77",
        ),
        ("ssh to build.globex.internal failed", "globex build"),
        (
            "git@git.globex.example:acme/plans.git was refused",
            "globex acme plans",
        ),
        ("could not reach 192.168.17.23:4773", "192 168 4773"),
        ("could not reach fe80::1ff:fe23:4567:890a", "fe80 1ff 890a"),
        ("could not reach 2001:db8:0:1:1:1:1:1", "2001 db8"),
        // A name inside an address does not save the rest of it.
        (
            "asked invoices.acme.com/secret-plan twice",
            "invoices secret plan",
        ),
        ("asked quentin.globex.de/plans twice", "globex plans"),
        ("asked hooli.ch for it", "hooli"),
        // Nor does the name of a folder that a longer path begins with.
        (
            "opened /srv/build/acme/rocket/My Plans/engine.txt",
            "My Plans engine",
        ),
        (
            &["the key ", "sk-", "abc-quentin-defghij was wrong"].concat(),
            "abc defghij",
        ),
        // Names in other spellings.
        ("the project rocket-launchpad was gone", "rocket launchpad"),
        ("the project rocket_launchpad was gone", "rocket launchpad"),
        ("the project RocketLaunchpad was gone", "Rocket Launchpad"),
        ("the project Rocket\nLaunchpad was gone", "Rocket Launchpad"),
        (
            "the project rocket%20launchpad was gone",
            "rocket launchpad",
        ),
        (
            "the project Cafe\u{301} Lumie\u{300}re was gone",
            "Caf Lumi",
        ),
        ("the folder quentin_app was gone", "quentin"),
        ("the branch secret-engine was gone", "secret engine"),
        // What stands there without being known.
        (r"opened src\hooli\plans.txt", "hooli plans"),
        ("the password is hunter2 there", "hunter2"),
        ("sent Bearer abcDEF123456 there", "abcDEF123456"),
        // Keys, put together here so that no scanner takes them for real ones.
        (
            &["the key ", "sk-", "ant-api03-abcdefghijklmnop"].concat(),
            "abcdefghijklmnop ant",
        ),
        (
            &["the key ", "ghp_", "0123456789abcdefghij0123456789abcdef"].concat(),
            "0123456789",
        ),
        (
            &["the key ", "AKIA", "ABCDEFGHIJKLMNOP"].concat(),
            "ABCDEFGHIJKLMNOP",
        ),
        (
            "the hash 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822c",
            "9f86d081884c7d65",
        ),
    ];
    for (text, gone) in cases {
        let left = clean(text, &private());
        for word in gone.split(' ') {
            assert!(
                !left.contains(word),
                "{word:?} is left of {text:?}: {left:?}"
            );
        }
        assert!(left.contains("[redacted]"), "{text:?}: {left:?}");
    }
}

#[test]
fn what_says_the_fault_stays() {
    for text in [
        "A double click on Approve allowed both commands.",
        "At 12:30:45 the list was empty; after 2.5 s it came back (error 503).",
        "t3_thread_send answered `thread_not_sendable` 3 of 4 times",
        "std::fs::read failed; yes/no was not asked",
        "Version 0.1.0-rehearsal.10 on linux x86_64",
        "talia lost the branch main; happened with rockets too",
    ] {
        assert_eq!(clean(text, &private()), text);
    }
}

/// The filter is no promise: a name nobody told it of is a word like others.
/// This is why a person reads a report before it leaves the machine.
#[test]
fn a_name_nobody_told_it_of_stays() {
    let left = clean("Mister Fogg could not open it", &private());
    assert_eq!(left, "Mister Fogg could not open it");
}
