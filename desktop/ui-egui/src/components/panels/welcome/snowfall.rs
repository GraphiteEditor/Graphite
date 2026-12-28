use crate::theme::{COLOR_4_DIMGRAY, COLOR_F_WHITE};
use chrono::Local;
use egui::{Color32, Pos2, Rangef, Rect, Ui, Vec2, lerp, pos2, vec2};
use std::f64::consts::TAU;
use std::hash::{BuildHasher, RandomState};

const FLAKES: usize = 55;
const DEPTH_EXPONENT: f32 = 1.7;
const SWAY_RATE: f32 = 0.5;
const SWAY_RATE_RANDOM: f32 = 0.9;

const FLAKE_SIZE: f32 = 12.;
const RADIUS: f32 = 1.2;
const RADIUS_DEPTH: f32 = 3.4;
const COLOR_STEPS: f32 = 11.;
const FALL_DISTANCE: f32 = 1600.;
const FALL_SPEED: f32 = 7.;
const FALL_SPEED_DEPTH: f32 = 17.;
const SWAY_DISTANCE: f32 = 7.;
const SWAY_DISTANCE_DEPTH: f32 = 13.;
const MENU_HALF_WIDTH: f32 = 112.;
const MENU_TOP: f32 = 18.;
const MENU_BOTTOM: f32 = 138.;
const MENU_FADE: f32 = 48.;
const MENU_OPACITY: f32 = 0.25;

#[derive(Clone, Debug)]
pub(crate) struct SnowfallStyle {
	pub flake_size: f32,
	pub radius: Rangef,
	pub far: Color32,
	pub near: Color32,
	pub color_steps: f32,
	pub fall_distance: f32,
	pub fall_speed: Rangef,
	pub sway_distance: Rangef,
	pub menu: Rect,
	pub menu_fade: f32,
	pub menu_opacity: f32,
}

pub(super) fn style() -> SnowfallStyle {
	SnowfallStyle {
		flake_size: FLAKE_SIZE,
		radius: Rangef::new(RADIUS, RADIUS + RADIUS_DEPTH),
		far: COLOR_4_DIMGRAY,
		near: COLOR_F_WHITE,
		color_steps: COLOR_STEPS,
		fall_distance: FALL_DISTANCE,
		fall_speed: Rangef::new(FALL_SPEED, FALL_SPEED + FALL_SPEED_DEPTH),
		sway_distance: Rangef::new(SWAY_DISTANCE, SWAY_DISTANCE + SWAY_DISTANCE_DEPTH),
		menu: Rect::from_min_max(pos2(-MENU_HALF_WIDTH, MENU_TOP), pos2(MENU_HALF_WIDTH, MENU_BOTTOM)),
		menu_fade: MENU_FADE,
		menu_opacity: MENU_OPACITY,
	}
}

impl SnowfallStyle {
	fn opacity(&self, rect: Rect, point: Pos2) -> f32 {
		let menu = self.menu.translate(rect.center().to_vec2());
		let inside = |at: f32, range: Rangef| ((at - range.min).min(range.max - at) / self.menu_fade + 1.).clamp(0., 1.);
		lerp(1.0..=self.menu_opacity, inside(point.x, menu.x_range()) * inside(point.y, menu.y_range()))
	}
}

#[derive(Clone, Copy, Debug)]
struct Snowflake {
	position: f32,
	depth: f32,
	fall_phase: f32,
	sway_phase: f32,
	sway_rate: f32,
}

impl Snowflake {
	fn center(&self, rect: Rect, time: f64, style: &SnowfallStyle) -> Pos2 {
		let size = style.flake_size;
		let fall_duration = f64::from((style.fall_distance + size) / lerp(style.fall_speed, self.depth));
		let fall = (time / fall_duration + f64::from(self.fall_phase)).rem_euclid(1.) as f32 * (style.fall_distance.max(rect.height()) + size);
		let sway_distance = lerp(style.sway_distance, self.depth) / self.sway_rate;
		let sway = -sway_distance * (f64::from(self.sway_rate) * time + TAU * f64::from(self.sway_phase)).cos() as f32;
		rect.left_top() + vec2(self.position * rect.width() + sway, fall - size) + Vec2::splat(size / 2.)
	}

	fn color(&self, style: &SnowfallStyle) -> Color32 {
		style.far.lerp_to_gamma(style.near, (self.depth * style.color_steps).round() / style.color_steps)
	}
}

#[derive(Clone, Debug)]
pub(super) struct Snowfall {
	flakes: Vec<Snowflake>,
}

