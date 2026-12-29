//! Where the user puts files, learned from the moves they make in Filex, to
//! suggest a folder for the next one like them.
//!
//! Counting, not a model: files are alike when their names share words and
//! their type, and a folder is suggested once most of the latest alike files
//! went there. Only those words, the type and the folder are kept, on disk
//! beside the settings.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::ops::AppliedOp;

/// How many moves are remembered; the oldest go first.
const CAP: usize = 500;
/// How many of the latest alike files decide, so a changed habit wins soon.
const RECENT: usize = 5;
/// How much one action can teach, so a big one doesn't push out the rest.
const CAP_PER_ACTION: usize = 20;
/// Words that say nothing about what a file is.
const EMPTY_WORDS: [&str; 9] = [
    "and", "copy", "document", "download", "file", "final", "new", "the", "untitled",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Habit {
    words: Vec<String>,
    kind: String,
    folder: PathBuf,
}

/// Latest first.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Habits(VecDeque<Habit>);

impl Habits {
    /// Load from `file`; missing or corrupt reads as nothing learned yet.
    pub fn load(file: &Path) -> Self {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|contents| serde_json::from_str(&contents).ok())
            .unwrap_or_default()
    }

    /// Write as JSON via a sibling temp file + rename.
    pub fn save(&self, file: &Path) -> Result<()> {
        let parent = file.parent().context("habits have no parent dir")?;
        std::fs::create_dir_all(parent)?;
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string(self)?)?;
        std::fs::rename(&tmp, file).with_context(|| format!("replacing {}", file.display()))
    }

    /// Learn from one thing the user did, or forget it when undone. Files
    /// moved to one of the `inboxes` (Downloads, Desktop…) aren't put away,
    /// so that teaches nothing.
    pub fn follow(&mut self, batch: &[AppliedOp], undo: bool, inboxes: &[PathBuf]) {
        let mut learned: Vec<Habit> = Vec::new();
        for op in batch {
            let (AppliedOp::Moved { from, to } | AppliedOp::Renamed { from, to }) = op else {
                continue;
            };
            let (old, new) = if undo { (to, from) } else { (from, to) };
            // A folder that moved or got a new name is the same place.
            for habit in &mut self.0 {
                if let Ok(rest) = habit.folder.strip_prefix(old) {
                    habit.folder = if rest.as_os_str().is_empty() {
                        new.clone()
                    } else {
                        new.join(rest)
                    };
                }
            }
            let (Some(name), Some(folder)) = (to.file_name(), to.parent()) else {
                continue;
            };
            let Some((words, kind)) = describe(&name.to_string_lossy()) else {
                continue;
            };
            let habit = Habit {
                words,
                kind,
                folder: folder.to_path_buf(),
            };
            let filed = matches!(op, AppliedOp::Moved { .. })
                && from.parent() != Some(folder)
                && !crate::remote::is_remote(to)
                && !inboxes.contains(&habit.folder);
            // A hundred photos moved at once are one habit, not a hundred.
            if filed && learned.len() < CAP_PER_ACTION && !learned.contains(&habit) {
                learned.push(habit);
            }
        }
        for habit in learned {
            if !undo {
                self.0.push_front(habit);
            } else if let Some(ix) = self.0.iter().position(|known| *known == habit) {
                self.0.remove(ix);
            }
        }
        self.0.truncate(CAP);
    }

    /// The folder a file called `name` most likely goes in, if past files
    /// like it make that clear.
    pub fn suggest(&self, name: &str) -> Option<&Path> {
        let (words, kind) = describe(name)?;
        let shared = |habit: &Habit| {
            (habit.words.iter())
                .filter(|word| words.contains(word))
                .count()
        };
        let alike: Vec<(usize, &Habit)> = (self.0.iter())
            .filter(|habit| habit.kind == kind)
            .map(|habit| (shared(habit), habit))
            .collect();
        let most = alike.iter().map(|(shared, _)| *shared).max()?;
        // The closest names decide; if they can't, looser ones do. Having
        // only the type in common has to be near unanimous.
        (0..=most).rev().find_map(|level| {
            let recent: Vec<&Path> = (alike.iter())
                .filter(|(shared, _)| *shared >= level)
                .take(RECENT)
                .map(|(_, habit)| habit.folder.as_path())
                .collect();
            let votes = |folder| recent.iter().filter(|known| **known == folder).count();
            let winner = *recent.iter().max_by_key(|folder| votes(**folder))?;
            let needed = if level == 0 {
                RECENT - 1
            } else {
                (recent.len() / 2 + 1).max(2)
            };
            (votes(winner) >= needed).then_some(winner)
        })
    }
}

