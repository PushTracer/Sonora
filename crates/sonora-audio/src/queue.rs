use sonora_shared::{PlayMode, PlayableTrack, QueueSnapshot};

#[derive(Debug, Default)]
pub struct PlaybackQueue {
    items: Vec<PlayableTrack>,
    order: Vec<usize>,
    cursor: Option<usize>,
    mode: PlayMode,
}

impl PlaybackQueue {
    pub fn snapshot(&self) -> QueueSnapshot {
        QueueSnapshot {
            items: self.items.clone(),
            current_index: self.current_item_index(),
            mode: self.mode,
        }
    }

    pub fn mode(&self) -> PlayMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: PlayMode) {
        if self.mode == mode {
            return;
        }
        let current_item = self.current_item_index();
        self.mode = mode;
        self.rebuild_order(current_item);
    }

    pub fn replace(&mut self, items: Vec<PlayableTrack>, start_index: usize) {
        self.items = items;
        if self.items.is_empty() {
            self.order.clear();
            self.cursor = None;
            return;
        }
        let clamped = start_index.min(self.items.len() - 1);
        self.rebuild_order(Some(clamped));
    }

    pub fn set_single(&mut self, track: PlayableTrack) {
        self.replace(vec![track], 0);
    }

    pub fn jump_to_item(&mut self, item_index: usize) -> Option<PlayableTrack> {
        if item_index >= self.items.len() {
            return None;
        }
        if let Some(pos) = self.order.iter().position(|&i| i == item_index) {
            self.cursor = Some(pos);
            return self.items.get(item_index).cloned();
        }
        None
    }

    pub fn current_item_index(&self) -> Option<usize> {
        let c = self.cursor?;
        self.order.get(c).copied()
    }

    pub fn current(&self) -> Option<&PlayableTrack> {
        let idx = self.current_item_index()?;
        self.items.get(idx)
    }

    pub fn peek_next(&self) -> Option<PlayableTrack> {
        if self.items.is_empty() {
            return None;
        }
        let c = self.cursor?;
        let next_pos = match self.mode {
            PlayMode::RepeatOne => c,
            PlayMode::Sequential => {
                if c + 1 < self.order.len() {
                    c + 1
                } else {
                    return None;
                }
            }
            PlayMode::RepeatAll | PlayMode::Shuffle => (c + 1) % self.order.len(),
        };
        self.order
            .get(next_pos)
            .and_then(|&idx| self.items.get(idx))
            .cloned()
    }

    pub fn advance_next(&mut self, manual: bool) -> Option<PlayableTrack> {
        if self.items.is_empty() {
            return None;
        }
        let c = self.cursor?;
        let next_pos = match (self.mode, manual) {
            (PlayMode::RepeatOne, false) => c,
            (PlayMode::Sequential, _) => {
                if c + 1 < self.order.len() {
                    c + 1
                } else {
                    return None;
                }
            }
            _ => (c + 1) % self.order.len(),
        };
        self.cursor = Some(next_pos);
        self.current().cloned()
    }

    pub fn advance_prev(&mut self) -> Option<PlayableTrack> {
        if self.items.is_empty() {
            return None;
        }
        let c = self.cursor?;
        let prev_pos = if c > 0 {
            c - 1
        } else if matches!(self.mode, PlayMode::RepeatAll | PlayMode::Shuffle) {
            self.order.len() - 1
        } else {
            0
        };
        self.cursor = Some(prev_pos);
        self.current().cloned()
    }

    fn rebuild_order(&mut self, current_item: Option<usize>) {
        let len = self.items.len();
        self.order = (0..len).collect();
        if len == 0 {
            self.cursor = None;
            return;
        }

        if self.mode == PlayMode::Shuffle && len > 1 {
            // Deterministic LCG Fisher-Yates shuffle seeded from monotonic clock.
            let mut seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64;
            for i in (1..len).rev() {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                let j = ((seed >> 33) as usize) % (i + 1);
                self.order.swap(i, j);
            }
            if let Some(cur) = current_item {
                if let Some(pos) = self.order.iter().position(|&idx| idx == cur) {
                    self.order.swap(0, pos);
                }
                self.cursor = Some(0);
                return;
            }
        }

        self.cursor = current_item.map(|i| i.min(len - 1)).or(Some(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_track(n: usize) -> PlayableTrack {
        PlayableTrack {
            bvid: format!("BV1TEST000{n}"),
            aid: n as i64,
            cid: (100 + n) as i64,
            title: format!("Track {n}"),
            part_title: None,
            owner_name: "Artist".into(),
            cover_url: String::new(),
            cover_hash: None,
            duration_sec: 180,
            clip_segments: Vec::new(),
        }
    }

    #[test]
    fn queue_handles_all_four_play_modes() {
        let mut q = PlaybackQueue::default();
        q.replace(vec![mk_track(1), mk_track(2), mk_track(3)], 0);

        assert_eq!(q.advance_next(false).unwrap().aid, 2);
        assert_eq!(q.advance_next(false).unwrap().aid, 3);
        assert!(q.advance_next(false).is_none());

        q.set_mode(PlayMode::RepeatAll);
        assert_eq!(q.advance_next(false).unwrap().aid, 1);
        assert_eq!(q.advance_prev().unwrap().aid, 3);

        q.set_mode(PlayMode::RepeatOne);
        assert_eq!(q.advance_next(false).unwrap().aid, 3);
        assert_eq!(q.advance_next(true).unwrap().aid, 1);

        q.set_mode(PlayMode::Shuffle);
        assert_eq!(q.current().unwrap().aid, 1);
        assert!(q.peek_next().is_some());
    }
}
