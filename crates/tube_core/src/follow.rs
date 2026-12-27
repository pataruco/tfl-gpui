//! Following one train (M13): which train it is from poll to poll, and how the map moves to
//! keep it in the middle.
//!
//! [`Follow`] carries the followed train from one train list to the next, and [`Chase`] turns
//! "the train is this far from the middle" into map movements: an ease at the start and after a
//! jump, then a lock. Neither knows about windows, so both are tested with plain numbers.

use jiff::Timestamp;

use crate::{ScreenPx, Train, match_trains};

/// How many successful polls in a row may lack the followed train before it's given up. Polls
/// are 30 s apart, so a train TfL drops for a moment has about a minute and a half to return.
pub const FOLLOW_MAX_MISSES: u32 = 3;

/// How long the map takes to bring the train to the middle, in seconds: quick, but slow enough
/// to see which way the map went.
pub const CHASE_EASE_S: f64 = 0.4;

/// A train that moves further than this between two steps, in pixels, has jumped, and the map
/// eases after it. The fastest trains move one or two pixels per animation frame at the closest zoom.
pub const CHASE_JUMP_PX: f64 = 16.0;

/// The shortest distance the map moves, in pixels. Every move redraws the streets, lines and
/// names, so smaller ones wait until they add up.
const CHASE_MIN_STEP_PX: f64 = 1.0;

/// The most time one step may count for, in seconds. After a stall the ease then goes on from
/// where it was instead of finishing in one leap.
const CHASE_MAX_STEP_S: f64 = 0.1;

/// The train being followed, carried from poll to poll.
#[derive(Debug, Clone, PartialEq)]
pub struct Follow {
    train: Train,
    index: Option<usize>,
    misses: u32,
}

impl Follow {
    /// Follows `train`, which is at `index` in the current train list.
    #[must_use]
    pub fn new(index: usize, train: Train) -> Self {
        Self {
            train,
            index: Some(index),
            misses: 0,
        }
    }

    /// Returns the train as it was last seen.
    #[must_use]
    pub fn train(&self) -> &Train {
        &self.train
    }

    /// Returns the train's place in the current train list, or `None` while it's missing.
    #[must_use]
    pub fn index(&self) -> Option<usize> {
        self.index
    }

    /// Finds the train in `new`, the list from a successful poll. `pairs` are the (old, new)
    /// pairs [`match_trains`] made between the previous list and `new`.
    ///
    /// A train without a pair is looked for among the trains in `new` that continue no other.
    /// Returns `false` once it has been missing for [`FOLLOW_MAX_MISSES`] polls in a row: stop
    /// following it.
    #[must_use]
    pub fn poll(&mut self, new: &[Train], pairs: &[(usize, usize)]) -> bool {
        let paired = self
            .index
            .and_then(|old| pairs.iter().find(|&&(o, _)| o == old))
            .map(|&(_, n)| n);
        self.index = paired.or_else(|| self.find_unpaired(new, pairs));
        if let Some(train) = self.index.and_then(|i| new.get(i)) {
            self.train = train.clone();
            self.misses = 0;
        } else {
            self.misses += 1;
        }
        self.misses < FOLLOW_MAX_MISSES
    }

    /// The train's place in `new` among the trains no pair in `pairs` uses.
    fn find_unpaired(&self, new: &[Train], pairs: &[(usize, usize)]) -> Option<usize> {
        (0..new.len())
            .filter(|n| pairs.iter().all(|(_, paired)| paired != n))
            .find(|&n| {
                !match_trains(
                    std::slice::from_ref(&self.train),
                    std::slice::from_ref(&new[n]),
                )
                .is_empty()
            })
    }
}

/// Keeps a train in the middle of the map: says how far to move the map at each step.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chase {
    /// `None` before the first step and while there's nothing to chase.
    ease: Option<Ease>,
}

/// One ease towards the middle. Once its time is up the train is locked there.
#[derive(Debug, Clone, PartialEq)]
struct Ease {
    /// How far the train was from the middle when the ease began.
    from: ScreenPx,
    elapsed_s: f64,
    stepped_at: Timestamp,
}

impl Ease {
    fn new(from: ScreenPx, now: Timestamp) -> Self {
        Self {
            from,
            elapsed_s: 0.0,
            stepped_at: now,
        }
    }

    /// How far from the middle the train should be now: all of `from` at first, then ever less
    /// (a cubic ease-out), and nothing from [`CHASE_EASE_S`] on.
    fn left(&self) -> ScreenPx {
        let share = (1.0 - self.elapsed_s / CHASE_EASE_S).max(0.0).powi(3);
        ScreenPx {
            x: self.from.x * share,
            y: self.from.y * share,
        }
    }
}

impl Chase {
    /// Leaves the map where it is: the train's place isn't known, or nobody is looking. The
    /// next [`Chase::step`] starts a new ease.
    pub fn hold(&mut self) {
        self.ease = None;
    }

