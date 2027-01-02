use glam::DVec2;

pub trait FallibleVec2Operations: Sized {
	/// Returns the angle of rotation (in radians) from `self` to `rhs` in the range `[-π, +π]` if both vectors are not zero.
	///
	/// See [`angle_to()`][DVec2::angle_to]
	#[must_use]
	fn try_angle_to(self, rhs: Self) -> Option<f64>;

	/// Returns the vector projection of `self` onto `rhs` if `rhs` is not zero length.
	///
	/// See [`project_onto()`][DVec2::project_onto]
	#[must_use]
	fn try_project_onto(self, rhs: Self) -> Option<Self>;

	/// Returns `true` if the vector is not the zero vector (also rejects NaN).
	#[must_use]
	fn is_non_zero(&self) -> bool;
}

impl FallibleVec2Operations for DVec2 {
	#[inline]
	fn try_angle_to(self, rhs: Self) -> Option<f64> {
		// Unlike the arccosine `angle_to()` uses, this stays precise for vectors that point almost the same way
		let (sine, cosine) = (self.perp_dot(rhs), self.dot(rhs));
		(self.is_non_zero() && rhs.is_non_zero() && sine.is_finite() && cosine.is_finite()).then(|| sine.atan2(cosine))
	}

	#[inline]
	fn try_project_onto(self, rhs: Self) -> Option<Self> {
		let other_len_sq_rcp = rhs.dot(rhs).recip();
		other_len_sq_rcp.is_finite().then(|| rhs * (self.dot(rhs) * other_len_sq_rcp)).filter(|result| result.is_finite())
	}

	#[inline]
	fn is_non_zero(&self) -> bool {
		self.is_finite() && self.length_squared() > 0.
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn vectors_that_point_the_same_way_have_no_angle_between_them() {
		for degrees in 0..360 {
			let direction = DVec2::from_angle((degrees as f64).to_radians());
			let angle = (120. * direction).try_angle_to(77.3 * direction).unwrap();
			assert!(angle.abs() < 1e-14, "{angle} at {degrees}°");
		}
	}
}
