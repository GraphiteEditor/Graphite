use super::widgets::button_widgets::*;
use super::widgets::input_widgets::*;
use super::widgets::label_widgets::*;
use crate::application::{Environment, generate_uuid};
use crate::messages::frontend::IconName;
use crate::messages::input_mapper::utility_types::keyboard::KeysGroup;
use crate::messages::portfolio::document::node_graph::utility_types::FrontendGraphDataType;
use crate::messages::prelude::*;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

#[repr(transparent)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify), tsify(large_number_types_as_bigints))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct WidgetId(pub u64);

impl core::fmt::Display for WidgetId {
	fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		write!(f, "{}", self.0)
	}
}

macro_rules! define_layout_target {
	($($(#[$attr:meta])* $variant:ident),* $(,)?) => {
		#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
		#[derive(PartialEq, Clone, Debug, Hash, Eq, Copy, serde::Serialize, serde::Deserialize)]
		#[repr(u8)]
		pub enum LayoutTarget {
			$($(#[$attr])* $variant,)*
			// KEEP THIS ENUM LAST
			// This is a marker that is used to define an array that is used to hold widgets
			#[serde(skip)]
			_LayoutTargetLength,
		}

		impl From<u8> for LayoutTarget {
			fn from(value: u8) -> Self {
				match value {
					$(x if x == Self::$variant as u8 => Self::$variant,)*
					_ => panic!("Invalid LayoutTarget discriminant: {value}"),
				}
			}
		}
	};
}
define_layout_target!(
	/// Left column of the color picker popover, containing the visual H/S/V/A sliders and (optionally) the gradient editor.
	ColorPickerPickersAndGradient,
	/// Right column of the color picker popover, containing the new/old color comparison swatch, hex/RGB/HSV/alpha numeric inputs, and color preset buttons.
	ColorPickerDetails,
	/// The Data panel visualizes the output data flowing through the selected node in the graph.
	DataPanel,
	/// The inspected node's context, at the right of the Data panel's top bar.
	DataPanelContext,
	/// The inspected node and the path to the data shown, at the left of the Data panel's top bar.
	DataPanelPath,
	/// The context menu open at the pointer, as a menu list button whose menu is shown without the button.
	ContextMenu,
	/// Contains the action buttons at the bottom of the dialog. Must be shown with the `DialogMessage::Display` message.
	DialogButtons,
	/// Contains the contents of the dialog's primary column. Must be shown with the `DialogMessage::Display` message.
	DialogColumn1,
	/// Contains the contents of the dialog's secondary column (often blank). Must be shown with the `DialogMessage::Display` message.
	DialogColumn2,
	/// Contains the widgets located directly above the canvas to the right, for example the zoom in and out buttons.
	DocumentBar,
	/// Visibility and lock toggles for the selection at the bottom left of the Layers panel.
	LayersPanelBottomLeftBar,
	/// Controls for adding, grouping, and deleting layers at the bottom right of the Layers panel.
	LayersPanelBottomRightBar,
	/// Blending options at the top of the Layers panel.
	LayersPanelControlLeftBar,
	// Main Palette section for editing, adding colors and using palettes.
	Palette,
	/// Adding palette, naming/editing the palette
	PalettePanelBottomRightBar,
	/// Showcasing currently focused active palette
	PalettePanelBottomLeftBar,
	/// The dropdown menu at the very top of the application: File, Edit, etc.
	MenuBar,
	/// Bar at the top of the node graph containing the location and the buttons for adding nodes and acting on the selected ones.
	NodeGraphControlBar,
	/// The vertical buttons for the node catalog's categories, in the tool shelf's place while the node graph is open.
	NodeShelf,
	/// The body of the Inspector containing many collapsable sections.
	Inspector,
	CollaborationPanel,
	/// The contextual input key/mouse combination shortcuts shown in the status bar at the bottom of the window.
	StatusBarHints,
	/// The render status and version information shown in the status bar at the bottom right of the window.
	StatusBarInfo,
	/// The left side of the control bar directly above the canvas.
	ToolOptions,
	/// The vertical buttons for all of the tools on the left of the canvas.
	ToolShelf,
	/// The quick access buttons found on the welcome screen, shown when no documents are open.
	WelcomeScreenButtons,
	/// The color swatch for the working colors and a flip and reset button found at the bottom of the tool shelf.
	WorkingColors,
);

/// For use by structs that define a UI widget layout by implementing the layout() function belonging to this trait.
/// The send_layout() function can then be called by other code which is a part of the same struct so as to send the layout to the frontend.
pub trait LayoutHolder {
	fn layout(&self) -> Layout;

	fn send_layout(&self, responses: &mut VecDeque<Message>, layout_target: LayoutTarget) {
		responses.add(LayoutMessage::SendLayout { layout: self.layout(), layout_target });
	}
}

/// Structs implementing this hold the layout (like [`LayoutHolder`]) for dialog content, but it also requires defining the dialog's title, icon, and action buttons.
pub trait DialogLayoutHolder: LayoutHolder {
	const ICON: &'static str;
	const TITLE: &'static str;

	fn layout_buttons(&self) -> Layout;
	fn send_layout_buttons(&self, responses: &mut VecDeque<Message>, layout_target: LayoutTarget) {
		responses.add(LayoutMessage::SendLayout {
			layout: self.layout_buttons(),
			layout_target,
		});
	}

	fn layout_column_2(&self) -> Layout {
		Layout::default()
	}
	fn send_layout_column_2(&self, responses: &mut VecDeque<Message>, layout_target: LayoutTarget) {
		responses.add(LayoutMessage::SendLayout {
			layout: self.layout_column_2(),
			layout_target,
		});
	}

	fn send_dialog_to_frontend(&self, responses: &mut VecDeque<Message>) {
		self.send_layout(responses, LayoutTarget::DialogColumn1);
		self.send_layout_column_2(responses, LayoutTarget::DialogColumn2);
		self.send_layout_buttons(responses, LayoutTarget::DialogButtons);
		responses.add(DialogMessage::Display {
			icon: Self::ICON.into(),
			title: Self::TITLE.into(),
		});
	}
}

/// Trait for types that can compute incremental diffs for UI updates.
///
/// This trait unifies the diffing behavior across Layout, LayoutGroup, and WidgetInstance,
/// allowing each type to specify how it should be represented in a DiffUpdate.
pub trait Diffable: Clone + PartialEq {
	/// Converts this value into a DiffUpdate variant.
	fn into_diff_update(self) -> DiffUpdate;

	/// Computes the diff between self (old) and new, updating self and recording changes.
	fn diff(&mut self, new: Self, widget_path: &mut Vec<usize>, widget_diffs: &mut Vec<WidgetDiff>);

	/// Collects all CheckboxIds currently in use in this layout, computing stable replacements.
	fn collect_checkbox_ids(&self, layout_target: LayoutTarget, widget_path: &mut Vec<usize>, checkbox_map: &mut HashMap<CheckboxId, CheckboxId>);

	/// Replaces all widget IDs with deterministic IDs based on position and type.
	/// Also replaces CheckboxIds using the provided mapping.
	fn replace_widget_ids(&mut self, layout_target: LayoutTarget, widget_path: &mut Vec<usize>, checkbox_map: &HashMap<CheckboxId, CheckboxId>);
}

/// Hashes menu list entry sections, with each entry's children, for the frontend to cache a menu list by.
pub fn hash_menu_list_entry_sections(entry_sections: &MenuListEntrySections) -> u64 {
	fn hash_into(hasher: &mut DefaultHasher, entry_sections: &MenuListEntrySections) {
		for (index, entries) in entry_sections.iter().enumerate() {
			index.hash(hasher);
			for entry in entries {
				entry.hash(hasher);
				hash_into(hasher, &entry.children);
			}
		}
	}

	let mut hasher = DefaultHasher::new();
	hash_into(&mut hasher, entry_sections);
	hasher.finish()
}

/// Computes a deterministic WidgetId based on layout target, path, and widget type.
fn compute_widget_id(layout_target: LayoutTarget, widget_path: &[usize], widget: &Widget) -> WidgetId {
	let mut hasher = DefaultHasher::new();

	(layout_target as u8).hash(&mut hasher);
	widget_path.hash(&mut hasher);
	std::mem::discriminant(widget).hash(&mut hasher);

	WidgetId(hasher.finish())
}

/// Computes a deterministic CheckboxId based on the same WidgetId algorithm.
fn compute_checkbox_id(layout_target: LayoutTarget, widget_path: &[usize], widget: &Widget) -> CheckboxId {
	let mut hasher = DefaultHasher::new();

	(layout_target as u8).hash(&mut hasher);
	widget_path.hash(&mut hasher);
	std::mem::discriminant(widget).hash(&mut hasher);

	// Add extra salt for checkbox to differentiate from widget ID
	"checkbox".hash(&mut hasher);

	CheckboxId(hasher.finish())
}

/// Contains an arrangement of widgets mounted somewhere specific in the frontend.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct Layout(pub Vec<LayoutGroup>);

impl Layout {
	pub fn iter(&self) -> WidgetIter<'_> {
		WidgetIter {
			stack: self.0.iter().collect(),
			..Default::default()
		}
	}

	pub fn iter_mut(&mut self) -> WidgetIterMut<'_> {
		WidgetIterMut {
			stack: self.0.iter_mut().collect(),
			..Default::default()
		}
	}

	/// Disables every widget, and every node section's header buttons and reordering.
	pub fn disable(&mut self) {
		for widget in self.iter_mut() {
			widget.widget.disable();
		}
		self.0.iter_mut().for_each(LayoutGroup::disable_sections);
	}
}

impl Diffable for Layout {
	fn into_diff_update(self) -> DiffUpdate {
		DiffUpdate::Layout(self)
	}

	fn diff(&mut self, new: Self, widget_path: &mut Vec<usize>, widget_diffs: &mut Vec<WidgetDiff>) {
		// Check if the length of items is different
		// TODO: Diff insersion and deletion of items
		if self.0.len() != new.0.len() {
			// Update the layout to the new layout
			self.0.clone_from(&new.0);

			// Push an update sublayout to the diff
			widget_diffs.push(WidgetDiff {
				widget_path: widget_path.to_vec(),
				new_value: new.into_diff_update(),
			});
			return;
		}
		// Diff all of the children
		for (index, (current_child, new_child)) in self.0.iter_mut().zip(new.0).enumerate() {
			widget_path.push(index);
			current_child.diff(new_child, widget_path, widget_diffs);
			widget_path.pop();
		}
	}

	fn collect_checkbox_ids(&self, layout_target: LayoutTarget, widget_path: &mut Vec<usize>, checkbox_map: &mut HashMap<CheckboxId, CheckboxId>) {
		for (index, child) in self.0.iter().enumerate() {
			widget_path.push(index);
			child.collect_checkbox_ids(layout_target, widget_path, checkbox_map);
			widget_path.pop();
		}
	}

	fn replace_widget_ids(&mut self, layout_target: LayoutTarget, widget_path: &mut Vec<usize>, checkbox_map: &HashMap<CheckboxId, CheckboxId>) {
		for (index, child) in self.0.iter_mut().enumerate() {
			widget_path.push(index);
			child.replace_widget_ids(layout_target, widget_path, checkbox_map);
			widget_path.pop();
		}
	}
}

#[derive(Debug, Default)]
pub struct WidgetIter<'a> {
	pub stack: Vec<&'a LayoutGroup>,
	pub table: Vec<&'a WidgetInstance>,
	pub current_slice: Option<&'a [WidgetInstance]>,
}

impl<'a> Iterator for WidgetIter<'a> {
	type Item = &'a WidgetInstance;

	fn next(&mut self) -> Option<Self::Item> {
		let widget = self.table.pop().or_else(|| {
			let (first, rest) = self.current_slice.take()?.split_first()?;
			self.current_slice = Some(rest);
			Some(first)
		});

		if let Some(instance) = widget {
			if let Widget::PopoverButton(popover_button) = &*instance.widget {
				self.stack.extend(popover_button.popover_layout.0.iter());
				return self.next();
			}

			return Some(instance);
		}

		match self.stack.pop() {
			Some(LayoutGroup::Column(WidgetColumn { widgets })) => {
				self.current_slice = Some(widgets);
				self.next()
			}
			Some(LayoutGroup::Row(WidgetRow { widgets })) => {
				self.current_slice = Some(widgets);
				self.next()
			}
			Some(LayoutGroup::Table(WidgetTable { rows, .. })) => {
				self.table.extend(rows.iter().flatten().flatten().rev());
				self.next()
			}
			Some(LayoutGroup::NodeSection(NodeSection { layout, .. })) => {
				for layout_row in &layout.0 {
					self.stack.push(layout_row);
				}
				self.next()
			}
			None => None,
		}
	}
}

#[derive(Debug, Default)]
pub struct WidgetIterMut<'a> {
	pub stack: Vec<&'a mut LayoutGroup>,
	pub table: Vec<&'a mut WidgetInstance>,
	pub current_slice: Option<&'a mut [WidgetInstance]>,
}

