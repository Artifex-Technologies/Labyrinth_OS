//!     labyrinth-daily-check run --work DIR --kept DIR --out FILE [--image ISO] [--last FILE] [--anew] [--extra SCRIPT]
//!     labyrinth-daily-check read FILE        checks a result that came from somewhere else and prints it as understood

use std::path::PathBuf;
use std::process::exit;
use std::time::{SystemTime, UNIX_EPOCH};

use labyrinth_daily_check::day::{clear, Day, Files};
use labyrinth_daily_check::guest::{Disk, Trouble};
use labyrinth_daily_check::result::{Outcome, Report, Why, MOST_BYTES};
use labyrinth_daily_check::vm::Vm;
use labyrinth_daily_check::R;

const HELP: &str = "\
usage: labyrinth-daily-check run --work DIR --kept DIR --out FILE [--image ISO] [--last FILE] [--anew] [--extra SCRIPT]
       labyrinth-daily-check read FILE

run    an ordinary install takes the day's updates in a VM and is looked at; the result goes to FILE
  --work DIR      the disks on the way, and the pictures in DIR/pictures (a short path: QEMU's sockets are in it)
  --kept DIR      yesterday's disk; only a check that passes puts today's in its place
  --image ISO     the released image, for a new install when there is no kept disk
  --last FILE     the result of the last check that passed
  --anew          a new install although there is a kept disk
  --extra SCRIPT  to try the check itself: a script that runs in the VM after the updates. No disk is kept then
read   reads a result as data from a stranger, and prints it anew, or says what is wrong with it

run ends with 0 for each result it could write: passed, failed or not checked.
";

fn read(file: &str) -> R<Report> {
    let size = std::fs::metadata(file).map_err(|e| format!("{file}: {e}"))?.len();
    if size > MOST_BYTES as u64 {
        return Err(format!("{file} is too large for a result"));
    }
    Report::from_json(&std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?)
}

fn run(args: &[String]) -> R<()> {
    let (mut work, mut kept, mut out, mut image, mut last, mut extra, mut anew) = (None, None, None, None, None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let to = match a.as_str() {
            "--work" => &mut work,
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
    let (work, kept, out) = (need(work, "--work")?, need(kept, "--kept")?, need(out, "--out")?);
    // the first check of all has none; one that is there and cannot be read is a fault
    let last_good = match last {
        Some(f) => match read(&f)? {
            r if r.outcome == Outcome::Passed => r.packages,
            _ => return Err(format!("{f} is not the result of a check that passed")),
        },
        None => Default::default(),
    };
    let extra = extra.map(|f| std::fs::read_to_string(&f).map_err(|e| format!("{f}: {e}"))).transpose()?;
    std::fs::create_dir_all(&kept).map_err(|e| format!("{}: {e}", kept.display()))?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs();
    let mut say = |s: &str| println!("{s}");
    let report = match Vm::new(&work, &work.join("pictures")) {
        Ok(mut vm) => {
            let files = Files { work: work.clone(), kept: Disk::named(&kept, "labyrinth"), image: image.map(PathBuf::from) };
            // (those of a check that was killed)
            clear(&work);
            let report = Day { guest: &mut vm, files: &files, last_good, extra, anew, say: &mut say }.check(now);
            clear(&work);
            report
        }
        Err(Trouble::Computer(why) | Trouble::Guest(why)) => {
            say(&format!("not checked: {why}"));
            Report { checked: now, outcome: Outcome::NotChecked(Why::Computer), packages: Default::default(), new: Default::default() }
        }
    };
    say(&format!("{:?}: {} packages, {} new", report.outcome, report.packages.len(), report.new.len()));
    std::fs::write(&out, report.to_json()).map_err(|e| format!("{}: {e}", out.display()))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.first().map(String::as_str) {
        Some("run") if !args.iter().any(|a| a == "--help" || a == "-h") => run(&args[1..]),
        Some("read") if args.len() == 2 && !args[1].starts_with('-') => read(&args[1]).map(|r| print!("{}", r.to_json())),
        Some("-h" | "--help" | "run") => {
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
