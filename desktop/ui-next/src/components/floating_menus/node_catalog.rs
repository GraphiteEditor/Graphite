use crate::components::editor::{keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::layout::place;
use crate::components::layout::scrollbar::{self, Look};
use crate::components::widgets::buttons::text_button::{self, TextButtonShape};
use crate::components::widgets::inputs::field_input::{self, FieldInputProps};
use crate::components::widgets::labels::{icon_label, text_label};
use crate::icons::{ICON_EXPAND_COLLAPSE_ARROW, IconFill};
use crate::stores::node_graph::NodeGraphStore;
use crate::theme::{self, *};
use egui::class::Classes;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align, Align2, Atom, AtomExt, ContainerAtom, Direction, Id, IdSalt, InnerResponse, Layout, Rect, Response, ScrollArea, Sense, TextWrapMode, Ui, UiBuilder, Vec2, Widget, vec2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::TextButton;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::NodeCatalog as Props;
use graphite_editor::messages::portfolio::document::node_graph::utility_types::{FrontendNodeType, InputTypeConstraint};
use std::collections::HashMap;

const MIN_WIDTH: f32 = 250.;
const SEARCH_HEIGHT: f32 = 24.;
const SEARCH_MARGIN: f32 = 4.;
const BUTTON_HEIGHT: f32 = 24.;
const BUTTON_MARGIN: f32 = 4.;
const RESULTS_MARGIN: f32 = 4.;
const SUMMARY_PADDING_LEFT: f32 = 16.;
const ARROW_SIZE: f32 = 8.;

const EMPTY: &str = "empty";
const SUMMARY: &str = "summary";
const ARROW: &str = "arrow";
const BUTTON: &str = "button";

#[derive(Clone, Debug)]
pub(crate) struct NodeCatalogStyle {
	pub min_width: f32,
	pub max_height: f32,
	pub search_height: f32,
	pub search_margin: f32,
	pub results_margin: f32,
	pub label: AtomLayoutStyle,
	pub line_height: f32,
	pub summary: AtomLayoutStyle,
	pub arrow_size: f32,
	pub button_height: f32,
	pub button_margin: f32,
}

impl WidgetStyle for NodeCatalogStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> NodeCatalogStyle {
	let label = TextVisuals {
		font_id: FONT,
		color: COLOR_E_NEARWHITE,
	};
	NodeCatalogStyle {
		min_width: MIN_WIDTH,
		max_height: max_height(args.ctx.content_rect().height()),
		search_height: SEARCH_HEIGHT,
		search_margin: SEARCH_MARGIN,
		results_margin: RESULTS_MARGIN,
		label: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			text_style: label.clone(),
			..Default::default()
		},
		line_height: text_label::LINE_HEIGHT,
		summary: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			gap: SUMMARY_PADDING_LEFT - ARROW_SIZE,
			text_style: label,
			..Default::default()
		},
		arrow_size: ARROW_SIZE,
		button_height: BUTTON_HEIGHT,
		button_margin: BUTTON_MARGIN,
	}
}

fn lookup(ui: &Ui) -> NodeCatalogStyle {
	theme::style(ui, &Classes::default(), WidgetState::Noninteractive)
}

#[derive(Clone, Default)]
struct State {
	search_term: String,
	toggled: HashMap<String, bool>,
	search_focused: bool,
}

struct Category<'a> {
	name: &'a str,
	nodes: Vec<&'a FrontendNodeType>,
	open: bool,
}

fn build_node_categories<'a>(node_types: &'a [FrontendNodeType], search_term: &str) -> Vec<Category<'a>> {
	let lowercase = search_term.to_lowercase();
	let (type_search_term, remaining_search_terms): (Option<&str>, Vec<&str>) = match lowercase.strip_prefix("type:") {
		Some(rest) => {
			let mut parts = rest.split_whitespace();
			(parts.next(), parts.collect())
		}
		None => (None, vec![lowercase.as_str()]),
	};

	let mut categories: Vec<Category> = Vec::new();
	for node in node_types {
		let matches_type_search = type_search_term.is_none_or(|term| {
			node.input_types.iter().any(|constraint| match constraint {
				InputTypeConstraint::All => true,
				InputTypeConstraint::Limited(types) => types.iter().any(|input_type| input_type.to_lowercase().contains(term)),
			})
		});

		let (name, category) = (node.name.to_lowercase(), node.category.to_lowercase());
		let matches_remaining_terms = remaining_search_terms.iter().all(|&term| {
			let layer_alias_match = node.name == "Merge" && "layer".contains(term);
			name.contains(term) || category.contains(term) || layer_alias_match
		});

		let includes_search_term = matches_type_search && matches_remaining_terms;
		if !search_term.is_empty() && !includes_search_term {
			continue;
		}

		let open = includes_search_term && !search_term.is_empty();
		match categories.iter_mut().find(|existing| existing.name == node.category) {
			Some(existing) => {
				existing.open |= open;
				existing.nodes.push(node);
			}
			None => categories.push(Category {
				name: &node.category,
				nodes: vec![node],
				open,
			}),
		}
	}
	categories
}