impl<'a> Iterator for WidgetIterMut<'a> {
	type Item = &'a mut WidgetInstance;

	fn next(&mut self) -> Option<Self::Item> {
		let widget = self.table.pop().or_else(|| {
			let (first, rest) = self.current_slice.take()?.split_first_mut()?;
			self.current_slice = Some(rest);
			Some(first)
		});

		if let Some(instance) = widget {
			// We have to check that we're not a popover and return first, then extract the popover with an unreachable else condition second, to satisfy the borrow checker.
			// After Rust's Polonius is stable, we can reverse that order of steps to avoid the redundancy and unreachable statement.
			if !matches!(*instance.widget, Widget::PopoverButton(_)) {
				return Some(instance);
			}
			let Widget::PopoverButton(popover_button) = &mut *instance.widget else { unreachable!() };
			self.stack.extend(popover_button.popover_layout.0.iter_mut());
			return self.next();
		}

		match self.stack.pop() {
			Some(LayoutGroup::Column(WidgetColumn { widgets })) => {
				self.current_slice = Some(widgets);
				self.next()
			}
			Some(LayoutGroup::Row(WidgetRow { widgets })) => {
				self.current_slice = Some(widgets);
				self.next()
			}
			Some(LayoutGroup::Table(WidgetTable { rows, .. })) => {
				self.table.extend(rows.iter_mut().flatten().flatten().rev());
				self.next()
			}
			Some(LayoutGroup::NodeSection(NodeSection { layout, .. })) => {
				for layout_row in &mut layout.0 {
					self.stack.push(layout_row);
				}
				self.next()
			}
			None => None,
		}
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum LayoutGroup {
	Column(WidgetColumn),
	Row(WidgetRow),
	Table(WidgetTable),
	NodeSection(NodeSection),
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Default, Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WidgetColumn {
	#[serde(rename = "columnWidgets")]
	pub widgets: Vec<WidgetInstance>,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Default, Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WidgetRow {
	#[serde(rename = "rowWidgets")]
	pub widgets: Vec<WidgetInstance>,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Default, Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WidgetTable {
	/// Rows of cells, each cell holding one or more widgets laid out inline.
	#[serde(rename = "tableWidgets")]
	pub rows: Vec<Vec<Vec<WidgetInstance>>>,
	pub unstyled: bool,
	/// For a table too long to send whole, the rows left out around those sent, which are only the ones in or near view.
	#[serde(rename = "scrollWindow")]
	pub scroll_window: Option<TableScrollWindow>,
}

/// How many rows a virtually scrolled table leaves out on either side of the rows it sends after its heading row, which is always sent.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TableScrollWindow {
	/// The rows left out between the heading row and the first row sent.
	#[serde(rename = "rowsBefore")]
	pub rows_before: u32,
	/// The rows left out after the last row sent.
	#[serde(rename = "rowsAfter")]
	pub rows_after: u32,
}

/// A wire drawn between Inspector sections, styled like the graph's wire carrying the same data.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SectionWire {
	#[serde(rename = "dataType")]
	pub data_type: FrontendGraphDataType,
	/// Whether the wire carries a list, drawn as two parallel lines.
	#[serde(rename = "isList")]
	pub is_list: bool,
}

/// A collapsible Inspector section for a single node: a header with its name and pin, delete, and visibility controls, above its input parameter widgets.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify), tsify(large_number_types_as_bigints))]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeSection {
	/// The node's name shown in the section header: its implementation name, followed in parentheses by its given alias if it has one.
	pub name: String,
	/// The node definition's icon, shown before the name in the section header (none when it has no icon).
	pub icon: Option<IconName>,
	/// The node definition's description, shown as the header's tooltip (empty when it has none).
	pub description: String,
	/// Whether the node is visible rather than hidden (shown as the eye icon).
	pub visible: bool,
	/// Whether the node is pinned, keeping its section shown in the Inspector when nothing is selected (shown as the pin icon).
	pub pinned: bool,
	/// Whether this section can be dragged to reorder it within its layer's chain of nodes (true for a layer chain's nodes, but not its terminal layer node).
	pub draggable: bool,
	/// Whether the header's visibility, delete, and pin controls are disabled, as for a node in a read-only network.
	pub disabled: bool,
	/// For a section showing the chain feeding one of its inputs, the wire drawn up into that input from the chain's sections within it (none when it shows no chain).
	#[serde(rename = "chainWire")]
	pub chain_wire: Option<SectionWire>,
	/// For a section in the chain feeding another section's input, the wire drawn up to the section above, which its node's output feeds.
	#[serde(rename = "outputWire")]
	pub output_wire: Option<SectionWire>,
	/// Whether this section only refers to its node with a row like the Data panel's, in place of its header and parameters (for a layer feeding a chain, or feeding or fed by the selected layer).
	#[serde(rename = "nodeReference")]
	pub node_reference: bool,
	/// For a section referring to layers that take the wire from the section below into their content, rather than from their bottom, that wire turning in from the left past its indent.
	#[serde(rename = "contentWire")]
	pub content_wire: Option<SectionWire>,
	/// Whether the content wire also continues up past its turn, to the section above that takes it from the bottom.
	#[serde(rename = "contentWireContinues")]
	pub content_wire_continues: bool,
	/// How far the work in progress of the node has come from 0 to 1, shown in the section header with a button to cancel it (none when it has no work in progress).
	pub progress: Option<f64>,
	/// Whether this section is expanded to show its contents, as opposed to being collapsed down to just its header.
	pub expanded: bool,
	/// The ID of the node whose Inspector section this is.
	pub id: u64,
	/// The node's Inspector content, rendered as the section's body when expanded, followed by the sections of any chain it shows (those with an `output_wire`).
	pub layout: Layout,
}

impl Default for LayoutGroup {
	fn default() -> Self {
		Self::Row(Default::default())
	}
}
impl From<Vec<WidgetInstance>> for LayoutGroup {
	fn from(widgets: Vec<WidgetInstance>) -> LayoutGroup {
		LayoutGroup::Row(WidgetRow { widgets })
	}
}

impl LayoutGroup {
	pub fn row(widgets: Vec<WidgetInstance>) -> Self {
		Self::Row(WidgetRow { widgets })
	}

	pub fn column(widgets: Vec<WidgetInstance>) -> Self {
		Self::Column(WidgetColumn { widgets })
	}

	/// A table with one widget per cell.
	pub fn table(rows: Vec<Vec<WidgetInstance>>, unstyled: bool) -> Self {
		let rows = rows.into_iter().map(|row| row.into_iter().map(|widget| vec![widget]).collect()).collect();
		Self::Table(WidgetTable { rows, unstyled, scroll_window: None })
	}

	/// A table whose cells may each hold multiple widgets laid out inline.
	pub fn table_of_cells(rows: Vec<Vec<Vec<WidgetInstance>>>, unstyled: bool) -> Self {
		Self::Table(WidgetTable { rows, unstyled, scroll_window: None })
	}

	/// A table under a heading row that sends only the rows in `rows_sent`, each made by `build_row` from its index. O(rows sent).
	pub fn virtually_scrolled_table_of_cells(heading: Vec<Vec<WidgetInstance>>, row_count: usize, rows_sent: Range<usize>, build_row: impl FnMut(usize) -> Vec<Vec<WidgetInstance>>) -> Self {
		// Asking past the end of the table sends as many of its last rows instead
		let end = rows_sent.end.min(row_count);
		let start = rows_sent.start.min(end.saturating_sub(rows_sent.len()));

		let rows = std::iter::once(heading).chain((start..end).map(build_row)).collect();
		let scroll_window = TableScrollWindow {
			rows_before: start as u32,
			rows_after: (row_count - end) as u32,
		};

		Self::Table(WidgetTable {
			rows,
			unstyled: false,
			scroll_window: Some(scroll_window),
		})
	}

	#[allow(clippy::too_many_arguments)]
	pub fn section(name: impl Into<String>, icon: Option<IconName>, description: impl Into<String>, visible: bool, pinned: bool, expanded: bool, id: u64, layout: Layout) -> Self {
		Self::NodeSection(NodeSection {
			name: name.into(),
			icon,
			description: description.into(),
			visible,
			pinned,
			draggable: false,
			disabled: false,
			chain_wire: None,
			output_wire: None,
			node_reference: false,
			content_wire: None,
			content_wire_continues: false,
			progress: None,
			expanded,
			id,
			layout,
		})
	}

	/// Applies a tooltip description to all widgets without a tooltip in this row or column.
	pub fn with_tooltip_description(self, description: impl Into<String>) -> Self {
		let (is_col, mut widgets) = match self {
			LayoutGroup::Column(WidgetColumn { widgets }) => (true, widgets),
			LayoutGroup::Row(WidgetRow { widgets }) => (false, widgets),
			_ => unimplemented!(),
		};
		let description = description.into();
		for widget in &mut widgets {
			let val = match &mut *widget.widget {
				Widget::CheckboxInput(x) => &mut x.tooltip_description,
				Widget::ColorInput(x) => &mut x.tooltip_description,
				Widget::DropdownInput(x) => &mut x.tooltip_description,
				Widget::IconButton(x) => &mut x.tooltip_description,
				Widget::IconLabel(x) => &mut x.tooltip_description,
				Widget::ImageButton(x) => &mut x.tooltip_description,
				Widget::ImageLabel(x) => &mut x.tooltip_description,
				Widget::MathExpressionInput(x) => &mut x.tooltip_description,
				Widget::NumberInput(x) => &mut x.tooltip_description,
				Widget::ParameterChainToggle(x) => &mut x.tooltip_description,
				Widget::PopoverButton(x) => &mut x.tooltip_description,
				Widget::ProgressBar(x) => &mut x.tooltip_description,
				Widget::TextAreaInput(x) => &mut x.tooltip_description,
				Widget::TextButton(x) => &mut x.tooltip_description,
				Widget::TextInput(x) => &mut x.tooltip_description,
				Widget::TextLabel(x) => &mut x.tooltip_description,
				Widget::BreadcrumbTrailButtons(x) => &mut x.tooltip_description,
				Widget::ReferencePointInput(_)
				| Widget::RadioInput(_)
				| Widget::RibbonButton(_)
				| Widget::Separator(_)
				| Widget::ShortcutLabel(_)
				| Widget::WorkingColorsInput(_)
				| Widget::ParameterExposeButton(_)
				| Widget::ColorComparisonInput(_)
				| Widget::ColorPresetsInput(_)
				| Widget::CornerRadiusInput(_)
				| Widget::SliderInput(_)
				| Widget::TransferCurveInput(_)
				| Widget::VisualColorPickersInput(_) => continue,
			};
			if val.is_empty() {
				val.clone_from(&description);
			}
		}
		if is_col { Self::Column(WidgetColumn { widgets }) } else { Self::Row(WidgetRow { widgets }) }
	}

	fn disable_sections(&mut self) {
		if let LayoutGroup::NodeSection(section) = self {
			section.draggable = false;
			section.disabled = true;
			section.layout.0.iter_mut().for_each(LayoutGroup::disable_sections);
		}
	}

	pub fn iter_mut(&mut self) -> WidgetIterMut<'_> {
		WidgetIterMut {
			stack: vec![self],
			..Default::default()
		}
	}
}

impl Diffable for LayoutGroup {
	fn into_diff_update(self) -> DiffUpdate {
		DiffUpdate::LayoutGroup(self)
	}

