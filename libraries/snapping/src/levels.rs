//! Where a line lying square to a direction lines up with the scene, for something that moves only along that direction, such as a guide line.

use crate::bounds::Bounds;
use crate::candidate::{CandidateKey, Highlight, Kind};
use crate::scene::{Exclusions, LayerKind, Scene};
use crate::settings::Settings;
use glam::DVec2;

/// A position along a direction at which a line lying square to it lines up with something in the scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
	/// The position, measured along the direction.
	pub position: f64,
	/// The relationship and what gives it, for the line's one feature.
	pub key: CandidateKey,
	pub highlight: Highlight,
}

/// Finds where a line lying square to `across`, a unit direction in the plane, lines up with the boxes, artboards, and anchors within `area`, as `settings` allows.
///
/// A box offers the extent it spans along `across` as its edges, and its corners and edge midpoints only where they lie between, since a line through one at an edge is already on that edge.
/// O(n) in what lies within `area`.
pub fn find_levels(scene: &Scene, settings: &Settings, exclusions: &Exclusions, area: &Bounds, across: DVec2, levels: &mut Vec<Level>) {
	let mut offer = |position: f64, kind: Kind, identity: [u64; 3], highlight: Highlight| {
		let key = CandidateKey { kind, feature: 0, identity };
		levels.push(Level { position, key, highlight });
	};

	scene.boxes_within(area, exclusions, |layer, scene_layer, quad| {
		let artboard = scene_layer.kind == LayerKind::Artboard;
		let (edge_kind, center_kind) = if artboard {
			(Kind::OnArtboardEdge, Kind::ArtboardCenter)
		} else {
			(Kind::OnBoxEdge, Kind::BoxCenter)
		};
		let [edges, corners, edge_midpoints, center] = if artboard {
			[settings.artboards, false, false, settings.artboards]
		} else {
			[settings.box_edges, settings.box_corners, settings.box_edge_midpoints, settings.box_centers]
		};
		let highlight = Highlight::Box { layer };

		let along = quad.map(|corner| corner.dot(across));
		let low = along.into_iter().fold(f64::INFINITY, f64::min);
		let high = along.into_iter().fold(f64::NEG_INFINITY, f64::max);
		let middle = (along[0] + along[2]) / 2.;

		let tolerance = (high - low).abs().max(1.) * 1e-9;
		let on_an_edge = |position: f64| edges && ((position - low).abs() <= tolerance || (position - high).abs() <= tolerance);
		let at_the_center = |position: f64| center && (position - middle).abs() <= tolerance;

		if edges {
			offer(low, edge_kind, [layer.0, 0, 0], highlight);
			offer(high, edge_kind, [layer.0, 1, 0], highlight);
		}
		if center {
			offer(middle, center_kind, [layer.0, 0, 0], highlight);
		}
		for index in 0..4 {
			let corner = along[index];
			if corners && !on_an_edge(corner) {
				offer(corner, Kind::BoxCorner, [layer.0, index as u64, 0], highlight);
			}

			let midpoint = (along[index] + along[(index + 1) % 4]) / 2.;
			if edge_midpoints && !on_an_edge(midpoint) && !at_the_center(midpoint) {
				offer(midpoint, Kind::BoxEdgeMidpoint, [layer.0, index as u64, 0], highlight);
			}
		}
	});

	if settings.anchors {
		scene.anchors_within(area, exclusions, |layer, index, anchor| {
			// An anchor's own ID outlasts its place in the list, which shifts as others are added and removed
			let identity = anchor.id.map_or([layer.0, index as u64, 0], |id| [layer.0, id.0, 1]);
			offer(anchor.position.dot(across), Kind::Anchor, identity, Highlight::Anchor { layer, index });
		});
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::scene::{LayerId, SceneLayer};

	fn kinds_at(levels: &[Level]) -> Vec<(Kind, f64)> {
		let mut found: Vec<(Kind, f64)> = levels.iter().map(|level| (level.key.kind, level.position)).collect();
		found.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
		found
	}

	fn scene_with_box(quad: [DVec2; 4]) -> Scene {
		let mut scene = Scene::new();
		scene.set_layer(
			LayerId(1),
			SceneLayer {
				parent: None,
				kind: LayerKind::Artwork,
				quad: Some(quad),
				anchors: Vec::new(),
				curves: Vec::new(),
			},
		);
		scene
	}

	#[test]
	fn an_upright_box_lines_up_at_its_edges_and_center() {
		let scene = scene_with_box([DVec2::new(0., 10.), DVec2::new(100., 10.), DVec2::new(100., 50.), DVec2::new(0., 50.)]);
		let area = Bounds::from_points([DVec2::new(-1000., -1000.), DVec2::new(1000., 1000.)]);

		let mut levels = Vec::new();
		find_levels(&scene, &Settings::default(), &Exclusions::default(), &area, DVec2::Y, &mut levels);

		// Its corners and the midpoints of its top and bottom lie on its edges, and those of its sides lie at its center
		assert_eq!(kinds_at(&levels), vec![(Kind::OnBoxEdge, 10.), (Kind::BoxCenter, 30.), (Kind::OnBoxEdge, 50.)]);
	}

	#[test]
	fn each_kind_of_level_is_offered_only_while_its_setting_is_on() {
		let scene = scene_with_box([DVec2::new(0., 10.), DVec2::new(100., 10.), DVec2::new(100., 50.), DVec2::new(0., 50.)]);
		let area = Bounds::from_points([DVec2::new(-1000., -1000.), DVec2::new(1000., 1000.)]);
		let off = Settings {
			anchors: false,
			box_corners: false,
			box_edge_midpoints: false,
			box_centers: false,
			box_edges: false,
			artboards: false,
			..Default::default()
		};

		let mut levels = Vec::new();
		find_levels(&scene, &off, &Exclusions::default(), &area, DVec2::Y, &mut levels);
		assert!(levels.is_empty());

		// With only corners on, an upright box's corners are offered, since no edge is there to stand for them
		let corners = Settings { box_corners: true, ..off };
		find_levels(&scene, &corners, &Exclusions::default(), &area, DVec2::Y, &mut levels);
		assert!(levels.iter().all(|level| level.key.kind == Kind::BoxCorner));
		assert_eq!(levels.len(), 4);
	}

	#[test]
	fn a_turned_box_also_lines_up_at_the_corners_between_its_extremes() {
		// A diamond, whose left and right corners lie halfway between its top and bottom
		let scene = scene_with_box([DVec2::new(0., -10.), DVec2::new(10., 0.), DVec2::new(0., 10.), DVec2::new(-10., 0.)]);
		let area = Bounds::from_points([DVec2::new(-1000., -1000.), DVec2::new(1000., 1000.)]);
		let settings = Settings {
			box_centers: false,
			box_edge_midpoints: false,
			..Default::default()
		};

		let mut levels = Vec::new();
		find_levels(&scene, &settings, &Exclusions::default(), &area, DVec2::Y, &mut levels);
		assert_eq!(kinds_at(&levels), vec![(Kind::OnBoxEdge, -10.), (Kind::BoxCorner, 0.), (Kind::BoxCorner, 0.), (Kind::OnBoxEdge, 10.)]);
	}
}
