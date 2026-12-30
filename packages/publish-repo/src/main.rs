//!     labyrinth-publish-repo            build and publish what changed
//!     labyrinth-publish-repo --force    build and publish even if nothing changed
//!     labyrinth-publish-repo --dry-run  build and sign, show what would be uploaded, upload nothing
//!     labyrinth-publish-repo build [--force] [NAME...]  the ISO's local repository, from this checkout (src/build.rs)
//!     labyrinth-publish-repo pins       the recipes built from a pinned upstream release that are behind (src/pins.rs)
//!     labyrinth-publish-repo sign ISO...  a signature beside an image that is released (src/iso.rs)

use labyrinth_publish_repo::args::{parse, Parsed};
use labyrinth_publish_repo::notify;
use labyrinth_publish_repo::publish::{gnupg_home, publish, Left, Options, KEY};
use std::ffi::OsString;
use std::path::Path;

fn main() {
    let argv: Vec<OsString> = std::env::args_os().collect();
    let prog = argv
        .first()
        .and_then(|a| Path::new(a).file_name())
        .map_or_else(|| "labyrinth-publish-repo".to_string(), |n| n.to_string_lossy().into_owned());
    let code = match parse(&prog, argv.get(1..).unwrap_or_default()) {
        Parsed::Help(text) => {
            print!("{text}");
            0
        }
        Parsed::Refused(text) => {
            eprint!("{text}");
            2
        }
        Parsed::Run { force, dry_run } => {
            let mut left = Left::default();
            let stopped = publish(&Options { force, dry_run }, &mut left).err();
            if let Some(msg) = &stopped {
                eprintln!("{msg}");
            }
            let of = |names: Vec<&str>, what: &str| (!names.is_empty()).then(|| format!("{} {what}", names.join(", ")));
            let failed = of(left.failed.iter().map(|f| f.name.as_str()).collect(), "did not build");
            let held = of(left.held.iter().map(|h| h.name.as_str()).collect(), "held back");
            let what: Vec<String> = [failed, held].into_iter().flatten().collect();
            if !what.is_empty() {
                let rest = match (&stopped, dry_run) {
                    (Some(_), _) => "the publish stopped",
                    (None, true) => "the others are in the dry run's repository",
                    (None, false) => "the others were published",
                };
                eprintln!("error: {} (each is named above with why); {rest}", what.join("; "));
            }
            // a timer's run reaches only the journal: said on the desktop too (LAB-53)
            match notify::text(stopped.as_deref(), &left) {
                Some((title, body)) => {
                    if !dry_run && !notify::send(&title, &body, true) {
                        eprintln!("no notification could be shown about it");
                    }
                    1
                }
                None => 0,
            }
        }
        Parsed::Pins => match labyrinth_publish_repo::build::labyrinth_here() {
            Ok(root) => {
                labyrinth_publish_repo::pins::report(&root.join("packages").join("pkgbuilds"), &labyrinth_publish_repo::pins::ask_newest)
            }
            Err(msg) => {
                eprintln!("{msg}");
                2
            }
        },
        Parsed::Sign(isos) => match labyrinth_publish_repo::iso::sign(&isos, &gnupg_home(), KEY) {
            Ok(()) => 0,
            Err(msg) => {
                eprintln!("{msg}");
                1
            }
        },
        Parsed::Build { names, force } => match labyrinth_publish_repo::build::local(&names, force) {
            Ok(0) => 0,
            Ok(n) => {
                eprintln!("error: {n} recipe(s) did not build (each is named above with why); the local repository has the rest");
                1
            }
            Err(msg) => {
                eprintln!("{msg}");
                1
            }
        },
    };
    std::process::exit(code);
}
