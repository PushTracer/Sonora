use sonora_shared::{PlayMode, PlayableTrack, QueueSnapshot, TrackClipSegment};

#[derive(Debug, Clone)]
pub struct QueueRemoveOutcome {
    pub removed: bool,
    pub removed_was_current: bool,
    pub next_track: Option<PlayableTrack>,
}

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

    pub(crate) fn items(&self) -> &[PlayableTrack] {
        &self.items
    }

    pub fn order(&self) -> &[usize] {
        &self.order
    }

    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    pub fn mode(&self) -> PlayMode {
        self.mode
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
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

    /// Restores a previously persisted queue verbatim, preserving shuffle order and mode (L06).
    pub fn restore(
        &mut self,
        items: Vec<PlayableTrack>,
        play_order: Vec<usize>,
        cursor: Option<usize>,
        current_index: Option<usize>,
        mode: PlayMode,
    ) {
        self.mode = mode;
        self.items = items;
        let len = self.items.len();
        if len == 0 {
            self.order.clear();
            self.cursor = None;
            return;
        }

        let order_is_valid = if play_order.len() == len {
            let mut seen = vec![false; len];
            play_order.iter().all(|&idx| {
                if idx < len && !seen[idx] {
                    seen[idx] = true;
                    true
                } else {
                    false
                }
            })
        } else {
            false
        };

        self.order = if mode == PlayMode::Shuffle && order_is_valid {
            play_order
        } else {
            (0..len).collect()
        };

        let resolved_cursor = match (cursor, current_index) {
            (Some(c), Some(ci)) if c < len && self.order[c] == ci => Some(c),
            (_, Some(ci)) if ci < len => self.order.iter().position(|&idx| idx == ci),
            (Some(c), None) if c < len => Some(c),
            _ => Some(0),
        };
        self.cursor = resolved_cursor;
    }

    /// Reorders item at `from_index` to `to_index` (drag-and-drop), keeping the currently playing
    /// track active and preserving shuffle order when in Shuffle mode (L06).
    pub fn move_item(&mut self, from_index: usize, to_index: usize) -> bool {
        let len = self.items.len();
        if from_index >= len || to_index >= len || from_index == to_index {
            return false;
        }
        let remap = |idx: usize| -> usize {
            if idx == from_index {
                to_index
            } else if from_index < to_index && idx > from_index && idx <= to_index {
                idx - 1
            } else if from_index > to_index && idx >= to_index && idx < from_index {
                idx + 1
            } else {
                idx
            }
        };

        let prev_cur_item = self.current_item_index();
        let moved = self.items.remove(from_index);
        self.items.insert(to_index, moved);

        if self.mode == PlayMode::Shuffle {
            for idx in &mut self.order {
                *idx = remap(*idx);
            }
        } else {
            self.order = (0..len).collect();
            self.cursor = prev_cur_item.map(remap);
        }
        true
    }

    /// Inserts `track` to play immediately after the currently active track without interrupting it (L06).
    /// Returns the inserted index in `self.items`.
    pub fn insert_next(&mut self, track: PlayableTrack) -> usize {
        if self.items.is_empty() {
            self.items.push(track);
            self.order = vec![0];
            self.cursor = Some(0);
            return 0;
        }
        let Some(c) = self.cursor else {
            let idx = self.items.len();
            self.items.push(track);
            self.order.push(idx);
            self.cursor = Some(self.order.len() - 1);
            return idx;
        };
        let cur_item_idx = self.order[c];
        let insert_idx = cur_item_idx + 1;
        self.items.insert(insert_idx, track);
        for idx in &mut self.order {
            if *idx >= insert_idx {
                *idx += 1;
            }
        }
        self.order.insert(c + 1, insert_idx);
        insert_idx
    }

    /// Removes the item at `item_index`, updating `order` and `cursor` without breaking shuffle or
    /// current playback unless the current item itself was removed (L06).
    pub fn remove_item(&mut self, item_index: usize) -> QueueRemoveOutcome {
        if item_index >= self.items.len() {
            return QueueRemoveOutcome {
                removed: false,
                removed_was_current: false,
                next_track: None,
            };
        }
        let old_cur_item = self.current_item_index();
        let was_current = old_cur_item == Some(item_index);
        self.items.remove(item_index);

        let ord_pos = self.order.iter().position(|&idx| idx == item_index);
        if let Some(pos) = ord_pos {
            self.order.remove(pos);
        }
        for idx in &mut self.order {
            if *idx > item_index {
                *idx -= 1;
            }
        }

        if self.items.is_empty() {
            self.cursor = None;
        } else if !was_current {
            if let (Some(cur_c), Some(rem_pos)) = (self.cursor, ord_pos) {
                if rem_pos < cur_c {
                    self.cursor = Some(cur_c - 1);
                }
            }
        } else {
            let rem_pos = ord_pos.unwrap_or(0);
            if rem_pos < self.order.len() {
                self.cursor = Some(rem_pos);
            } else if matches!(self.mode, PlayMode::RepeatAll | PlayMode::Shuffle) {
                self.cursor = Some(0);
            } else {
                self.cursor = None;
            }
        }

        QueueRemoveOutcome {
            removed: true,
            removed_was_current: was_current,
            next_track: if was_current {
                self.current().cloned()
            } else {
                None
            },
        }
    }

    /// Clears all items from the queue while preserving the selected `PlayMode` (L06).
    pub fn clear(&mut self) {
        self.items.clear();
        self.order.clear();
        self.cursor = None;
    }

    /// Updates clip segments on matching queued tracks so persisted state stays accurate.
    pub fn update_track_clips(&mut self, bvid: &str, cid: i64, segments: &[TrackClipSegment]) {
        for item in &mut self.items {
            if item.bvid == bvid && (cid == 0 || item.cid == 0 || item.cid == cid) {
                item.clip_segments = segments.to_vec();
            }
        }
    }

    /// Syncs the resolved `cid` and `clip_segments` of the currently playing item back into the queue.
    pub fn sync_current_track_identity(&mut self, track: &PlayableTrack) {
        if let Some(idx) = self.current_item_index() {
            if let Some(item) = self.items.get_mut(idx) {
                if item.bvid == track.bvid {
                    if item.cid <= 0 && track.cid > 0 {
                        item.cid = track.cid;
                        item.part_title.clone_from(&track.part_title);
                        item.duration_sec = track.duration_sec;
                    }
                    if item.cid == track.cid || track.cid == 0 {
                        item.clip_segments = track.clip_segments.clone();
                    }
                }
            }
        }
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
        } else if matches!(
            self.mode,
            PlayMode::RepeatAll | PlayMode::Shuffle | PlayMode::RepeatOne
        ) {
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
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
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

    #[test]
    fn l06_queue_reorder_insert_next_remove_clear_and_manual_jump_in_shuffle_and_repeat_one() {
        let mut q = PlaybackQueue::default();
        q.replace(vec![mk_track(1), mk_track(2), mk_track(3), mk_track(4)], 1);
        assert_eq!(q.current().unwrap().aid, 2);

        // 1. Reorder in Sequential mode: move item 3 (aid=4) before item 1 (aid=2) -> [1, 4, 2, 3].
        assert!(q.move_item(3, 1));
        assert_eq!(q.current().unwrap().aid, 2);
        assert_eq!(q.current_item_index(), Some(2));
        assert_eq!(q.peek_next().unwrap().aid, 3);

        // 2. Insert next in Sequential mode: inserts right after current (aid=2), doesn't interrupt.
        let inserted_at = q.insert_next(mk_track(99));
        assert_eq!(inserted_at, 3);
        assert_eq!(q.current().unwrap().aid, 2);
        assert_eq!(q.peek_next().unwrap().aid, 99);

        // 3. RepeatOne mode: auto-advance repeats current, manual jump/next/prev work cleanly!
        q.set_mode(PlayMode::RepeatOne);
        assert_eq!(q.advance_next(false).unwrap().aid, 2);
        assert_eq!(q.jump_to_item(0).unwrap().aid, 1);
        assert_eq!(q.mode(), PlayMode::RepeatOne);
        assert_eq!(q.advance_next(false).unwrap().aid, 1);
        assert_eq!(q.advance_next(true).unwrap().aid, 4);
        assert_eq!(q.advance_prev().unwrap().aid, 1);
        // Wrapping Prev from index 0 in RepeatOne goes to last item instead of getting stuck.
        assert_eq!(q.advance_prev().unwrap().aid, 3);

        // 4. Shuffle mode: restore a deterministic shuffle order, test manual jump + insert_next + reorder + remove.
        let saved_items = vec![mk_track(10), mk_track(20), mk_track(30), mk_track(40)];
        let saved_order = vec![2, 0, 3, 1];
        q.restore(
            saved_items,
            saved_order.clone(),
            Some(0),
            Some(2),
            PlayMode::Shuffle,
        );
        assert_eq!(q.mode(), PlayMode::Shuffle);
        assert_eq!(q.order(), saved_order.as_slice());
        assert_eq!(q.current().unwrap().aid, 30);

        // Manual jump to item 3 (aid=40) must NOT scramble shuffle order or exit Shuffle!
        assert_eq!(q.jump_to_item(3).unwrap().aid, 40);
        assert_eq!(q.mode(), PlayMode::Shuffle);
        assert_eq!(q.order(), saved_order.as_slice());
        assert_eq!(q.cursor(), Some(2));
        assert_eq!(q.peek_next().unwrap().aid, 20); // order[3] == 1 -> aid=20

        // Insert next in Shuffle places track immediately next in playback order.
        q.insert_next(mk_track(77));
        assert_eq!(q.current().unwrap().aid, 40);
        assert_eq!(q.peek_next().unwrap().aid, 77);

        // Reordering items in Shuffle keeps current track and remaps shuffle order cleanly.
        assert!(q.move_item(0, 4));
        assert_eq!(q.current().unwrap().aid, 40);
        assert_eq!(q.peek_next().unwrap().aid, 77);

        // Removing a non-current item does not interrupt current.
        let non_cur_idx = if q.current_item_index() == Some(0) {
            1
        } else {
            0
        };
        let non_cur = q.remove_item(non_cur_idx);
        assert!(non_cur.removed);
        assert!(!non_cur.removed_was_current);
        assert_eq!(q.current().unwrap().aid, 40);

        // Removing current advances to the queued next track (aid=77).
        let cur_idx = q.current_item_index().unwrap();
        let rem_cur = q.remove_item(cur_idx);
        assert!(rem_cur.removed);
        assert!(rem_cur.removed_was_current);
        assert_eq!(rem_cur.next_track.unwrap().aid, 77);

        // Clearing queue empties items/order/cursor while preserving mode.
        q.clear();
        assert!(q.is_empty());
        assert_eq!(q.current_item_index(), None);
        assert_eq!(q.mode(), PlayMode::Shuffle);
    }
}
