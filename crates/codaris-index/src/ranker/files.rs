//! Orders the files of a report once its functions are ranked.
//!
//! What a file says as a whole and what its likeliest functions say are different evidence: a file
//! can hold every word of a report and no function that fits it. Small trees weigh both. They are
//! fitted offline (`validation/harness/fit_files.py`) on real issues in eleven languages.

use super::file_weights::{LEAVES, NODES, ROOTS, SCALE};
use super::functions::{self, Verdict};
use super::trees::Trees;
use super::{rank_files, rank_report, Ranked, Ranking, SIGNALS};
use crate::{context, request, Result};
use rusqlite::Connection;
use std::collections::HashMap;

/// What the functions of a file say, after the signals of the file itself.
pub(crate) mod said {
    crate::ranker::signals! { ALL:
        /// The best function, by itself and after a closer look, below the best of all.
        BEST_ALONE,
        BEST_CLOSER,
        SECOND_ALONE,
        SECOND_CLOSER,
        FUNCTIONS,
        /// Place of the best function among all.
        PLACE,
        /// Part of all chances, by the functions alone.
        SHARE,
        AMONG_10,
        AMONG_30,
        AMONG_100,
        /// Score of the file by itself, below the best, and its place.
        FILE_SCORE,
        FILE_PLACE,
    }
}

const SAID: usize = said::ALL.len();
pub(crate) type FileSignals = [f32; SIGNALS.len() + SAID];

/// A function that did not get a closer look, or none at all.
const FAR: f32 = -20.0;
/// Place of a file without a function that competes, as a logarithm.
const NOWHERE: f32 = 10.0;

const TREES: Trees = Trees {
    roots: ROOTS,
    nodes: NODES,
    leaves: LEAVES,
};

/// Signals of the source files of a ranking, by their index in it.
pub(crate) fn signals(ranking: &Ranking, verdict: &Verdict) -> Vec<(usize, FileSignals)> {
    let own = SIGNALS.len();
    let files = ranking.files.iter().enumerate();
    let files = files.filter(|(_, file)| context::is_code_path(&file.path));
    let mut out: Vec<(usize, FileSignals)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    let mut best = None;
    for (place, (index, file)) in files.enumerate() {
        let best = *best.get_or_insert(file.score);
        let mut all = [0.0; SIGNALS.len() + SAID];
        all[..own].copy_from_slice(&file.signals);
        let said = &mut all[own..];
        said[said::BEST_ALONE..=said::SECOND_CLOSER].fill(FAR);
        said[said::PLACE] = NOWHERE;
        said[said::FILE_SCORE] = file.score - best;
        said[said::FILE_PLACE] = (1.0 + place as f32).ln();
        at.insert(&file.path, out.len());
        out.push((index, all));
    }
    let alone = &verdict.alone;
    let most = alone.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let total: f32 = alone.iter().map(|s| (s - most).exp()).sum();
    let first = verdict.order.first().map_or(0.0, |i| verdict.scores[*i]);
    let mut counts = vec![0_usize; out.len()];
    for (place, index) in verdict.order.iter().enumerate() {
        let Some(file) = at.get(verdict.functions[*index].path.as_str()) else {
            continue;
        };
        let said = &mut out[*file].1[own..];
        let by_itself = alone[*index] - most;
        let closer = if place < verdict.looked {
            verdict.scores[*index] - first
        } else {
            FAR
        };
        match counts[*file] {
            0 => {
                said[said::BEST_ALONE] = by_itself;
                said[said::BEST_CLOSER] = closer;
                said[said::PLACE] = (1.0 + place as f32).ln();
            }
            1 => {
                said[said::SECOND_ALONE] = by_itself;
                said[said::SECOND_CLOSER] = closer;
            }
            _ => {}
        }
        counts[*file] += 1;
        said[said::SHARE] += by_itself.exp() / total.max(1e-9);
        for (signal, among) in [
            (said::AMONG_10, 10),
            (said::AMONG_30, 30),
            (said::AMONG_100, 100),
        ] {
            said[signal] += f32::from(u8::from(place < among));
        }
    }
    for ((_, signals), count) in out.iter_mut().zip(counts) {
        signals[own + said::FUNCTIONS] = (1.0 + count as f32).ln();
    }
    out
}

/// How much the functions weigh in the order of files for a question in plain words, where nobody says whether it reports a
/// problem or asks how something works. The trees learned from problems alone.
const FUNCTIONS_OF_A_QUESTION: f32 = 0.5;
/// A file whose functions were not looked at counts as this far below the best.
const UNSEEN: f32 = 8.0;