pub(crate) fn flex(_ui: &Ui, _props: &Props) -> FlexItem {
	FlexItem::hug(MIN_WIDTH)
}

fn max_height(window_height: f32) -> f32 {
	0.3 * window_height
}

fn height_id(id: Id) -> Id {
	id.with("height")
}

pub(crate) fn height(ui: &Ui, id: Id) -> f32 {
	ui.data(|data| data.get_temp(height_id(id))).unwrap_or_else(|| lookup(ui).max_height)
}

fn row<'a>(text: &str, layout: &AtomLayoutStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(layout.gap).frame(layout.frame).min_size(layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	container.push_right(text_label::line_atom(text, layout.text_style.font_id.clone(), layout.text_style.color));
	container
}

fn summary<'a>(name: &str, style: &NodeCatalogStyle) -> ContainerAtom<'a> {
	let mut container = row(name, &style.summary);
	container.push_left(Atom::custom(IdSalt::new(ARROW), Vec2::splat(style.arrow_size)));
	container
}

fn rows<'a>(ui: &Ui, categories: &[Category], is_open: impl Fn(&Category) -> bool, style: &NodeCatalogStyle, width: Option<f32>) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).direction(Direction::TopDown).gap(0.).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
	if categories.is_empty() {
		container.push_right(Atom::custom(IdSalt::new(EMPTY), vec2(0., style.line_height)).atom_align(Align2::LEFT_TOP));
	}
	let last = categories.len().saturating_sub(1);
	let margin = || Atom::default().atom_size(vec2(0., style.button_margin));
	for (index, category) in categories.iter().enumerate() {
		let size = vec2(width.unwrap_or_else(|| atoms::natural_size(ui, summary(category.name, style)).x), style.line_height);
		container.push_right(Atom::custom(IdSalt::new((SUMMARY, index)), size).atom_align(Align2::LEFT_TOP));
		if !is_open(category) {
			continue;
		}
		for (node_index, node) in category.nodes.iter().enumerate() {
			let width = width.unwrap_or_else(|| {
				let button = TextButton {
					label: node.name.clone(),
					..Default::default()
				};
				text_button::natural_width(ui, &button, TextButtonShape::default())
			});
			container.push_right(margin());
			container.push_right(Atom::custom(IdSalt::new((BUTTON, index, node_index)), vec2(width, style.button_height)).atom_align(Align2::LEFT_TOP));
		}
		if index != last {
			container.push_right(margin());
		}
	}
	container
}

pub(crate) struct NodeCatalogOutput {
	pub response: Response,
	pub chosen_node: Option<String>,
}

pub(crate) struct NodeCatalog<'a> {
	id: Id,
	props: &'a Props,
	node_graph: &'a NodeGraphStore,
}

impl<'a> NodeCatalog<'a> {
	pub(crate) fn new(id: Id, props: &'a Props, node_graph: &'a NodeGraphStore) -> Self {
		Self { id, props, node_graph }
	}

	pub(crate) fn show(self, ui: &mut Ui) -> NodeCatalogOutput {
		let Self { id, props, node_graph } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let builder = UiBuilder::new().id_salt(id).max_rect(rect).layout(Layout::top_down(Align::Min));
		let InnerResponse { inner: chosen_node, response } = ui.scope_builder(builder, |ui| {
			ui.spacing_mut().item_spacing = Vec2::ZERO;
			show_catalog(ui, node_graph, id, &props.initial_search, props.disabled)
		});
		ui.data_mut(|data| data.insert_temp(height_id(id), response.rect.height()));
		NodeCatalogOutput { response, chosen_node }
	}
}

impl Widget for NodeCatalog<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

