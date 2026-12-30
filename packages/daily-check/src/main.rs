//!     labyrinth-daily-check run --work DIR --base DIR --kept DIR --out FILE [--image ISO] [--last FILE] [--anew] [--extra SCRIPT]
//!     labyrinth-daily-check read FILE        checks a result that came from somewhere else and prints it as understood
//!     labyrinth-daily-check new --work DIR --image ISO        installs an image and looks at the new system, without any updates

use std::path::PathBuf;
use std::process::exit;
use std::time::{SystemTime, UNIX_EPOCH};

use labyrinth_daily_check::day::{clear, not_begun, Day, Files};
use labyrinth_daily_check::guest::{Disk, Trouble};
use labyrinth_daily_check::new::{self, Found};
use labyrinth_daily_check::result::{Outcome, Report, MOST_BYTES};
use labyrinth_daily_check::vm::Vm;
use labyrinth_daily_check::R;

const HELP: &str = "\
usage: labyrinth-daily-check run --work DIR --base DIR --kept DIR --out FILE [--image ISO] [--last FILE] [--anew] [--extra SCRIPT]
       labyrinth-daily-check read FILE
       labyrinth-daily-check new --work DIR --image ISO

run    an ordinary install takes the day's updates in a VM and is looked at; the result goes to FILE
  --work DIR      the disks on the way, and the pictures in DIR/pictures (a short path: QEMU's sockets are in it)
  --base DIR      an install as it was new; only a check of another new one that passes takes its place
  --kept DIR      yesterday's disk, a layer on that; only a check that passes puts today's in its place. With none the base takes
                  all updates since it was made. The two folders stay where they are: the layer knows the base by its path
  --image ISO     the image for a new install when there is no base
  --last FILE     the result of the last check that passed
  --anew          a new install although there is a base
  --extra SCRIPT  to try the check itself: a script that runs in the VM after the updates. No disk is kept then
read   reads a result as data from a stranger, and prints it anew, or says what is wrong with it

new    the image is installed and the new system looked at, without any updates; its last line says what was found

run ends with 0 for each result it could write: passed, failed or not checked. new ends with 0 only when the new system passed.
";

fn read(file: &str) -> R<Report> {
    let size = std::fs::metadata(file).map_err(|e| format!("{file}: {e}"))?.len();
    if size > MOST_BYTES as u64 {
        return Err(format!("{file} is too large for a result"));
    }
    Report::from_json(&std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?)
}

/// The check of a new install. An error unless it passed: a system that nobody could look at has not passed either.
fn new_install(args: &[String]) -> R<()> {
    let (mut work, mut image) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let to = match a.as_str() {
            "--work" => &mut work,
            "--image" => &mut image,
            _ => return Err(format!("what is {a}? (--help)")),
        };
        *to = Some(PathBuf::from(it.next().ok_or(format!("{a} needs a value"))?));
    }
    let work = work.ok_or("--work is needed (--help)")?;
    let image = image.ok_or("--image is needed (--help)")?;
    if !image.is_file() {
        return Err(format!("{}: no such image", image.display()));
    }
    let mut say = |s: &str| println!("{s}");
    let found = match Vm::new(&work, &work.join("pictures")) {
        Ok(mut vm) => {
            clear(&work);
            let found = new::check(&mut vm, &image, &work, &mut say);
            clear(&work);
            found
        }
        Err(Trouble::Computer(why) | Trouble::Guest(why)) => {
            say(&format!("not checked: {why}"));
            Found::NotChecked
        }
    };
    say(&found.sentence());
    if matches!(found, Found::Passed | Found::Unsteady(_)) {
        Ok(())
    } else {
        exit(1)
    }
}

fn run(args: &[String]) -> R<()> {
    let (mut work, mut base, mut kept, mut out, mut image, mut last, mut extra) = (None, None, None, None, None, None, None);
    let mut anew = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let to = match a.as_str() {
            "--work" => &mut work,
            "--base" => &mut base,
            "--kept" => &mut kept,
            "--out" => &mut out,
            "--image" => &mut image,
            "--last" => &mut last,
            "--extra" => &mut extra,
            "--anew" => {
                anew = true;
                continue;
            }
            _ => return Err(format!("what is {a}? (--help)")),
        };
        *to = Some(it.next().ok_or(format!("{a} needs a value"))?.clone());
    }
    let need = |v: Option<String>, name: &str| v.map(PathBuf::from).ok_or(format!("{name} is needed (--help)"));
    let (work, base) = (need(work, "--work")?, need(base, "--base")?);
    let (kept, out) = (need(kept, "--kept")?, need(out, "--out")?);
    // the first check of all has none; one that is there and cannot be read is a fault
    let last_good = match last {
        Some(f) => match read(&f)? {
            r if r.outcome == Outcome::Passed => r.packages,
            _ => return Err(format!("{f} is not the result of a check that passed")),
        },
        None => Default::default(),
    };
    let extra = extra.map(|f| std::fs::read_to_string(&f).map_err(|e| format!("{f}: {e}"))).transpose()?;
    for d in [&base, &kept] {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    // (a layer on itself: qemu-img would never come back from it)
    if base.canonicalize().is_ok_and(|b| kept.canonicalize().is_ok_and(|k| b == k)) {
        return Err("--base and --kept have to be two folders".into());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs();
    let mut say = |s: &str| println!("{s}");
    let [base, kept] = [base, kept].map(|d| Disk::named(&d, "labyrinth"));
    let files = Files { work: work.clone(), base, kept, image: image.map(PathBuf::from) };
    let report = match Vm::new(&work, &work.join("pictures")) {
        Ok(mut vm) => {
            // (those of a check that was killed)
            clear(&work);
            let report = Day { guest: &mut vm, files: &files, last_good, extra, anew, say: &mut say }.check(now);
            clear(&work);
            report
        }
        Err(Trouble::Computer(why) | Trouble::Guest(why)) => {
            say(&format!("not checked: {why}"));
            not_begun(&files, anew, now)
        }
    };
    say(&format!("{:?}: {} packages, {} new", report.outcome, report.packages.len(), report.new.len()));
    std::fs::write(&out, report.to_json()).map_err(|e| format!("{}: {e}", out.display()))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.first().map(String::as_str) {
        Some("run") if !args.iter().any(|a| a == "--help" || a == "-h") => run(&args[1..]),
        Some("new") if !args.iter().any(|a| a == "--help" || a == "-h") => new_install(&args[1..]),
        Some("read") if args.len() == 2 && !args[1].starts_with('-') => read(&args[1]).map(|r| print!("{}", r.to_json())),
        Some("-h" | "--help" | "run" | "new") => {
            print!("{HELP}");
            Ok(())
        }
        _ => {
            eprint!("{HELP}");
            exit(2)
        }
    };
    if let Err(e) = done {
        eprintln!("error: {e}");
        exit(1);
    }
}