    /// Takes how far the train is from the middle of the map at `now` (`offset`, positive right
    /// and down) and returns how far to move the map for [`crate::Viewport::pan_by`], or `None`
    /// to leave it.
    ///
    /// Moves are whole pixels and only happen once the map is at least a pixel off on either
    /// axis, so a slow train doesn't redraw the map on every frame. The caller must make every
    /// move it's given.
    #[must_use]
    pub fn step(&mut self, offset: ScreenPx, now: Timestamp) -> Option<(f64, f64)> {
        let ease = self.ease.get_or_insert_with(|| Ease::new(offset, now));
        let expected = ease.left();
        if (offset.x - expected.x).hypot(offset.y - expected.y) > CHASE_JUMP_PX {
            ease.from = offset;
            ease.elapsed_s = 0.0;
        }
        // The clock can be set back, hence the lower limit.
        let since = now.duration_since(ease.stepped_at).as_secs_f64();
        ease.elapsed_s += since.clamp(0.0, CHASE_MAX_STEP_S);
        ease.stepped_at = now;
        let left = ease.left();
        let (dx, dy) = (left.x - offset.x, left.y - offset.y);
        // Rounding both axes when either is due leaves at most half a pixel, so the map never
        // flips back and forth, and a diagonal train doesn't redraw it once per axis.
        (dx.abs().max(dy.abs()) >= CHASE_MIN_STEP_PX).then(|| (dx.round(), dy.round()))
    }
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;

    use super::*;
    use crate::{Line, Location};

    /// The animation's frame time, in milliseconds.
    const FRAME_MS: i64 = 33;

    fn at(ms: i64) -> Timestamp {
        let start: Timestamp = "2026-12-01T12:00:00Z".parse().expect("valid timestamp");
        start + SignedDuration::from_millis(ms)
    }

    fn train(vehicle_id: &str, prediction_ids: &[&str]) -> Train {
        Train {
            line: Line::Victoria,
            vehicle_id: vehicle_id.to_owned(),
            destination: None,
            location: Location::Unknown,
            prediction_ids: prediction_ids.iter().map(|&id| id.to_owned()).collect(),
            timeline: Vec::new(),
        }
    }

    /// Polls `follow` as the app does: pairs `old` with `new` first.
    fn poll(follow: &mut Follow, old: &[Train], new: &[Train]) -> bool {
        follow.poll(new, &match_trains(old, new))
    }

    #[test]
    fn followed_train_is_carried_to_its_new_place_in_the_list() {
        let old = [train("1", &["a"]), train("2", &["b", "c"])];
        let new = [
            train("2 later", &["c"]),
            train("3", &["d"]),
            train("1", &["a"]),
        ];
        let mut follow = Follow::new(1, old[1].clone());
        assert!(poll(&mut follow, &old, &new));
        assert_eq!(follow.index(), Some(0));
        assert_eq!(follow.train().vehicle_id, "2 later");
    }

    #[test]
    fn missing_train_is_kept_and_found_again() {
        let old = [train("1", &["a"]), train("2", &["b"])];
        let without = [train("1", &["a"])];
        let mut follow = Follow::new(1, old[1].clone());
        assert!(poll(&mut follow, &old, &without));
        assert_eq!(follow.index(), None);
        assert_eq!(follow.train(), &old[1]);
        // Back two polls later, at another place in the list.
        assert!(poll(&mut follow, &without, &without));
        let back = [train("0", &["z"]), train("1", &["a"]), train("2", &["b"])];
        assert!(poll(&mut follow, &without, &back));
        assert_eq!(follow.index(), Some(2));
        // The count starts again: two more misses don't end it.
        assert!(poll(&mut follow, &back, &without));
        assert!(poll(&mut follow, &without, &without));
    }

    #[test]
    fn missing_train_is_given_up_after_three_polls() {
        let old = [train("1", &["a"])];
        let mut follow = Follow::new(0, old[0].clone());
        assert!(poll(&mut follow, &old, &[]));
        assert!(poll(&mut follow, &[], &[]));
        assert!(!poll(&mut follow, &[], &[]));
    }

    #[test]
    fn missing_train_never_takes_a_train_that_continues_another() {
        let lost = train("1", &["a"]);
        let mut follow = Follow::new(0, lost.clone());
        assert!(poll(&mut follow, &[lost], &[]));
        // The new train shares an id with both, but it already continues the other one.
        let other = [train("2", &["a", "b"])];
        assert!(poll(&mut follow, &other, &other));
        assert_eq!(follow.index(), None);
    }

