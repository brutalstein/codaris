//! Work that is spread over the cores there are and comes back in its order.

/// Runs `work` over all jobs on the cores there are, keeping their order.
pub(crate) fn in_parallel<J: Sync, T: Send>(jobs: &[J], work: impl Fn(&J) -> T + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    if jobs.len() < 16 || threads == 1 {
        return jobs.iter().map(work).collect();
    }
    let work = &work;
    let mut done: Vec<(usize, T)> = std::thread::scope(|scope| {
        let of = |first: usize| {
            move || {
                let own = jobs.iter().enumerate().skip(first).step_by(threads);
                own.map(|(at, job)| (at, work(job))).collect::<Vec<_>>()
            }
        };
        let handles: Vec<_> = (0..threads).map(|first| scope.spawn(of(first))).collect();
        let joined = handles.into_iter().map(|h| {
            h.join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        });
        joined.flatten().collect()
    });
    done.sort_unstable_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, out)| out).collect()
}

#[cfg(test)]
mod tests {
    use super::in_parallel;

    #[test]
    fn answers_come_back_in_the_order_of_the_jobs() {
        for count in [0, 1, 15, 16, 1000] {
            let jobs: Vec<usize> = (0..count).collect();
            let twice: Vec<usize> = jobs.iter().map(|n| n * 2).collect();
            assert_eq!(in_parallel(&jobs, |n| n * 2), twice);
        }
    }
}