/// The files that a question in plain words is about.
pub(crate) fn of_question(conn: &Connection, task: &str) -> Result<Ranking> {
    let mut ranking = rank_files(conn, task, false)?;
    let mut by_functions = rank_report(conn, &request::subject(task))?;
    if ranking.files.is_empty() || by_functions.files.is_empty() {
        return Ok(ranking);
    }
    let verdict = functions::ranked(conn, &by_functions, task)?;
    settle(&mut by_functions, &verdict);
    let first = |files: &[Ranked]| files.first().map_or(0.0, |f| f.score);
    let (top, best) = (first(&ranking.files), first(&by_functions.files));
    let said: HashMap<&str, f32> = by_functions
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.score - best))
        .collect();
    for file in &mut ranking.files {
        let functions = said.get(file.path.as_str()).copied().unwrap_or(-UNSEEN);
        file.score = (1.0 - FUNCTIONS_OF_A_QUESTION) * (file.score - top)
            + FUNCTIONS_OF_A_QUESTION * functions;
    }
    likeliest_first(&mut ranking.files);
    ranking.likely = by_functions.likely;
    Ok(ranking)
}

/// Puts the source files of a report in the order that they and their functions speak for. Other files stay behind them.
pub(crate) fn settle(ranking: &mut Ranking, verdict: &Verdict) {
    for (index, signals) in signals(ranking, verdict) {
        ranking.files[index].score = SCALE * TREES.sum(|signal| signals[signal]);
    }
    likeliest_first(&mut ranking.files);
    ranking.likely = likely(verdict);
}

/// The functions that got a closer look, by file.
fn likely(verdict: &Verdict) -> HashMap<String, Vec<(usize, usize, f32)>> {
    let best = verdict.order.first().map_or(0.0, |i| verdict.scores[*i]);
    let mut out: HashMap<String, Vec<(usize, usize, f32)>> = HashMap::new();
    for index in verdict.order.iter().take(verdict.looked) {
        let function = &verdict.functions[*index];
        let place = (function.first, function.last, verdict.scores[*index] - best);
        out.entry(function.path.clone()).or_default().push(place);
    }
    out
}

fn likeliest_first(files: &mut [Ranked]) {
    files.sort_by(|a, b| {
        let prose = |f: &Ranked| !context::is_code_path(&f.path);
        let role = prose(a).cmp(&prose(b));
        role.then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| a.path.cmp(&b.path))
    });
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn every_step_of_a_tree_leads_on_or_to_a_leaf() {
        TREES.check(SIGNALS.len() + SAID);
    }

    const REPORT: &str = "Retry waits too long after a refused connection\n\nWhen the server refuses the connection, the delay before the next attempt grows without a limit. The backoff has to stop at the configured ceiling.";

    fn ranked(files: &[(&str, &str)]) -> (Ranking, Verdict) {
        let root = tempfile::tempdir().expect("root");
        for (path, text) in files {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            std::fs::write(path, text).expect("write");
        }
        let place = tempfile::tempdir().expect("place");
        let database = place.path().join("index.sqlite3");
        crate::synchronize_into(root.path(), &database).expect("index");
        let conn = crate::connect(&database).expect("connect");
        let ranking = crate::ranker::rank_report(&conn, REPORT).expect("rank");
        let verdict = crate::ranker::functions::ranked(&conn, &ranking, REPORT).expect("verdict");
        (ranking, verdict)
    }

    const PROJECT: [(&str, &str); 4] = [
        ("net/retry.py", "def next_delay(attempt, base):\n    \"\"\"Delay before the next attempt after a refused connection.\"\"\"\n    return base * 2 ** attempt\n\n\ndef reset():\n    pass\n"),
        ("net/words.py", "TEXT = 'server connection refused delay attempt limit ceiling retry waits long backoff configured'\n"),
        ("net/other.py", "def close(server):\n    server.close()\n"),
        ("README.md", "The retry delay grows after a refused connection up to the configured ceiling.\n"),
    ];

    #[test]
    fn what_functions_say_is_told_of_their_own_files_only() {
        let (ranking, verdict) = ranked(&PROJECT);
        let all = signals(&ranking, &verdict);
        let of = |path: &str| {
            let found = all.iter().find(|(i, _)| ranking.files[*i].path == path);
            found.map(|(_, signals)| signals[SIGNALS.len()..].to_vec())
        };
        let retry = of("net/retry.py").expect("retry");
        assert_eq!(retry[said::BEST_ALONE], 0.0);
        assert_eq!(retry[said::PLACE], 0.0);
        assert!(retry[said::SECOND_ALONE] < 0.0 && retry[said::SHARE] > 0.5);
        let words = of("net/words.py").expect("words");
        assert_eq!(
            (words[said::BEST_ALONE], words[said::PLACE]),
            (FAR, NOWHERE)
        );
        assert_eq!((words[said::FUNCTIONS], words[said::SHARE]), (0.0, 0.0));
        assert!(of("README.md").is_none());
    }

    #[test]
    fn the_file_of_the_function_leads_and_prose_stays_behind() {
        let (mut ranking, verdict) = ranked(&PROJECT);
        let before = ranking.files.len();
        settle(&mut ranking, &verdict);
        let order: Vec<&str> = ranking.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(order.first(), Some(&"net/retry.py"), "{order:?}");
        assert_eq!(order.last(), Some(&"README.md"), "{order:?}");
        assert_eq!(order.len(), before);
        assert!(ranking.files.iter().all(|f| f.score.is_finite()));
    }
}
