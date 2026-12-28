use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LoopRange {
    pub start: u64,
    pub end: u64,
}

impl LoopRange {
    pub fn checked(
        start: u64,
        end: u64,
        duration: u64,
        clips: &[TrackClipSegment],
    ) -> Option<Self> {
        let valid = |ms| {
            clips.is_empty() || matches!(evaluate_clip_position(ms, clips), ClipAction::Continue)
        };
        (end <= duration && end.saturating_sub(start) >= 500 && valid(start) && valid(end - 1))
            .then_some(Self { start, end })
    }
}

pub(super) fn fade(deadline: Instant, now: Instant) -> f32 {
    (deadline.saturating_duration_since(now).as_secs_f32() / 3.0).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn d01_clip_edges_and_sleep() {
        let clips = [
            TrackClipSegment {
                start_ms: 1000,
                end_ms: 3000,
            },
            TrackClipSegment {
                start_ms: 6000,
                end_ms: 10000,
            },
        ];
        assert!(LoopRange::checked(1000, 3000, 10000, &clips).is_some());
        assert!(LoopRange::checked(2999, 7000, 10000, &clips).is_some());
        for (a, b) in [
            (3000, 7000),
            (1000, 4000),
            (6000, 6100),
            (7000, 6000),
            (7000, 11000),
        ] {
            assert!(LoopRange::checked(a, b, 10000, &clips).is_none());
        }
        let now = Instant::now();
        let end = now + Duration::from_secs(10);
        assert_eq!(fade(end, now), 1.0);
        assert_eq!(fade(end, end - Duration::from_millis(1500)), 0.5);
        assert_eq!(fade(end, end + Duration::from_secs(1)), 0.0);
    }
}