	fn diff(&mut self, new: Self, widget_path: &mut Vec<usize>, widget_diffs: &mut Vec<WidgetDiff>) {
		let is_column = matches!(new, Self::Column { .. });
		match (self, new) {
			(Self::Column(WidgetColumn { widgets: current_widgets }), Self::Column(WidgetColumn { widgets: new_widgets }))
			| (Self::Row(WidgetRow { widgets: current_widgets }), Self::Row(WidgetRow { widgets: new_widgets })) => {
				// If the lengths are different then resend the entire panel
				// TODO: Diff insersion and deletion of items
				if current_widgets.len() != new_widgets.len() {
					// Update to the new value
					current_widgets.clone_from(&new_widgets);

					// Push back a LayoutGroup update to the diff
					let new_value = (if is_column {
						Self::Column(WidgetColumn { widgets: new_widgets })
					} else {
						Self::Row(WidgetRow { widgets: new_widgets })
					})
					.into_diff_update();
					let widget_path = widget_path.to_vec();
					widget_diffs.push(WidgetDiff { widget_path, new_value });
					return;
				}
				// Diff all of the children
				for (index, (current_child, new_child)) in current_widgets.iter_mut().zip(new_widgets).enumerate() {
					widget_path.push(index);
					current_child.diff(new_child, widget_path, widget_diffs);
					widget_path.pop();
				}
			}
			(
				Self::NodeSection(NodeSection {
					name: current_name,
					icon: current_icon,
					description: current_description,
					visible: current_visible,
					pinned: current_pinned,
					draggable: current_draggable,
					disabled: current_disabled,
					chain_wire: current_chain_wire,
					output_wire: current_output_wire,
					node_reference: current_node_reference,
					content_wire: current_content_wire,
					content_wire_continues: current_content_wire_continues,
					progress: current_progress,
					expanded: current_expanded,
					id: current_id,
					layout: current_layout,
				}),
				Self::NodeSection(NodeSection {
					name: new_name,
					icon: new_icon,
					description: new_description,
					visible: new_visible,
					pinned: new_pinned,
					draggable: new_draggable,
					disabled: new_disabled,
					chain_wire: new_chain_wire,
					output_wire: new_output_wire,
					node_reference: new_node_reference,
					content_wire: new_content_wire,
					content_wire_continues: new_content_wire_continues,
					progress: new_progress,
					expanded: new_expanded,
					id: new_id,
					layout: new_layout,
				}),
			) => {
				// Resend the entire panel if the lengths, names, visibility, or node IDs are different
				// TODO: Diff insersion and deletion of items
				if current_layout.0.len() != new_layout.0.len()
					|| *current_name != new_name
					|| *current_icon != new_icon
					|| *current_description != new_description
					|| *current_visible != new_visible
					|| *current_pinned != new_pinned
					|| *current_draggable != new_draggable
					|| *current_disabled != new_disabled
					|| *current_chain_wire != new_chain_wire
					|| *current_output_wire != new_output_wire
					|| *current_node_reference != new_node_reference
					|| *current_content_wire != new_content_wire
					|| *current_content_wire_continues != new_content_wire_continues
					|| *current_progress != new_progress
					|| *current_expanded != new_expanded
					|| *current_id != new_id
				{
					// Update self to reflect new changes
					current_name.clone_from(&new_name);
					current_icon.clone_from(&new_icon);
					current_description.clone_from(&new_description);
					*current_visible = new_visible;
					*current_pinned = new_pinned;
					*current_draggable = new_draggable;
					*current_disabled = new_disabled;
					*current_chain_wire = new_chain_wire;
					*current_output_wire = new_output_wire;
					*current_node_reference = new_node_reference;
					*current_content_wire = new_content_wire;
					*current_content_wire_continues = new_content_wire_continues;
					*current_progress = new_progress;
					*current_expanded = new_expanded;
					*current_id = new_id;
					current_layout.clone_from(&new_layout);

					// Push an update layout group to the diff
					let new_value = Self::NodeSection(NodeSection {
						name: new_name,
						icon: new_icon,
						description: new_description,
						visible: new_visible,
						pinned: new_pinned,
						draggable: new_draggable,
						disabled: new_disabled,
						chain_wire: new_chain_wire,
						output_wire: new_output_wire,
						node_reference: new_node_reference,
						content_wire: new_content_wire,
						content_wire_continues: new_content_wire_continues,
						progress: new_progress,
						expanded: new_expanded,
						id: new_id,
						layout: new_layout,
					})
					.into_diff_update();
					let widget_path = widget_path.to_vec();
					widget_diffs.push(WidgetDiff { widget_path, new_value });
				}
				// Diff all of the children
				else {
					for (index, (current_child, new_child)) in current_layout.0.iter_mut().zip(new_layout.0).enumerate() {
						widget_path.push(index);
						current_child.diff(new_child, widget_path, widget_diffs);
						widget_path.pop();
					}
				}
			}
			(current, new) => {
				*current = new.clone();
				let new_value = new.into_diff_update();
				let widget_path = widget_path.to_vec();
				widget_diffs.push(WidgetDiff { widget_path, new_value });
			}
		}
	}

