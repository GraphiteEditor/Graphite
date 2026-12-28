use super::indices::{byte_at, slice, units};
use super::style::MathExpressionInputStyle;
use super::{Constant, ConstantOpened, Evaluating, Instance, MathExpressionInputEvent, TextRange};
use crate::components::editor;
use crate::components::layout::atoms;
use crate::components::layout::floating_menu::{FloatingMenu, MenuType};
use crate::components::layout::place;
use crate::components::widgets::buttons::icon_button;
use crate::components::widgets::inputs::field_input;
use crate::components::widgets::inputs::number_input::{self, Exact, NumberInputEvent};
use crate::components::widgets::labels::separator;
use crate::stores::math_expression::MathExpressionEvaluation;
use crate::utility_functions::decimal::{default_digit, parse_decimal};
use egui::{Align2, Atom, AtomExt, ContainerAtom, Id, IdSalt, Pos2, Sense, TextWrapMode, Ui, vec2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{IconButton, MenuDirection};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::NumberInput;

const NUMBER: &str = "number";
const REVERT: &str = "revert";
const CLOSE: &str = "close";

fn popover_row<'a>(number_width: f32, look: &MathExpressionInputStyle) -> ContainerAtom<'a> {
	let slot = |name: &str, width: f32| Atom::custom(IdSalt::new(name), vec2(width, look.popover_row_height)).atom_align(Align2::LEFT_TOP);
	let icon_size = look.popover_icon_size as f32;
	let mut row = ContainerAtom::new(()).gap(look.popover_gap).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
	row.push_right(slot(NUMBER, number_width));
	row.push_right(Atom::default().atom_size(vec2(separator::RELATED, 0.)));
	row.push_right(slot(REVERT, icon_size));
	row.push_right(slot(CLOSE, icon_size));
	row
}

impl Instance<'_> {
	pub(super) fn update_constant(&mut self) {
		if !self.up_to_date() {
			return;
		}

		let selection = self.state.focused.then(|| self.current_selection());
		let constant_start = self.state.constant.as_ref().map(|constant| constant.start);
		let holds = |start: usize, end: usize| match selection {
			None => Some(start) == constant_start,
			Some(selection) => {
				let (from, to) = selection.ordered();
				start <= from && to <= end
			}
		};
		let rendered = self.state.rendered.as_ref().expect("the text is drawn");
		let token = if self.state.constant_open {
			rendered
				.tokens
				.iter()
				.find(|token| token.literal.as_ref().is_some_and(|literal| holds(literal.start as usize, token.end as usize)))
		} else {
			None
		};
		let found = token.and_then(|token| {
			let literal = token.literal.as_ref()?;
			let written = slice(&self.state.text, literal.start as usize, token.end as usize).to_string();
			let decimal = parse_decimal(&written)?;
			Some((literal.start as usize, token.end as usize, literal.after_operand, written, decimal))
		});
		let Some((start, end, after_operand, written, decimal)) = found else {
			self.close_constant();
			return;
		};

		let digit = match &self.state.constant {
			Some(constant) if constant.start == start || self.state.reverted => constant.digit,
			_ => default_digit(&decimal),
		};
		self.state.reverted = false;
		if constant_start != Some(start) {
			self.state.constant_opened = Some(ConstantOpened {
				text: self.state.text.clone(),
				selection: self.current_selection(),
				start,
			});
		}

		let anchor = match &self.state.constant {
			Some(constant) if self.state.adjusting => constant.anchor,
			_ => {
				let last_row = self.layout().char_row(end.saturating_sub(1));
				self.anchor_at(start, last_row)
			}
		};
		self.state.constant = Some(Constant {
			start,
			end,
			text: written,
			digit,
			after_operand,
			anchor,
		});
	}

	fn constant_changed(&self) -> bool {
		self.state.constant_opened.as_ref().is_some_and(|opened| opened.text != self.state.text)
	}

	pub(super) fn on_double_click(&mut self, pointer: Pos2) {
		if !self.up_to_date() {
			return;
		}
		let Some(index) = self.token_at_point(pointer) else { return };
		let tokens = &self.state.rendered.as_ref().expect("the text is drawn").tokens;
		let clicked = &tokens[index];
		let token = tokens[index..]
			.iter()
			.take(2)
			.find(|token| token.literal.as_ref().is_some_and(|literal| literal.start <= clicked.start));
		let Some((start, end)) = token.and_then(|token| Some((token.literal.as_ref()?.start as usize, token.end as usize))) else {
			return;
		};

		self.set_selection(TextRange { anchor: start, focus: end });
		self.state.constant_open = true;
		self.update_constant();
	}

	pub(super) fn close_constant(&mut self) {
		if self.popover_field_focused() {
			self.focus_editor();
		}
		self.state.constant_open = false;
		self.state.constant = None;
		self.state.constant_opened = None;
		self.state.reverted = false;
	}

	fn revert_constant(&mut self) {
		let Some(opened) = self.state.constant_opened.clone().filter(|opened| opened.text != self.state.text) else {
			return;
		};

		self.push_undo();
		self.state.typing_end = None;
		self.state.text = opened.text;
		self.state.reverted = true;

		if let Some(constant) = &mut self.state.constant {
			constant.start = opened.start;
		}
		if self.state.focused {
			self.request(Some(opened.selection), false);
		} else {
			self.state.held_selection = Some(opened.selection);
			self.request(None, false);
		}
	}

	fn adjust_constant(&mut self, written: &str) {
		let Some(old) = self.state.constant.clone() else { return };

		let parenthesized = written.starts_with('-') && old.after_operand;
		let replacement = if parenthesized { format!("({written})") } else { written.to_string() };
		if replacement == slice(&self.state.text, old.start, old.end) {
			return;
		}

		if !self.state.dragging {
			self.push_undo();
		}
		self.state.typing_end = None;
		let text = &self.state.text;
		self.state.text = format!("{}{replacement}{}", &text[..byte_at(text, old.start)], &text[byte_at(text, old.end)..]);

		let start = old.start + usize::from(parenthesized);
		let end = start + units(written);
		let replacement_units = units(&replacement);
		let moved = |index: usize| {
			if index < old.start {
				index
			} else if index > old.end {
				index + replacement_units - (old.end - old.start)
			} else if index == old.end {
				end
			} else {
				start + (index - old.start).min(units(written))
			}
		};
		let kept = |selection: TextRange| TextRange {
			anchor: moved(selection.anchor),
			focus: moved(selection.focus),
		};

		self.state.constant = Some(Constant {
			start,
			end,
			text: written.to_string(),
			after_operand: old.after_operand && !parenthesized,
			..old
		});
		if self.state.focused {
			let selection = self.state.pending.unwrap_or(self.current_selection());
			self.request(Some(kept(selection)), false);
		} else {
			self.state.held_selection = self.state.held_selection.map(kept);
			self.request(None, false);
		}

		if self.state.dragging {
			self.outgoing.push(MathExpressionInputEvent::UpdateText(self.state.text.clone()));
		}
	}

	fn evaluate_constant(&mut self, source: String) {
		let Some(constant) = &self.state.constant else { return };

		self.state.evaluating = Some(Evaluating {
			source: source.clone(),
			start: constant.start,
			literal: constant.text.clone(),
		});
		self.outgoing.push(MathExpressionInputEvent::Evaluate(source));
	}

	pub(super) fn write_evaluation(&mut self, evaluation: Option<&MathExpressionEvaluation>) {
		let Some(asked) = self.state.evaluating.clone() else { return };
		let Some(evaluation) = evaluation.filter(|evaluation| evaluation.source == asked.source) else {
			return;
		};
		self.state.evaluating = None;

		let on_literal = self.state.constant.as_ref().is_some_and(|constant| constant.start == asked.start && constant.text == asked.literal);
		if let Some(result) = evaluation.result.as_deref().filter(|_| on_literal) {
			self.adjust_constant(result);
		}
	}

	fn start_drag(&mut self) {
		self.push_undo();
		self.state.dragging = true;
		self.outgoing.push(MathExpressionInputEvent::StartHistoryTransaction);
	}

	fn end_drag(&mut self) {
		self.state.dragging = false;
		self.outgoing.push(MathExpressionInputEvent::CommitHistoryTransaction);
	}

	fn number_id(&self) -> Option<Id> {
		let anchor = self.state.constant.as_ref()?.anchor;
		Some(self.id.with(("constant", anchor.left.to_bits(), anchor.bottom.to_bits())))
	}

	pub(super) fn popover_field_focused(&self) -> bool {
		self.number_id().is_some_and(|id| field_input::has_focus(&self.ctx, id.with("number")))
	}

	pub(super) fn show_constant(&mut self, ui: &mut Ui) {
		self.state.popover = None;
		if self.state.completion_open {
			return;
		}
		let (Some(constant), Some(base)) = (self.state.constant.as_ref(), self.number_id()) else { return };

		let spawner = constant.anchor.spawner(self.field);
		let menu = FloatingMenu::new(base.with("popover"), spawner, MenuType::Popover, MenuDirection::Bottom)
			.no_tail()
			.start_aligned()
			.kept_open()
			.window_edge_margin(0.);

		let changed = self.constant_changed();
		let look = &self.look;
		let first_menu = editor::frame(ui.ctx(), |frame| frame.floating_menus.len());
		let shown = menu.show(ui, &mut true, |ui| {
			let number_width = (units(&constant.text) * 8 + 64).max(120) as f32;
			let row = popover_row(number_width, look);
			let (rect, _) = ui.allocate_exact_size(atoms::natural_size(ui, row.clone()), Sense::hover());
			let slots = row.measure(ui, rect.size()).paint_at(ui, rect);
			let slot = |name: &str| atoms::custom_rect(&slots, IdSalt::new(name)).expect("the row holds its widgets");

			let number = NumberInput::default();
			let exact = Exact {
				text: &constant.text,
				digit: constant.digit,
			};
			let events = place(ui, slot(NUMBER), |ui| number_input::NumberInput::new(base.with("number"), &number).exact(exact).show(ui)).events;

			let button = |icon: &str, disabled: bool, label: &str, description: &str| IconButton {
				icon: icon.to_string(),
				size: look.popover_icon_size,
				disabled,
				tooltip_label: label.to_string(),
				tooltip_description: description.to_string(),
				..Default::default()
			};
			let revert = place(ui, slot(REVERT), |ui| {
				ui.add(icon_button::IconButton::new(
					base.with("revert"),
					&button("HistoryUndo", !changed, "Revert", "Restore the initial value."),
				))
			})
			.clicked();
			let close = if changed {
				button("Checkmark", false, "Confirm", "")
			} else {
				button("CloseX", false, "Close", "")
			};
			let close = place(ui, slot(CLOSE), |ui| ui.add(icon_button::IconButton::new(base.with("close"), &close))).clicked();
			(events, revert, close)
		});
		self.state.popover = editor::frame(ui.ctx(), |frame| frame.floating_menus[first_menu..].last().copied());

		let Some((events, revert, close)) = shown else { return };
		for event in events {
			match event {
				NumberInputEvent::ExactValue(written) => self.adjust_constant(&written),
				NumberInputEvent::CommitText(source) => self.evaluate_constant(source),
				NumberInputEvent::Digit(digit) => {
					if let Some(constant) = &mut self.state.constant {
						constant.digit = digit;
					}
				}
				NumberInputEvent::StartHistoryTransaction => self.start_drag(),
				NumberInputEvent::CommitHistoryTransaction => self.end_drag(),
				NumberInputEvent::PointerLock => self.outgoing.push(MathExpressionInputEvent::PointerLock),
				NumberInputEvent::Value(_) | NumberInputEvent::IncrementCallback(_) => {}
			}
		}
		if revert {
			self.revert_constant();
		}
		if close {
			self.close_constant();
		}
	}
}

#[cfg(test)]
mod tests {
	use super::super::style::look;
	use super::super::tests::themed;
	use super::*;
	use egui::{Rect, pos2};

	#[test]
	fn the_popover_row_is_the_number_a_gap_and_two_icon_buttons() {
		themed(|ui| {
			let look = look(ui, false);
			let size = atoms::natural_size(ui, popover_row(120., &look));
			assert_eq!(size, vec2(120. + 4. + 2. * 24., 24.));

			let row = Rect::from_min_size(pos2(100.5, 50.25), size);
			let slots = popover_row(120., &look).measure(ui, row.size()).paint_at(ui, row);
			let slot = |name: &str| atoms::custom_rect(&slots, IdSalt::new(name));
			let number = Rect::from_min_size(row.min, vec2(120., row.height()));
			let revert = Rect::from_min_size(pos2(number.max.x + 4., row.min.y), vec2(24., row.height()));
			assert_eq!((slot(NUMBER), slot(REVERT), slot(CLOSE)), (Some(number), Some(revert), Some(revert.translate(vec2(24., 0.)))));
		});
	}
}