/// The words in a file's name and its type; `None` for a name without one,
/// which is most likely a folder.
fn describe(name: &str) -> Option<(Vec<String>, String)> {
    let (stem, kind) = name.rsplit_once('.')?;
    if stem.is_empty() || !kind.chars().any(char::is_alphabetic) {
        return None;
    }
    let mut words: Vec<String> = stem
        .split(|c: char| !c.is_alphabetic())
        .map(str::to_lowercase)
        .filter(|word| word.chars().count() >= 3 && !EMPTY_WORDS.contains(&word.as_str()))
        .collect();
    words.sort();
    words.dedup();
    Some((words, kind.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(name: &str, folder: &str) -> AppliedOp {
        AppliedOp::Moved {
            from: Path::new("/in").join(name),
            to: Path::new(folder).join(name),
        }
    }

    fn learned(moves: &[(&str, &str)]) -> Habits {
        let mut habits = Habits::default();
        for (name, folder) in moves {
            habits.follow(&[moved(name, folder)], false, &["/in".into()]);
        }
        habits
    }

    #[test]
    fn suggests_where_files_with_that_name_went() {
        let habits = learned(&[("Invoice-10.pdf", "/bills")]);
        assert_eq!(habits.suggest("Invoice-12.pdf"), None, "once is no habit");
        let habits = learned(&[("Invoice-10.pdf", "/bills"), ("invoice_11.PDF", "/bills")]);
        assert_eq!(habits.suggest("Invoice-12.pdf"), Some(Path::new("/bills")));
        assert_eq!(habits.suggest("Invoice-12.png"), None, "another type");
        assert_eq!(habits.suggest("Lease.pdf"), None, "another name");
        assert_eq!(habits.suggest("Invoices"), None, "a folder");
    }

    #[test]
    fn the_closest_names_and_the_latest_moves_decide() {
        let habits = learned(&[
            ("Invoice Acme 1.pdf", "/acme"),
            ("Invoice Acme 2.pdf", "/acme"),
            ("Invoice Globex 1.pdf", "/globex"),
            ("Invoice Globex 2.pdf", "/globex"),
            ("Invoice Globex 3.pdf", "/globex"),
        ]);
        let suggest = |name| habits.suggest(name).and_then(Path::to_str);
        assert_eq!(suggest("Invoice Acme 9.pdf"), Some("/acme"));
        assert_eq!(suggest("Invoice Initech.pdf"), Some("/globex"));

        let mut moves = vec![("Scan 1.pdf", "/old"); 6];
        moves.extend([("Scan 2.pdf", "/new"); 3]);
        let habits = learned(&moves);
        assert_eq!(habits.suggest("Scan 3.pdf"), Some(Path::new("/new")));

        let split = learned(&[
            ("Scan 1.pdf", "/a"),
            ("Scan 2.pdf", "/b"),
            ("Scan 3.pdf", "/a"),
            ("Scan 4.pdf", "/b"),
        ]);
        assert_eq!(split.suggest("Scan 5.pdf"), None, "no clear answer");
    }

    #[test]
    fn a_type_alone_needs_a_steady_habit() {
        let names = ["ab1.dmg", "cd2.dmg", "ef3.dmg", "gh4.dmg"];
        let moves = names.map(|name| (name, "/apps"));
        assert_eq!(learned(&moves[..3]).suggest("zz.dmg"), None);
        assert_eq!(learned(&moves).suggest("zz.dmg"), Some(Path::new("/apps")));
    }

    #[test]
    fn learns_only_from_files_being_put_away() {
        let mut habits = Habits::default();
        let inbox = ["/in".into()];
        // Back to an inbox, a new name in place, and a folder.
        let back = AppliedOp::Moved {
            from: "/bills/Scan.pdf".into(),
            to: "/in/Scan.pdf".into(),
        };
        let renamed = AppliedOp::Renamed {
            from: "/bills/a.pdf".into(),
            to: "/bills/b.pdf".into(),
        };
        habits.follow(&[back, renamed, moved("Trip", "/photos")], false, &inbox);
        assert_eq!(habits, Habits::default());
        // One batch counts once.
        let batch = [1, 2, 3].map(|n| moved(&format!("Beach {n}.jpg"), "/photos"));
        habits.follow(&batch, false, &inbox);
        assert_eq!(habits.0.len(), 1);
        habits.follow(&batch, true, &inbox);
        assert_eq!(habits, Habits::default(), "undone is unlearned");
    }

    #[test]
    fn follows_a_folder_that_is_renamed_and_survives_a_restart() {
        let mut habits = learned(&[("Scan 1.pdf", "/b/in"), ("Scan 2.pdf", "/b/in")]);
        let renamed = [AppliedOp::Renamed {
            from: "/b".into(),
            to: "/bills".into(),
        }];
        habits.follow(&renamed, false, &[]);
        assert_eq!(habits.suggest("Scan 3.pdf"), Some(Path::new("/bills/in")));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("habits.json");
        habits.save(&file).unwrap();
        assert_eq!(Habits::load(&file), habits);
        habits.follow(&renamed, true, &[]);
        assert_eq!(habits.suggest("Scan 3.pdf"), Some(Path::new("/b/in")));
    }
}
