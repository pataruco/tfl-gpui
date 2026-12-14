//! A plain 2-D vector for strand geometry, in ground metres or in pixels.
//!
//! Both planes point y down, like the screen, so the left of a direction `t` is
//! `(t.y, -t.x)`: east turns into north.

use std::ops::{Add, AddAssign, Mul, Neg, Sub};

use crate::{ScreenPx, WorldPx};

/// A 2-D vector or point with y pointing down.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec2 {
    /// Rightwards component.
    pub x: f64,
    /// Downwards component.
    pub y: f64,
}

impl Vec2 {
    /// The zero vector.
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    /// Creates a vector from its components.
    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// Returns the dot product.
    #[must_use]
    pub fn dot(self, other: Self) -> f64 {
        self.x * other.x + self.y * other.y
    }

    /// Returns the z component of the cross product: positive when `other` turns clockwise
    /// from `self` on a y-down screen.
    #[must_use]
    pub fn cross(self, other: Self) -> f64 {
        self.x * other.y - self.y * other.x
    }

    /// Returns the length.
    #[must_use]
    pub fn length(self) -> f64 {
        self.x.hypot(self.y)
    }

    /// Returns the vector turned a quarter to the left on a y-down screen: east becomes north.
    #[must_use]
    pub const fn perp_left(self) -> Self {
        Self::new(self.y, -self.x)
    }

    /// Returns the unit vector in the same direction, or `None` for the zero vector.
    #[must_use]
    pub fn normalize(self) -> Option<Self> {
        let length = self.length();
        (length > 0.0).then(|| self * length.recip())
    }

    /// Returns the unit vector in the same direction, or zero for the zero vector.
    #[must_use]
    pub fn unit_or_zero(self) -> Self {
        self.normalize().unwrap_or(Self::ZERO)
    }
}

impl Add for Vec2 {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl AddAssign for Vec2 {
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

impl Sub for Vec2 {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl Mul<f64> for Vec2 {
    type Output = Self;

    fn mul(self, rhs: f64) -> Self {
        Self::new(self.x * rhs, self.y * rhs)
    }
}

impl Neg for Vec2 {
    type Output = Self;

    fn neg(self) -> Self {
        Self::new(-self.x, -self.y)
    }
}

impl From<WorldPx> for Vec2 {
    fn from(p: WorldPx) -> Self {
        Self::new(p.x, p.y)
    }
}

impl From<ScreenPx> for Vec2 {
    fn from(p: ScreenPx) -> Self {
        Self::new(p.x, p.y)
    }
}
