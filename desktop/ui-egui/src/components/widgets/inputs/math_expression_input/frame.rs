use super::indices::{slice, unit_of_char};
use super::{Instance, TextRange, paint_field};
use crate::components::editor::{self, TooltipExt};
use crate::components::layout::scrollbar;
use crate::components::widgets::inputs::field_input::{self, text_editing, words};
use crate::stores::tooltip::TooltipContent;
use egui::text::{CCursorRange, LayoutJob};
use egui::{Align2, Color32, Frame, Pos2, Rect, Response, Sense, TextBuffer, TextEdit, Ui, UiBuilder, vec2};

impl Instance<'_> {
	pub(super) fn text_origin(&self) -> Pos2 {
		self.editor.min + self.look.editor_padding.left_top()
	}

	pub(super) fn show(&mut self, ui: &mut Ui) -> Response {
		let disabled = self.props.disabled;

		if self.props.value != self.state.value {
			self.state.value = self.props.value.clone();
			if !self.state.editing {
				self.state.text = self.props.value.clone();
			}
		}

		let (pressed, released, pointer) = ui.input(|input| (input.pointer.any_pressed(), input.pointer.any_released(), input.pointer.interact_pos()));
		let in_rect = |rect: Option<Rect>| rect.zip(pointer).is_some_and(|(rect, pointer)| rect.contains(pointer));
		let pressed_in_menus = pressed && (in_rect(self.state.popover) || in_rect(self.state.completions_menu));
		if pressed {
			self.state.pressing = in_rect(self.state.popover);
			self.state.adjusting = self.state.pressing;
		}
		if released && self.state.pressing {
			self.state.released_at = Some(self.pass);
		}

		if disabled && self.ctx.memory(|memory| memory.has_focus(self.edit_id)) {
			self.ctx.memory_mut(|memory| memory.surrender_focus(self.edit_id));
		}
		self.sync_focus();

		let store = self.store;
		let analysis = store.analyses.get(&self.widget_id.0);
		self.watch_tokens(analysis);
		self.offer_completions(analysis);
		self.write_evaluation(store.evaluations.get(&self.widget_id.0));

		let menu_events = if self.state.focused && !disabled { self.key_input() } else { Vec::new() };
		self.watch_tokens(analysis);

		let content_height = self.content_height();
		self.field = Rect::from_min_size(self.field.min, vec2(self.field.width(), self.field.height().max(content_height)));

		self.editor = paint_field(ui, self.field, self.width, &self.look);

		let selection_before = self.state.selection;
		if self.state.focused
			&& let Some(text) = self.rendered_text()
		{
			words::pass_decimal_points(ui, self.edit_id, text);
		}
		let focused_before = self.ctx.memory(|memory| memory.focused());
		let mut output = self.show_text_edit(ui);
		text_editing::ignore_other_buttons(ui, self.edit_id, focused_before, &mut output);

		if self.state.focused && pressed_in_menus && !self.ctx.memory(|memory| memory.has_focus(self.edit_id)) {
			self.ctx.memory_mut(|memory| memory.request_focus(self.edit_id));
			if self.up_to_date() {
				self.set_selection(self.state.selection);
			}
		}
		// The caret moves ahead of losing focus, when what is still waiting to be typed goes in at the caret
		if self.state.focused
			&& let Some(range) = output.cursor_range
			&& let Some(text) = self.rendered_text()
		{
			let selection = TextRange {
				anchor: unit_of_char(text, range.secondary.index.0),
				focus: unit_of_char(text, range.primary.index.0),
			};
			if selection != selection_before && self.state.selection == selection_before {
				self.state.selection = selection;
				self.state.last_interaction = self.now;
			}
		}
		self.sync_focus();
		self.notify_selection();

		if !disabled
			&& output.response.response.double_clicked()
			&& let Some(pointer) = pointer
		{
			self.on_double_click(pointer);
		}

		self.paint_text(ui, output.cursor_range);
		self.paint_caret(ui, output.cursor_range);
		if self.given_focus {
			self.reveal(ui, output.cursor_range);
		}
		let response = self.tooltips(ui);

		self.show_completions(ui, menu_events);
		self.show_constant(ui);
		self.show_signature(ui);

		self.sync_focus();
		self.notify_selection();

		if let Some(released_at) = self.state.released_at
			&& self.pass > released_at
		{
			self.state.released_at = None;
			self.state.pressing = false;
			if self.ctx.memory(|memory| memory.has_focus(self.edit_id)) {
				self.state.adjusting = false;
			}
		}

		if self.state.focused {
			editor::frame(ui.ctx(), |frame| frame.text_field_focused = true);
			let (from, to) = self.current_selection().ordered();
			if from != to {
				editor::frame(ui.ctx(), |frame| frame.text_field_selection = Some(slice(&self.state.text, from, to).to_string()));
			}
		}
		response
	}

	/// Scrolls the field into view, or only the caret's row of a field too tall to be seen whole.
	fn reveal(&mut self, ui: &Ui, cursor_range: Option<CCursorRange>) {
		let (field, text_top) = (self.field, self.text_origin().y);
		let revealed = match cursor_range {
			Some(range) if field.height() > ui.clip_rect().height() => {
				let layout = self.layout();
				let (row_top, row_bottom) = layout.row_span(layout.galley.layout_from_cursor(range.primary).row);
				Rect::from_x_y_ranges(field.x_range(), text_top + row_top..=text_top + row_bottom)
			}
			_ => field,
		};
		scrollbar::reveal(ui, revealed);
	}

	fn show_text_edit(&mut self, ui: &mut Ui) -> egui::text_edit::TextEditOutput {
		let width = self.width;
		let editor = self.editor;
		let font = self.look.layout.text_style.font_id.clone();
		let galley = self.layout().galley.clone();
		let shown = self.rendered_text().unwrap_or(&self.state.text).to_string();
		let mut buffer = shown.clone();
		let mut layouter = move |ui: &Ui, buffer: &dyn TextBuffer, wrap_width: f32| {
			if buffer.as_str() == shown {
				return galley.clone();
			}
			let job = LayoutJob::simple(buffer.as_str().to_string(), font.clone(), Color32::TRANSPARENT, wrap_width);
			ui.fonts_mut(|fonts| fonts.layout_job(job))
		};

		let mut edit_ui = ui.new_child(UiBuilder::new().id_salt(self.id.with("editor_ui")).max_rect(editor));
		edit_ui.shrink_clip_rect(self.field);
		edit_ui.set_opacity(0.);

		let output = TextEdit::multiline(&mut buffer)
			.id(self.edit_id)
			.frame(Frame::NONE.inner_margin(self.look.editor_padding))
			.font(self.look.layout.text_style.font_id.clone())
			.desired_width(width)
			.desired_rows(1)
			.min_size(editor.size())
			.align(Align2::LEFT_TOP)
			.layouter(&mut layouter)
			.event_filter(field_input::FIELD_EVENT_FILTER)
			.return_key(None)
			.interactive(!self.props.disabled)
			.show(&mut edit_ui);
		let name = if self.props.tooltip_label.is_empty() { "Math Expression" } else { &self.props.tooltip_label };
		output.response.response.clone().accessible_name(name);
		output
	}

	fn notify_selection(&mut self) {
		let current = (self.state.selection, self.state.focused);
		if self.state.notified_selection != Some(current) {
			self.state.notified_selection = Some(current);
			self.on_selection_change();
		}
	}

	fn tooltips(&mut self, ui: &Ui) -> Response {
		let props = self.props;
		let hover = ui.interact(self.field, self.id.with("hover"), Sense::hover());
		let pointer = hover.hover_pos().filter(|_| !props.disabled);
		let token_tooltip = pointer.and_then(|pointer| self.token_tooltip_at(pointer));
		hover.on_hover_tooltip(|| token_tooltip.unwrap_or_else(|| TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut)))
	}

	fn token_tooltip_at(&mut self, pointer: Pos2) -> Option<TooltipContent> {
		let token = self.token_at_point(pointer)?;
		let tooltip = self.tooltip_of(token)?;
		Some(TooltipContent {
			label: tooltip.label.clone(),
			description: tooltip.description.clone(),
			code: tooltip.form.clone().unwrap_or_default(),
			..Default::default()
		})
	}
}
