use super::indices::units;
use super::{Completion, Instance, MathExpressionInputEvent, TextRange};
use crate::components::editor;
use crate::components::floating_menus::menu_list::{self, MenuListProps};
use crate::stores::math_expression::MathExpressionAnalysis;
use egui::{Event, Ui};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;

impl Instance<'_> {
	pub(super) fn suggest(&mut self) {
		let selection = self.current_selection();
		if !selection.collapsed() {
			return;
		}

		self.state.constant_open = true;
		self.update_constant();
		if self.state.constant.is_some() {
			self.close_completions();
			return;
		}
		self.state.constant_open = false;

		self.state.completion_asked = Some(self.state.text.clone());
		self.outgoing.push(MathExpressionInputEvent::Analyze {
			source: self.state.text.clone(),
			caret: Some(selection.focus),
			asked: true,
		});
	}

	pub(super) fn offer_completions(&mut self, analysis: Option<&MathExpressionAnalysis>) {
		let Some(asked_text) = &self.state.completion_asked else { return };
		let Some(analysis) = analysis.filter(|analysis| analysis.source == *asked_text && analysis.source == self.state.text) else {
			return;
		};
		self.state.completion_asked = None;

		let Some(offered) = analysis.completions.clone().filter(|offered| offered.entries.iter().flatten().next().is_some()) else {
			self.close_completions();
			return;
		};

		let (start, end) = (offered.start as usize, offered.end as usize);
		self.state.completion = Some(Completion {
			offered,
			text: self.state.text.clone(),
		});
		let last_row = self.layout().char_row(start.max(end.saturating_sub(1)));
		self.state.completion_anchor = self.anchor_at(start, last_row);
		self.state.completion_open = true;
		self.close_signature();
	}

	pub(super) fn close_completions(&mut self) {
		self.state.completion_open = false;
		self.state.completion_asked = None;
	}

	fn accept_completion(&mut self, entry: &MenuListEntry) {
		self.close_completions();
		let Some(range) = self.state.completion.as_ref().filter(|completion| completion.text == self.state.text).map(|completion| TextRange {
			anchor: completion.offered.start as usize,
			focus: completion.offered.end as usize,
		}) else {
			return;
		};

		let (name, call) = entry.value.strip_suffix("()").map_or((entry.value.as_str(), false), |name| (name, true));
		let length = units(name);
		let (anchor, focus) = if name.ends_with('_') {
			(length - 1, length)
		} else if call {
			(length + 1, length + 1)
		} else {
			(length, length)
		};
		self.replace(range, &entry.value, Some(TextRange { anchor, focus }), false);
	}

	pub(super) fn show_completions(&mut self, ui: &mut Ui, menu_events: Vec<Event>) {
		let completion = self.state.completion.as_ref();
		let entries: &[Vec<MenuListEntry>] = completion.map_or(&[], |completion| &completion.offered.entries);
		let active_entry = completion.and_then(|completion| completion.offered.entries.iter().flatten().nth(completion.offered.best as usize));
		let spawner = self.state.completion_anchor.spawner(self.field);
		let props = MenuListProps {
			entries,
			entries_hash: completion.map_or(0, |completion| completion.offered.entries_hash),
			active_entry,
			direction: MenuDirection::Bottom,
			max_height: Some(self.look.completions_max_height),
			monospace: true,
			scrollable_y: true,
			highlight_follows_active_entry: true,
			..Default::default()
		};

		let keyboard = self.ctx.input_mut(|input| {
			let (keyboard, other): (Vec<Event>, Vec<Event>) = std::mem::take(&mut input.events).into_iter().partition(is_keyboard_event);
			input.events = other.into_iter().chain(menu_events).collect();
			keyboard
		});
		let first_menu = editor::frame(ui.ctx(), |frame| frame.floating_menus.len());
		let mut open = self.state.completion_open;
		let output = menu_list::show(ui, self.id.with("completions"), spawner, props, &mut open);
		self.state.completions_menu = editor::frame(ui.ctx(), |frame| frame.floating_menus[first_menu..].last().copied()).filter(|_| open);
		self.ctx.input_mut(|input| {
			input.events.retain(|event| !is_keyboard_event(event));
			input.events.extend(keyboard);
		});

		self.state.completion_open = open;
		if let Some(entry) = output.active_entry {
			self.accept_completion(&entry);
		}
	}
}

fn is_keyboard_event(event: &Event) -> bool {
	matches!(event, Event::Key { .. } | Event::Text(_) | Event::Paste(_) | Event::Copy | Event::Cut | Event::Ime(_))
}
