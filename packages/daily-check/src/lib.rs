//! labyrinth-daily-check: once a day a VM with an ordinary Labyrinth install takes all updates and is looked at (LAB-242). Agora
//! reads the result and warns when the updates that wait are those of a check that failed. README.md says how it goes.

pub mod day;
pub mod disk;
#[cfg(test)]
mod fake;
pub mod guest;
pub mod look;
pub mod new;
pub mod qmp;
pub mod result;
pub mod screen;
pub mod shell;
pub mod sound;
pub mod vm;

pub type R<T> = Result<T, String>;
