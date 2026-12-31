//! Work that is spread over the cores there are and comes back in its order.

/// Runs `work` over all jobs on the cores there are, keeping their order.
pub(crate) fn in_parallel<J: Sync, T: Send>(jobs: &[J], work: impl Fn(&J) -> T + Sync) -> Vec<T> {
    in_parallel_with(jobs, || (), |(), job| work(job))
}

/// The same with something each core keeps from one job to the next, like what it has worked out before.
pub(crate) fn in_parallel_with<'j, J: Sync, T: Send, S>(
    jobs: &'j [J],
    start: impl Fn() -> S + Sync,
    work: impl Fn(&mut S, &'j J) -> T + Sync,
) -> Vec<T> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    if jobs.len() < 16 || threads == 1 {
        let mut state = start();
        return jobs.iter().map(|job| work(&mut state, job)).collect();
    }
    let (start, work) = (&start, &work);
    let mut done: Vec<(usize, T)> = std::thread::scope(|scope| {
        let of = |first: usize| {
            move || {
                let mut state = start();
                let own = jobs.iter().enumerate().skip(first).step_by(threads);
                own.map(|(at, job)| (at, work(&mut state, job)))
                    .collect::<Vec<_>>()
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

/// Hashes short words of code fast. Only for maps that live as long as one question and are never gone over in their order.
#[derive(Clone, Copy, Default)]
pub(crate) struct Quick(u64);

impl std::hash::Hasher for Quick {
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    fn write_u8(&mut self, one: u8) {
        self.write_u64(u64::from(one));
    }

    fn write_u64(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn finish(&self) -> u64 {
        // The map takes its place from the low bits, which the multiplication mixes least.
        self.0 ^ (self.0 >> 32)
    }
}

pub(crate) type QuickMap<K, V> =
    std::collections::HashMap<K, V, std::hash::BuildHasherDefault<Quick>>;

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