pub(crate) fn show_catalog(ui: &mut Ui, node_graph: &NodeGraphStore, id: Id, initial_search_term: &str, disabled: bool) -> Option<String> {
	let style = lookup(ui);
	let mut state = take_state(ui, id).unwrap_or_else(|| State {
		search_term: initial_search_term.to_string(),
		..Default::default()
	});

	let categories = build_node_categories(&node_graph.node_types, &state.search_term);
	let is_open = |state: &State, category: &Category| state.toggled.get(category.name).copied().unwrap_or(category.open);

	let content = atoms::natural_size(ui, rows(ui, &categories, |category| is_open(&state, category), &style, None));
	let results_height = (style.max_height - style.search_height - style.search_margin).max(0.);

	let look = Look::SCROLLABLE;
	let bar = if content.y > results_height { look.thickness(ui) } else { 0. };
	let width = (content.x + style.results_margin + bar).max(style.min_width);

	let (search_rect, _) = ui.allocate_exact_size(vec2(width, style.search_height), Sense::hover());
	let search = place(ui, search_rect, |ui| {
		field_input::FieldInput::new(
			id.with("search"),
			FieldInputProps {
				value: &state.search_term,
				placeholder: Some("Search Nodes…"),
				disabled,
				focus: !state.search_focused && !ui.is_sizing_pass(),
				..Default::default()
			},
		)
		.show(ui)
	});
	state.search_focused |= search.editing && !ui.is_sizing_pass();
	if search.editing && search.text != state.search_term {
		state.search_term = search.text;
		state.toggled.clear();
	}
	ui.add_space(style.search_margin);

	let mut chosen = None;
	let room = Rect::from_min_size(ui.cursor().min, vec2(width, results_height));
	let mut list = ui.new_child(UiBuilder::new().id_salt("list-results").max_rect(room));
	let scroll_area = |area: ScrollArea| area.max_width(width).max_height(results_height).auto_shrink([false, true]);
	scrollbar::show_area(&mut list, id.with("results"), look, [false, true], scroll_area, |ui| {
		ui.spacing_mut().item_spacing = Vec2::ZERO;
		let row_width = ui.available_width() - style.results_margin;
		let rows = rows(ui, &categories, |category| is_open(&state, category), &style, Some(row_width));
		let rect = Rect::from_min_size(ui.cursor().min, atoms::natural_size(ui, rows.clone()));
		let custom = rows.measure(ui, rect.size()).paint_at(ui, rect);
		if let Some(slot) = atoms::custom_rect(&custom, IdSalt::new(EMPTY)) {
			let rect = ui.allocate_rect(Rect::from_min_size(slot.min, vec2(width, style.line_height)), Sense::hover()).rect;
			row("No search results", &style.label).measure(ui, rect.size()).paint_at(ui, rect);
		}
		for (index, category) in categories.iter().enumerate() {
			let open = is_open(&state, category);
			let Some(slot) = atoms::custom_rect(&custom, IdSalt::new((SUMMARY, index))) else { continue };

			let response = ui.allocate_rect(slot, Sense::click());
			if response.clicked() {
				state.toggled.insert(category.name.to_string(), !open);
			}
			if response.hovered() {
				ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
			}
			let custom_summary = summary(category.name, &style).measure(ui, response.rect.size()).paint_at(ui, response.rect);
			if let Some(arrow) = atoms::custom_rect(&custom_summary, IdSalt::new(ARROW)) {
				icon_label::paint_sized(ui.painter(), ICON_EXPAND_COLLAPSE_ARROW, arrow, IconFill::Own, style.summary.image_tint, usize::from(open));
			}

			if !open {
				continue;
			}
			for (node_index, node) in category.nodes.iter().enumerate() {
				let Some(slot) = atoms::custom_rect(&custom, IdSalt::new((BUTTON, index, node_index))) else {
					continue;
				};
				let rect = ui.allocate_rect(slot, Sense::hover()).rect;
				let button = TextButton {
					label: node.name.clone(),
					tooltip_label: node.name.clone(),
					tooltip_description: node_graph.node_descriptions.get(&node.identifier).cloned().unwrap_or_default(),
					disabled,
					..Default::default()
				};
				if place(ui, rect, |ui| ui.add(text_button::TextButton::new(id.with(("node", &node.identifier)), &button))).clicked() {
					chosen = Some(node.identifier.clone());
				}
			}
		}
	});
	ui.advance_cursor_after_rect(list.min_rect());

	keep_state(ui, id, state);
	chosen
}