    /// Steps `chase` once and moves the train by what it says, as panning the map does.
    fn step(chase: &mut Chase, offset: &mut ScreenPx, ms: i64) -> bool {
        let moved = chase.step(*offset, at(ms));
        if let Some((dx, dy)) = moved {
            assert!(dx.fract() == 0.0 && dy.fract() == 0.0, "whole pixels");
            assert!(dx.abs().max(dy.abs()) >= 1.0, "at least one pixel");
            offset.x += dx;
            offset.y += dy;
        }
        moved.is_some()
    }

    /// Steps every frame from `from` to `to` (ms), returning how far off the train was after each.
    fn run(chase: &mut Chase, offset: &mut ScreenPx, from: i64, to: i64) -> Vec<f64> {
        let mut distances = Vec::new();
        let mut ms = from;
        while ms <= to {
            step(chase, offset, ms);
            distances.push(offset.x.hypot(offset.y));
            ms += FRAME_MS;
        }
        distances
    }

    #[test]
    fn chase_eases_to_the_middle_then_rests() {
        let mut chase = Chase::default();
        let mut offset = ScreenPx {
            x: 300.0,
            y: -200.0,
        };
        let distances = run(&mut chase, &mut offset, 0, 200);
        assert!(distances[0] > 360.0, "starts from where it is");
        assert!(distances.windows(2).all(|d| d[1] < d[0]), "{distances:?}");
        assert!(distances.last().is_some_and(|&d| d > 10.0), "still easing");
        run(&mut chase, &mut offset, 200 + FRAME_MS, 500);
        assert!(
            offset.x.abs() < 1.0 && offset.y.abs() < 1.0,
            "arrived: {offset:?}"
        );
        assert!(!step(&mut chase, &mut offset, 600), "nothing left to move");
    }

    #[test]
    fn locked_chase_moves_only_when_a_pixel_is_due() {
        let mut chase = Chase::default();
        let mut offset = ScreenPx { x: 0.0, y: 0.0 };
        run(&mut chase, &mut offset, 0, 500);
        // A quarter of a pixel a frame on both axes: one move every four frames, not each frame.
        let mut moves = 0;
        for frame in 1..=100 {
            offset.x += 0.25;
            offset.y += 0.25;
            moves += u32::from(step(&mut chase, &mut offset, 500 + frame * FRAME_MS));
            assert!(offset.x.abs() < 1.0 && offset.y.abs() < 1.0, "{offset:?}");
        }
        assert_eq!(moves, 25);
    }

    #[test]
    fn half_a_pixel_off_never_flips_back_and_forth() {
        let mut chase = Chase::default();
        let mut offset = ScreenPx { x: 0.0, y: 0.0 };
        run(&mut chase, &mut offset, 0, 500);
        offset = ScreenPx { x: 1.5, y: 0.5 };
        assert!(step(&mut chase, &mut offset, 550));
        assert!(!step(&mut chase, &mut offset, 600), "{offset:?}");
    }

    #[test]
    fn jump_is_eased_and_a_small_move_is_not() {
        let mut chase = Chase::default();
        let mut offset = ScreenPx { x: 0.0, y: 0.0 };
        run(&mut chase, &mut offset, 0, 500);
        offset.x = CHASE_JUMP_PX - 1.0;
        step(&mut chase, &mut offset, 533);
        assert!(offset.x.abs() < 1.0, "locked on: {offset:?}");
        offset.x = 400.0;
        step(&mut chase, &mut offset, 566);
        assert!(offset.x > 200.0 && offset.x < 400.0, "eases: {offset:?}");
        run(&mut chase, &mut offset, 599, 1100);
        assert!(offset.x.abs() < 1.0, "arrives: {offset:?}");
    }

    #[test]
    fn held_or_stalled_chase_eases_instead_of_leaping() {
        let mut chase = Chase::default();
        let mut offset = ScreenPx { x: 0.0, y: 0.0 };
        run(&mut chase, &mut offset, 0, 500);
        // Held for a minute: the train is found elsewhere, and the ease starts from there.
        chase.hold();
        offset.x = 300.0;
        assert!(!step(&mut chase, &mut offset, 60_000));
        assert!(step(&mut chase, &mut offset, 60_033));
        assert!(offset.x > 150.0, "{offset:?}");
        run(&mut chase, &mut offset, 60_066, 60_600);
        // An hour between two steps without a hold (the Mac slept) counts as one long step.
        offset.x = 300.0;
        step(&mut chase, &mut offset, 3_660_000);
        assert!(offset.x > 100.0, "{offset:?}");
    }

    #[test]
    fn clock_set_back_does_not_undo_the_ease() {
        let mut chase = Chase::default();
        let mut offset = ScreenPx { x: 100.0, y: 0.0 };
        run(&mut chase, &mut offset, 1000, 1100);
        let before = offset;
        step(&mut chase, &mut offset, 0);
        assert!((offset.x - before.x).abs() < 1.0);
        run(&mut chase, &mut offset, FRAME_MS, 500);
        assert!(offset.x.abs() < 1.0);
    }
}