	fn collect_checkbox_ids(&self, layout_target: LayoutTarget, widget_path: &mut Vec<usize>, checkbox_map: &mut HashMap<CheckboxId, CheckboxId>) {
		match self {
			Self::Column(WidgetColumn { widgets }) | Self::Row(WidgetRow { widgets }) => {
				for (index, widget) in widgets.iter().enumerate() {
					widget_path.push(index);
					widget.collect_checkbox_ids(layout_target, widget_path, checkbox_map);
					widget_path.pop();
				}
			}
			Self::Table(WidgetTable { rows, .. }) => {
				for (row_index, row) in rows.iter().enumerate() {
					for (column_index, cell) in row.iter().enumerate() {
						for (widget_index, widget) in cell.iter().enumerate() {
							widget_path.push(row_index);
							widget_path.push(column_index);
							widget_path.push(widget_index);
							widget.collect_checkbox_ids(layout_target, widget_path, checkbox_map);
							widget_path.pop();
							widget_path.pop();
							widget_path.pop();
						}
					}
				}
			}
			Self::NodeSection(NodeSection { layout, .. }) => {
				layout.collect_checkbox_ids(layout_target, widget_path, checkbox_map);
			}
		}
	}

	fn replace_widget_ids(&mut self, layout_target: LayoutTarget, widget_path: &mut Vec<usize>, checkbox_map: &HashMap<CheckboxId, CheckboxId>) {
		match self {
			Self::Column(WidgetColumn { widgets }) | Self::Row(WidgetRow { widgets }) => {
				for (index, widget) in widgets.iter_mut().enumerate() {
					widget_path.push(index);
					widget.replace_widget_ids(layout_target, widget_path, checkbox_map);
					widget_path.pop();
				}
			}
			Self::Table(WidgetTable { rows, .. }) => {
				for (row_index, row) in rows.iter_mut().enumerate() {
					for (column_index, cell) in row.iter_mut().enumerate() {
						for (widget_index, widget) in cell.iter_mut().enumerate() {
							widget_path.push(row_index);
							widget_path.push(column_index);
							widget_path.push(widget_index);
							widget.replace_widget_ids(layout_target, widget_path, checkbox_map);
							widget_path.pop();
							widget_path.pop();
							widget_path.pop();
						}
					}
				}
			}
			Self::NodeSection(NodeSection { layout, .. }) => {
				layout.replace_widget_ids(layout_target, widget_path, checkbox_map);
			}
		}
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WidgetInstance {
	#[serde(rename = "widgetId")]
	pub widget_id: WidgetId,
	pub widget: Box<Widget>,
}

impl PartialEq for WidgetInstance {
	fn eq(&self, other: &Self) -> bool {
		self.widget_id == other.widget_id && self.widget == other.widget
	}
}

impl WidgetInstance {
	#[deprecated(since = "0.0.0", note = "Please use the builder pattern, e.g. TextLabel::new(\"hello\").widget_instance()")]
	pub fn new(widget: Widget) -> Self {
		Self {
			widget_id: WidgetId(generate_uuid()),
			widget: Box::new(widget),
		}
	}
}

impl Diffable for WidgetInstance {
	fn into_diff_update(self) -> DiffUpdate {
		DiffUpdate::Widget(self)
	}

	fn diff(&mut self, new: Self, widget_path: &mut Vec<usize>, widget_diffs: &mut Vec<WidgetDiff>) {
		if self == &new {
			// Still need to update callbacks since PartialEq skips them
			self.widget = new.widget;
			return;
		}

		// Special handling for PopoverButton: recursively diff nested layout if only the layout changed
		if let (Widget::PopoverButton(button1), Widget::PopoverButton(button2)) = (&mut *self.widget, &*new.widget) {
			// Check if only the popover layout changed (all other fields are the same)
			if self.widget_id == new.widget_id
				&& button1.disabled == button2.disabled
				&& button1.style == button2.style
				&& button1.menu_direction == button2.menu_direction
				&& button1.icon == button2.icon
				&& button1.tooltip_label == button2.tooltip_label
				&& button1.tooltip_description == button2.tooltip_description
				&& button1.tooltip_shortcut == button2.tooltip_shortcut
				&& button1.popover_min_width == button2.popover_min_width
				&& button1.popover_layout.0.len() == button2.popover_layout.0.len()
			{
				// Only the popover layout differs, diff it recursively
				for (i, (a, b)) in button1.popover_layout.0.iter_mut().zip(button2.popover_layout.0.iter()).enumerate() {
					widget_path.push(i);
					a.diff(b.clone(), widget_path, widget_diffs);
					widget_path.pop();
				}
				return;
			}
		}

		// Widget or ID changed, send full update
		*self = new.clone();
		let new_value = new.into_diff_update();
		let widget_path = widget_path.to_vec();
		widget_diffs.push(WidgetDiff { widget_path, new_value });
	}

	fn collect_checkbox_ids(&self, layout_target: LayoutTarget, widget_path: &mut Vec<usize>, checkbox_map: &mut HashMap<CheckboxId, CheckboxId>) {
		match &*self.widget {
			Widget::CheckboxInput(checkbox) => {
				// Compute stable ID based on position and insert mapping
				let checkbox_id = checkbox.for_label;
				let stable_id = compute_checkbox_id(layout_target, widget_path, &self.widget);
				checkbox_map.entry(checkbox_id).or_insert(stable_id);
			}
			Widget::TextLabel(label) => {
				// Compute stable ID based on position and insert mapping
				let checkbox_id = label.for_checkbox;
				let stable_id = compute_checkbox_id(layout_target, widget_path, &self.widget);
				checkbox_map.entry(checkbox_id).or_insert(stable_id);
			}
			Widget::PopoverButton(button) => {
				// Recursively collect from nested popover layout
				for (index, child) in button.popover_layout.0.iter().enumerate() {
					widget_path.push(index);
					child.collect_checkbox_ids(layout_target, widget_path, checkbox_map);
					widget_path.pop();
				}
			}
			_ => {}
		}
	}

	fn replace_widget_ids(&mut self, layout_target: LayoutTarget, widget_path: &mut Vec<usize>, checkbox_map: &HashMap<CheckboxId, CheckboxId>) {
		// 1. Generate deterministic WidgetId
		self.widget_id = compute_widget_id(layout_target, widget_path, &self.widget);

		// 2. Replace CheckboxIds if present
		match &mut *self.widget {
			Widget::CheckboxInput(checkbox) => {
				let old_id = checkbox.for_label;
				if let Some(&new_id) = checkbox_map.get(&old_id) {
					checkbox.for_label = new_id;
				}
			}
			Widget::TextLabel(label) => {
				let old_id = label.for_checkbox;
				if let Some(&new_id) = checkbox_map.get(&old_id) {
					label.for_checkbox = new_id;
				}
			}
			Widget::PopoverButton(button) => {
				// Recursively replace in nested popover layout
				for (index, child) in button.popover_layout.0.iter_mut().enumerate() {
					widget_path.push(index);
					child.replace_widget_ids(layout_target, widget_path, checkbox_map);
					widget_path.pop();
				}
			}
			_ => {}
		}
	}
}

#[derive(Clone)]
pub struct WidgetCallback<T> {
	pub callback: Arc<dyn Fn(&T) -> Message + 'static + Send + Sync>,
}

impl<T> WidgetCallback<T> {
	pub fn new(callback: impl Fn(&T) -> Message + 'static + Send + Sync) -> Self {
		Self { callback: Arc::new(callback) }
	}
}

impl<T> Default for WidgetCallback<T> {
	fn default() -> Self {
		Self::new(|_| Message::NoOp)
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Widget {
	BreadcrumbTrailButtons(BreadcrumbTrailButtons),
	CheckboxInput(CheckboxInput),
	ColorComparisonInput(ColorComparisonInput),
	ColorInput(ColorInput),
	ColorPresetsInput(ColorPresetsInput),
	CornerRadiusInput(CornerRadiusInput),
	TransferCurveInput(TransferCurveInput),
	DropdownInput(DropdownInput),
	IconButton(IconButton),
	IconLabel(IconLabel),
	ImageButton(ImageButton),
	ImageLabel(ImageLabel),
	MathExpressionInput(MathExpressionInput),
	ShortcutLabel(ShortcutLabel),
	NumberInput(NumberInput),
	ParameterChainToggle(ParameterChainToggle),
	ParameterExposeButton(ParameterExposeButton),
	ReferencePointInput(ReferencePointInput),
	PopoverButton(PopoverButton),
	ProgressBar(ProgressBar),
	RadioInput(RadioInput),
	RibbonButton(RibbonButton),
	Separator(Separator),
	SliderInput(SliderInput),
	TextAreaInput(TextAreaInput),
	TextButton(TextButton),
	TextInput(TextInput),
	TextLabel(TextLabel),
	VisualColorPickersInput(VisualColorPickersInput),
	WorkingColorsInput(WorkingColorsInput),
}

impl Widget {
	/// Dims the widget and stops it from taking input, if it has a disabled state.
	pub fn disable(&mut self) {
		let disabled = match self {
			Self::BreadcrumbTrailButtons(widget) => &mut widget.disabled,
			Self::CheckboxInput(widget) => &mut widget.disabled,
			Self::ColorComparisonInput(widget) => &mut widget.disabled,
			Self::ColorInput(widget) => &mut widget.disabled,
			Self::ColorPresetsInput(widget) => &mut widget.disabled,
			Self::CornerRadiusInput(widget) => &mut widget.disabled,
			Self::TransferCurveInput(widget) => &mut widget.disabled,
			Self::DropdownInput(widget) => &mut widget.disabled,
			Self::IconButton(widget) => &mut widget.disabled,
			Self::IconLabel(widget) => &mut widget.disabled,
			Self::ParameterExposeButton(widget) => &mut widget.disabled,
			Self::MathExpressionInput(widget) => &mut widget.disabled,
			Self::NumberInput(widget) => &mut widget.disabled,
			Self::ReferencePointInput(widget) => &mut widget.disabled,
			Self::PopoverButton(widget) => &mut widget.disabled,
			Self::RadioInput(widget) => &mut widget.disabled,
			Self::RibbonButton(widget) => &mut widget.disabled,
			Self::SliderInput(widget) => &mut widget.disabled,
			Self::TextAreaInput(widget) => &mut widget.disabled,
			Self::TextButton(widget) => &mut widget.disabled,
			Self::TextInput(widget) => &mut widget.disabled,
			Self::TextLabel(widget) => &mut widget.disabled,
			Self::VisualColorPickersInput(widget) => &mut widget.disabled,
			Self::ImageButton(_) | Self::ImageLabel(_) | Self::ProgressBar(_) | Self::ShortcutLabel(_) | Self::ParameterChainToggle(_) | Self::Separator(_) | Self::WorkingColorsInput(_) => {
				return;
			}
		};
		*disabled = true;
	}
}

/// How a widget claims width within its row, borrowing the model of flexbox. Parts left unset follow the defaults of the layout it appears in.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetSizing {
	/// The width in pixels before growing or shrinking.
	pub basis: Option<u32>,
	/// Whether it widens into spare room in its row.
	pub grow: Option<bool>,
	/// Whether it narrows below its starting width when its row runs out of room.
	pub shrink: Option<bool>,
	/// The narrowest it can be, in pixels.
	pub min_width: Option<u32>,
	/// The widest it can be, in pixels.
	pub max_width: Option<u32>,
}

impl WidgetSizing {
	/// Exactly this many pixels wide, neither growing nor shrinking.
	pub const fn fixed(width: u32) -> Self {
		Self {
			basis: Some(width),
			grow: Some(false),
			shrink: Some(false),
			min_width: Some(width),
			max_width: Some(width),
		}
	}

	/// As wide as its content, neither growing nor shrinking.
	pub const fn hug() -> Self {
		Self {
			basis: None,
			grow: Some(false),
			shrink: Some(false),
			min_width: None,
			max_width: None,
		}
	}

	pub const fn basis(mut self, width: u32) -> Self {
		self.basis = Some(width);
		self
	}

	pub const fn grow(mut self, grow: bool) -> Self {
		self.grow = Some(grow);
		self
	}

	pub const fn shrink(mut self, shrink: bool) -> Self {
		self.shrink = Some(shrink);
		self
	}

	pub const fn min_width(mut self, width: u32) -> Self {
		self.min_width = Some(width);
		self
	}

	pub const fn max_width(mut self, width: u32) -> Self {
		self.max_width = Some(width);
		self
	}
}

/// A single change to part of the UI, containing the location of the change and the new value.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify), tsify(large_number_types_as_bigints))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct WidgetDiff {
	/// A path to the change
	/// e.g. [0, 1, 2] in the Inspector is the first section, second row and third widget.
	/// An empty path [] shows that the entire panel has changed and is sent when the UI is first created.
	#[serde(rename = "widgetPath")]
	pub widget_path: Vec<usize>,
	/// What the specified part of the UI has changed to.
	#[serde(rename = "newValue")]
	pub new_value: DiffUpdate,
}

/// The new value of the UI, sent as part of a diff.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum DiffUpdate {
	#[serde(rename = "layout")]
	Layout(Layout),
	#[serde(rename = "layoutGroup")]
	LayoutGroup(LayoutGroup),
	#[serde(rename = "widget")]
	Widget(WidgetInstance),
}

impl DiffUpdate {
	/// Append the keyboard shortcut to the tooltip where applicable
	pub fn apply_keyboard_shortcut(&mut self, action_input_mapping: &impl Fn(&MessageDiscriminant) -> Option<KeysGroup>, environment: Environment) {
		// Go through each widget to convert `ActionShortcut::Action` to `ActionShortcut::Shortcut` and append the key combination to the widget tooltip
		let convert_tooltip = |widget_instance: &mut WidgetInstance| {
			// Handle all the widgets that have tooltips
			let tooltip_shortcut = match &mut *widget_instance.widget {
				Widget::BreadcrumbTrailButtons(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::CheckboxInput(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::ColorInput(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::DropdownInput(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::IconButton(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::NumberInput(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::ParameterChainToggle(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::ParameterExposeButton(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::PopoverButton(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::TextButton(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::ImageButton(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::ProgressBar(widget) => widget.tooltip_shortcut.as_mut(),
				Widget::ShortcutLabel(widget) => widget.shortcut.as_mut(),
				Widget::IconLabel(_)
				| Widget::ImageLabel(_)
				| Widget::MathExpressionInput(_)
				| Widget::ReferencePointInput(_)
				| Widget::RadioInput(_)
				| Widget::RibbonButton(_)
				| Widget::Separator(_)
				| Widget::TextAreaInput(_)
				| Widget::TextInput(_)
				| Widget::TextLabel(_)
				| Widget::WorkingColorsInput(_)
				| Widget::ColorComparisonInput(_)
				| Widget::ColorPresetsInput(_)
				| Widget::CornerRadiusInput(_)
				| Widget::SliderInput(_)
				| Widget::TransferCurveInput(_)
				| Widget::VisualColorPickersInput(_) => None,
			};

			// Convert `ActionShortcut::Action` to `ActionShortcut::Shortcut`
			if let Some(tooltip_shortcut) = tooltip_shortcut {
				tooltip_shortcut.realize_shortcut(action_input_mapping, environment);
			}

			// Handle RadioInput separately because its tooltips are children of the widget
			if let Widget::RadioInput(radio_input) = &mut *widget_instance.widget {
				for radio_entry_data in &mut radio_input.entries {
					// Convert `ActionShortcut::Action` to `ActionShortcut::Shortcut`
					if let Some(tooltip_shortcut) = radio_entry_data.tooltip_shortcut.as_mut() {
						tooltip_shortcut.realize_shortcut(action_input_mapping, environment);
					}
				}
			}
		};

		// Recursively fill menu list entries with their realized shortcut keys specific to the current bindings and platform
		fn apply_action_shortcut_to_menu_lists(entry_sections: &mut MenuListEntrySections, action_input_mapping: &impl Fn(&MessageDiscriminant) -> Option<KeysGroup>, environment: Environment) {
			for entries in entry_sections {
				for entry in entries {
					// Convert `ActionShortcut::Action` to `ActionShortcut::Shortcut`
					if let Some(tooltip_shortcut) = &mut entry.tooltip_shortcut {
						tooltip_shortcut.realize_shortcut(action_input_mapping, environment);
					}

					// Recursively call this function on the menu's children
					apply_action_shortcut_to_menu_lists(&mut entry.children, action_input_mapping, environment);
				}
			}
		}

		// Apply shortcut conversions to all widgets that have menu lists
		let convert_menu_lists = |widget_instance: &mut WidgetInstance| match &mut *widget_instance.widget {
			Widget::DropdownInput(dropdown_input) => {
				apply_action_shortcut_to_menu_lists(&mut dropdown_input.entries, action_input_mapping, environment);
				dropdown_input.entries_hash = hash_menu_list_entry_sections(&dropdown_input.entries);
			}
			Widget::TextButton(text_button) => {
				apply_action_shortcut_to_menu_lists(&mut text_button.menu_list_children, action_input_mapping, environment);
				text_button.menu_list_children_hash = hash_menu_list_entry_sections(&text_button.menu_list_children);
			}
			_ => {}
		};

		let convert = |widget_instance: &mut WidgetInstance| {
			convert_tooltip(widget_instance);
			convert_menu_lists(widget_instance);
		};

		fn convert_layout_group(layout_group: &mut LayoutGroup, convert: &impl Fn(&mut WidgetInstance)) {
			match layout_group {
				LayoutGroup::Column(WidgetColumn { widgets }) | LayoutGroup::Row(WidgetRow { widgets }) => widgets.iter_mut().for_each(|widget_instance| convert_widget(widget_instance, convert)),
				LayoutGroup::Table(WidgetTable { rows, .. }) => rows.iter_mut().flatten().flatten().for_each(|widget_instance| convert_widget(widget_instance, convert)),
				LayoutGroup::NodeSection(NodeSection { layout, .. }) => layout.0.iter_mut().for_each(|layout_group| convert_layout_group(layout_group, convert)),
			}
		}
		fn convert_widget(widget_instance: &mut WidgetInstance, convert: &impl Fn(&mut WidgetInstance)) {
			convert(widget_instance);
			if let Widget::PopoverButton(popover_button) = &mut *widget_instance.widget {
				popover_button.popover_layout.0.iter_mut().for_each(|layout_group| convert_layout_group(layout_group, convert));
			}
		}

		match self {
			Self::Layout(layout) => layout.0.iter_mut().for_each(|layout_group| convert_layout_group(layout_group, &convert)),
			Self::LayoutGroup(layout_group) => convert_layout_group(layout_group, &convert),
			Self::Widget(widget_instance) => convert_widget(widget_instance, &convert),
		}
	}
}