impl Snowfall {
	pub(super) fn new() -> Self {
		let now = Local::now();
		let random = || (RandomState::new().hash_one(now) >> 40) as f32 / (1_u64 << 24) as f32;
		let flakes = (0..FLAKES)
			.map(|_| Snowflake {
				position: random(),
				depth: random().powf(DEPTH_EXPONENT),
				fall_phase: random(),
				sway_phase: random(),
				sway_rate: SWAY_RATE + SWAY_RATE_RANDOM * random(),
			})
			.collect();
		Self { flakes }
	}

	pub(super) fn show(&self, ui: &Ui, rect: Rect, style: &SnowfallStyle) {
		let time = ui.input(|input| input.time);
		let painter = ui.painter().with_clip_rect(rect);
		for flake in &self.flakes {
			let center = flake.center(rect, time, style);
			painter.circle_filled(center, lerp(style.radius, flake.depth), flake.color(style).gamma_multiply(style.opacity(rect, center)));
		}
		// The whole window is redrawn for each step, which is wasted while it may be covered by another
		if ui.input(|input| input.focused) {
			ui.ctx().request_repaint();
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::theme::COLOR_A_SOFTGRAY;
	use egui::Shape;
	use std::f64::consts::PI;

	const PANEL: Rect = Rect::from_min_max(pos2(0., 0.), pos2(800., 600.));

	fn flake(position: f32, depth: f32, fall_phase: f32, sway_phase: f32) -> Snowflake {
		Snowflake {
			position,
			depth,
			fall_phase,
			sway_phase,
			sway_rate: 1.,
		}
	}

	#[test]
	fn a_flake_behind_the_menu_is_dimmed_to_25_percent() {
		let snowfall = Snowfall {
			flakes: vec![flake(0.5, 1., 0.25, 0.25), flake(0.05, 1., 0.25, 0.25)],
		};
		let ctx = egui::Context::default();
		let input = egui::RawInput { time: Some(0.), ..Default::default() };
		let mut output = ctx.run_ui(input, |ui| snowfall.show(ui, PANEL, &style()));
		output.textures_delta.clear();
		let fills: Vec<Color32> = output
			.shapes
			.iter()
			.filter_map(|clipped| match &clipped.shape {
				Shape::Circle(circle) => Some(circle.fill),
				_ => None,
			})
			.collect();
		assert_eq!(fills, [COLOR_F_WHITE.gamma_multiply(MENU_OPACITY), COLOR_F_WHITE]);
	}

	#[test]
	fn snow_falls_only_while_the_window_is_focused() {
		let keeps_repainting = |focused| {
			let snowfall = Snowfall { flakes: vec![flake(0.5, 1., 0., 0.)] };
			let ctx = egui::Context::default();
			for _ in 0..5 {
				let input = egui::RawInput { focused, ..Default::default() };
				ctx.run_ui(input, |ui| snowfall.show(ui, PANEL, &style())).textures_delta.clear();
			}
			ctx.has_requested_repaint()
		};
		assert!(keeps_repainting(true));
		assert!(!keeps_repainting(false));
	}

	#[test]
	fn a_flake_takes_the_palette_gray_nearest_its_depth() {
		let gray = |depth| flake(0., depth, 0., 0.).color(&style());
		assert_eq!(gray(0.), COLOR_4_DIMGRAY);
		assert_eq!(gray(0.04), COLOR_4_DIMGRAY);
		assert_eq!(gray(0.5), COLOR_A_SOFTGRAY);
		assert_eq!(gray(1.), COLOR_F_WHITE);
	}

	#[test]
	fn a_flake_starts_at_its_phases_and_falls_and_sways_at_its_depths_pace() {
		let style = style();
		let center = |depth, fall_phase, sway_phase, time| flake(0.5, depth, fall_phase, sway_phase).center(PANEL, time, &style);
		let moved = |depth| center(depth, 0., 0., PI) - center(depth, 0., 0., 0.);
		let (far, near) = (moved(0.), moved(1.));
		assert!((near.y / far.y - (FALL_SPEED + FALL_SPEED_DEPTH) / FALL_SPEED).abs() < 1e-4, "{far:?} {near:?}");
		assert!((far.x - 2. * SWAY_DISTANCE).abs() < 1e-3, "{far:?}");
		assert!((near.x - 2. * (SWAY_DISTANCE + SWAY_DISTANCE_DEPTH)).abs() < 1e-3, "{near:?}");
		let phased = center(0., 0.5, 0.5, 0.) - center(0., 0., 0., 0.);
		assert_eq!(phased, vec2(2. * SWAY_DISTANCE, (FALL_DISTANCE + FLAKE_SIZE) / 2.));
	}
}
