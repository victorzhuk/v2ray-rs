use std::time::Duration;

pub const SOURCES: usize = 100;
pub const NODES: usize = 100;
pub const STEPS: usize = 6000;
pub const CAPACITY: usize = 10_000;
pub const INTERVAL: Duration = Duration::from_millis(10);
const SEED: usize = 42;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Expand,
    Scroll,
    Edit,
    Cancel,
    Retry,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Tick {
    pub step: usize,
    pub source: usize,
    pub node: usize,
    pub latency_ms: u64,
    pub lines: [String; 2],
    pub action: Option<Action>,
}

pub fn ticks() -> impl Iterator<Item = Tick> {
    use Action::*;
    let controls = [Expand, Scroll, Edit, Cancel, Retry];
    (0..STEPS).map(move |step| {
        let key = (step * 137 + SEED) % (SOURCES * NODES);
        Tick {
            step,
            source: key / NODES,
            node: key % NODES,
            latency_ms: ((SEED + step * 31) % 500 + 1) as u64,
            lines: [0, 1].map(|i| format!("line-{}", step * 2 + i)),
            action: step
                .is_multiple_of(25)
                .then(|| controls[step / 25 % controls.len()]),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashSet, VecDeque};

    #[test]
    fn replay_matches_the_frozen_workload() {
        let mut keys = HashSet::new();
        let mut lines = VecDeque::new();
        let mut actions = [0; 5];
        for (tick, repeat) in ticks().zip(ticks()) {
            assert_eq!(tick, repeat);
            assert!(tick.source < SOURCES && tick.node < NODES);
            keys.insert((tick.source, tick.node));
            if let Some(action) = tick.action {
                actions[action as usize] += 1;
            }
            for line in tick.lines {
                if lines.len() == CAPACITY {
                    lines.pop_front();
                }
                lines.push_back(line);
            }
        }
        assert_eq!(INTERVAL * STEPS as u32, Duration::from_secs(60));
        assert_eq!(keys.len(), 6000);
        assert_eq!(actions, [48; 5]);
        assert_eq!(lines.len(), 10_000);
        assert_eq!(lines.front().unwrap(), "line-2000");
        assert_eq!(lines.back().unwrap(), "line-11999");
    }
}
