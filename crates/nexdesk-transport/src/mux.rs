use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub(crate) const AUDIO_TTL: Duration = Duration::from_millis(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Priority {
    Input = 0,
    Feedback = 1,
    Audio = 2,
    Video = 3,
    Bulk = 4,
}

const PRIORITIES: [Priority; 5] = [
    Priority::Input,
    Priority::Feedback,
    Priority::Audio,
    Priority::Video,
    Priority::Bulk,
];
const CAPACITY: [usize; 5] = [4, 8, 4, 8, 1];

pub(crate) struct Mux<T> {
    queues: [VecDeque<Queued<T>>; 5],
}

struct Queued<T> {
    value: T,
    ready_at: Instant,
}

impl<T> Default for Mux<T> {
    fn default() -> Self {
        Self {
            queues: std::array::from_fn(|i| VecDeque::with_capacity(CAPACITY[i])),
        }
    }
}

impl<T> Mux<T> {
    pub(crate) fn len(&self, priority: Priority) -> usize {
        self.queues[priority as usize].len()
    }

    pub(crate) fn has_capacity(&self, priority: Priority) -> bool {
        self.len(priority) < CAPACITY[priority as usize]
    }

    pub(crate) fn remove(&mut self, priority: Priority, test: impl Fn(&T) -> bool) {
        self.queues[priority as usize].retain(|item| !test(&item.value));
    }

    pub(crate) fn push(&mut self, priority: Priority, value: T, ready_at: Instant) -> bool {
        if !self.has_capacity(priority) {
            return false;
        }
        self.queues[priority as usize].push_back(Queued { value, ready_at });
        true
    }

    pub(crate) fn resume(&mut self, priority: Priority, value: T, ready_at: Instant) {
        // Only the actor resumes an item it popped. A blocked sealed packet
        // can temporarily hold one extra item while its queue fills again.
        self.queues[priority as usize].push_front(Queued { value, ready_at });
    }

    pub(crate) fn push_repair(&mut self, value: T, ready_at: Instant) -> bool {
        if !self.has_capacity(Priority::Video) {
            return false;
        }
        self.queues[Priority::Video as usize].push_front(Queued { value, ready_at });
        true
    }

    pub(crate) fn pop(
        &mut self,
        now: Instant,
        allow_bulk: bool,
        video_ready: bool,
    ) -> Option<(Priority, T, Instant)> {
        for priority in PRIORITIES {
            if priority == Priority::Bulk && !allow_bulk {
                return None;
            }
            let queue = &mut self.queues[priority as usize];
            if priority == Priority::Audio {
                while queue
                    .front()
                    .is_some_and(|item| now - item.ready_at >= AUDIO_TTL)
                {
                    queue.pop_front();
                }
            }
            if let Some(front) = queue.front() {
                // A video frame waiting for its tokens still takes precedence
                // over bulk. Input and feedback were checked first.
                if front.ready_at > now || priority == Priority::Video && !video_ready {
                    return None;
                }
                return queue
                    .pop_front()
                    .map(|item| (priority, item.value, item.ready_at));
            }
        }
        None
    }

    pub(crate) fn video_ready_at(&self) -> Option<Instant> {
        self.queues[Priority::Video as usize]
            .front()
            .map(|item| item.ready_at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_preempts_saturated_video_and_bulk_and_audio_expires() {
        let now = Instant::now();
        let mut mux = Mux::default();
        for _ in 0..CAPACITY[3] {
            assert!(mux.push(Priority::Video, "video", now));
        }
        assert!(!mux.push(Priority::Video, "overflow", now));
        assert!(mux.push(Priority::Bulk, "file", now));
        assert!(mux.push(Priority::Feedback, "ack", now));
        assert!(mux.push(Priority::Audio, "old", now - AUDIO_TTL));
        assert!(mux.push(Priority::Audio, "audio", now));
        assert!(mux.push(Priority::Input, "input", now));
        for expected in ["input", "ack", "audio"]
            .into_iter()
            .chain(["video"; CAPACITY[3]])
        {
            assert_eq!(mux.pop(now, false, true).unwrap().1, expected);
        }
        assert!(mux.pop(now, false, true).is_none());
        assert_eq!(mux.pop(now, true, true).unwrap().1, "file");
    }

    #[test]
    fn paced_video_leaves_room_for_input_but_does_not_allow_bulk_to_jump() {
        let now = Instant::now();
        let mut mux = Mux::default();
        let video_due = now + Duration::from_micros(200);
        assert!(mux.push(Priority::Video, "video", video_due));
        assert!(mux.push(Priority::Bulk, "file", now));
        assert!(mux.pop(now, true, true).is_none());
        assert!(mux.push(Priority::Input, "pointer", now));
        assert!(mux.push(Priority::Feedback, "ack", now));
        assert_eq!(mux.pop(video_due, true, false).unwrap().1, "pointer");
        assert_eq!(mux.pop(video_due, true, false).unwrap().1, "ack");
        assert!(mux.pop(video_due, true, false).is_none());
        assert_eq!(mux.pop(video_due, true, true).unwrap().1, "video");
    }
}
