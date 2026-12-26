use crate::components::editor::TooltipExt;
use crate::components::layout::flex::FlexItem;
use crate::components::widgets::labels::image_label;
use crate::stores::tooltip::TooltipContent;
use crate::theme;
use egui::class::Classes;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{CornerRadius, Id, Response, Role, Sense, Ui, Vec2, Widget, WidgetInfo};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::ImageButton as Props;
use std::borrow::Cow;

#[derive(Clone, Debug)]
pub(crate) struct ImageButtonStyle {
	pub corner_radius: CornerRadius,
}

impl WidgetStyle for ImageButtonStyle {}

pub(crate) fn style(_args: &StyleArgs<'_>) -> ImageButtonStyle {
	ImageButtonStyle { corner_radius: CornerRadius::same(2) }
}

static IMAGES: &[(&str, &[u8])] = &[
	("ThumbnailChangingSeasons", include_bytes!("../../../../../../frontend/assets/thumbnail-changing-seasons.png")),
	("ThumbnailIsometricFountain", include_bytes!("../../../../../../frontend/assets/thumbnail-isometric-fountain.png")),
	("ThumbnailPaintedDreams", include_bytes!("../../../../../../frontend/assets/thumbnail-painted-dreams.png")),
	("ThumbnailParametricDunescape", include_bytes!("../../../../../../frontend/assets/thumbnail-parametric-dunescape.png")),
	(
		"ThumbnailProceduralStringLights",
		include_bytes!("../../../../../../frontend/assets/thumbnail-procedural-string-lights.png"),
	),
	("ThumbnailRedDress", include_bytes!("../../../../../../frontend/assets/thumbnail-red-dress.png")),
	("ThumbnailValleyOfSpires", include_bytes!("../../../../../../frontend/assets/thumbnail-valley-of-spires.png")),
];

fn image_bytes(image: &str) -> Option<&'static [u8]> {
	IMAGES.iter().find(|(name, _)| *name == image).map(|&(_, bytes)| bytes)
}

fn size(props: &Props) -> Vec2 {
	let natural = image_bytes(&props.image).and_then(image_label::dimensions);
	image_label::displayed_size(natural, &props.width, &props.height)
}

pub(crate) fn flex(_ui: &Ui, props: &Props) -> FlexItem {
	FlexItem::hug(size(props).x)
}

pub(crate) fn height(_ui: &Ui, props: &Props) -> f32 {
	size(props).y
}

pub(crate) struct ImageButton<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> ImageButton<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}
}

impl Widget for ImageButton<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let response = ui.interact(rect, id, Sense::click());

		let bytes = image_bytes(&props.image);
		if let Some(texture) = image_label::texture(ui, Id::unique(&props.image), &props.image, bytes.and_then(image_label::dimensions), rect, || bytes.map(Cow::Borrowed)) {
			let state = if response.hovered() { WidgetState::Hovered } else { WidgetState::Inactive };
			let style = theme::style::<ImageButtonStyle>(ui, &Classes::default(), state);
			image_label::paint(ui, &texture, rect, style.corner_radius);
		}

		response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &props.tooltip_label));
		response.on_hover_tooltip(|| TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut))
	}
}
