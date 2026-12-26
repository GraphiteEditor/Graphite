use super::indices::slice;
use super::{DocumentedGroup, Instance, Signature};
use crate::components::floating_menus::tooltip;
use crate::stores::tooltip::TooltipContent;
use egui::{Rect, Ui, vec2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{MathExpressionRole, MathExpressionSignature, MathExpressionTooltip};

impl Instance<'_> {
	pub(super) fn brackets_at_caret(&self) -> Option<(usize, usize)> {
		if !self.state.focused {
			return None;
		}
		let selection = self.current_selection();
		let tokens = &self.state.rendered.as_ref()?.tokens;
		if !selection.collapsed() {
			return None;
		}

		let paired = |index: Option<usize>| index.filter(|&index| tokens[index].partner.is_some());
		let before = tokens.iter().position(|token| token.end as usize == selection.focus);
		let after = tokens.iter().position(|token| token.start as usize == selection.focus);
		let bracket = paired(before).or(paired(after))?;
		Some((bracket, tokens[bracket].partner? as usize))
	}

	pub(super) fn highlight_brackets(&mut self) {
		self.state.matched = self.brackets_at_caret();
	}

	fn documented_group_at_caret(&self) -> Option<DocumentedGroup> {
		let tokens = &self.state.rendered.as_ref()?.tokens;
		if !self.state.focused {
			return None;
		}
		let selection = self.current_selection();
		if !selection.collapsed() {
			return None;
		}
		let caret = selection.focus;

		let documented = |index: usize| -> Option<usize> {
			let spelling = slice(&self.state.text, tokens[index].start as usize, tokens[index].end as usize);
			if spelling == "[" {
				return self.tooltip_of(index).is_some().then_some(index);
			}
			let name = index.checked_sub(1)?;
			let is_call = spelling == "(" && tokens[name].role == MathExpressionRole::Function && self.tooltip_of(name).is_some_and(|tooltip| tooltip.signature.is_some());
			is_call.then_some(name)
		};
		let encloses = |index: usize| {
			let token = &tokens[index];
			if token.end as usize > caret {
				return false;
			}
			match token.partner {
				Some(partner) => partner as usize > index && caret <= tokens[partner as usize].start as usize,
				None => true,
			}
		};

		let opener = (0..tokens.len()).rev().find(|&index| documented(index).is_some() && encloses(index))?;
		let name = documented(opener)?;
		let argument = tokens.iter().filter(|token| token.separates == Some(opener as u32) && token.end as usize <= caret).count();
		Some(DocumentedGroup { documented: name, opener, argument })
	}

	pub(super) fn update_signature(&mut self) {
		if !self.up_to_date() {
			return;
		}

		let group = if self.state.signature_open { self.documented_group_at_caret() } else { None };
		let found = group.and_then(|group| {
			let tokens = &self.state.rendered.as_ref()?.tokens;
			let documented_start = tokens.get(group.documented)?.start as usize;
			let closer = tokens.get(group.opener)?.partner.map(|closer| tokens[closer as usize].start as usize);
			let tooltip = self.tooltip_of(group.documented)?;
			let content = TooltipContent {
				label: tooltip.label.clone(),
				description: marked_description(tooltip, group.argument),
				code: signature_code(tooltip, group.argument),
				..Default::default()
			};
			Some((documented_start, closer, content))
		});
		let Some((documented_start, closer, tooltip)) = found else {
			self.close_signature();
			return;
		};

		let end_row = match closer {
			Some(closer) => self.layout().char_row(closer),
			None => {
				let focus = self.current_selection().focus;
				self.layout().caret_row(focus)
			}
		};
		self.state.signature = Some(Signature {
			tooltip,
			bounds: self.bounds_around(documented_start, end_row),
		});
	}

	pub(super) fn close_signature(&mut self) {
		self.state.signature_open = false;
		self.state.signature = None;
	}

	pub(super) fn on_selection_change(&mut self) {
		self.highlight_brackets();
		self.update_signature();
		self.update_constant();
	}

	pub(super) fn show_signature(&self, ui: &Ui) {
		let Some(signature) = &self.state.signature else { return };
		if self.state.completion_open || self.state.constant.is_some() {
			return;
		}
		let bounds = signature.bounds;
		let id = self.id.with(("signature", bounds.left.to_bits(), bounds.top.to_bits(), bounds.bottom.to_bits()));
		let rect = Rect::from_min_max(self.field.min + vec2(bounds.left, bounds.top), self.field.min + vec2(bounds.left, bounds.bottom));
		tooltip::show_given(ui, id, &signature.tooltip, rect);
	}
}

fn marked_parameter(signature: &MathExpressionSignature, argument: usize) -> usize {
	match signature.parameters.last() {
		Some(last) if last == "…" => argument.min(signature.parameters.len() - 1),
		_ => argument,
	}
}

fn marked_description(tooltip: &MathExpressionTooltip, argument: usize) -> String {
	let Some(signature) = &tooltip.signature else { return tooltip.description.clone() };
	let mut lines: Vec<String> = tooltip.description.split('\n').map(str::to_string).collect();

	if let Some(&described) = signature.lines.get(marked_parameter(signature, argument))
		&& (described as usize) < lines.len()
	{
		let line = &mut lines[described as usize];
		if let Some(rest) = line.strip_prefix("• ").filter(|rest| !rest.is_empty()) {
			*line = format!("• **{rest}**");
		}
		return lines.join("\n");
	}

	let pointer = signature.pointers.get(argument);
	let drawing = lines.iter().position(|line| line == "```");
	let (Some(pointer), Some(drawing)) = (pointer, drawing) else { return tooltip.description.clone() };
	let line = drawing + 1 + pointer.line as usize;
	if line >= lines.len() {
		return tooltip.description.clone();
	}

	let Some((byte, character)) = lines[line].char_indices().nth(pointer.column as usize) else {
		return tooltip.description.clone();
	};
	lines[line].replace_range(byte..byte + character.len_utf8(), &pointer.arrow);
	lines.join("\n")
}

fn signature_code(tooltip: &MathExpressionTooltip, argument: usize) -> String {
	let Some(signature) = &tooltip.signature else { return tooltip.form.clone().unwrap_or_default() };

	let marked = marked_parameter(signature, argument);
	let drawn: Vec<String> = signature
		.parameters
		.iter()
		.enumerate()
		.map(|(index, parameter)| if index == marked { format!("**{parameter}**") } else { parameter.clone() })
		.collect();
	let result = if signature.range.is_empty() { String::new() } else { format!(" → {}", signature.range) };
	format!("{}{}{}{result}", signature.opening, drawn.join(&signature.separator), signature.closing)
}

#[cfg(test)]
mod tests {
	use super::*;
	use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MathExpressionPointer;

	fn signature(parameters: &[&str], lines: Vec<u32>, pointers: Vec<MathExpressionPointer>) -> MathExpressionSignature {
		MathExpressionSignature {
			opening: "max(".to_string(),
			parameters: parameters.iter().map(|parameter| parameter.to_string()).collect(),
			separator: ", ".to_string(),
			closing: ")".to_string(),
			range: String::new(),
			pointers,
			lines,
		}
	}

	#[test]
	fn the_argument_being_typed_is_marked() {
		let tooltip = MathExpressionTooltip {
			label: "Maximum".to_string(),
			form: Some("max(a, b)".to_string()),
			description: "The larger.\n• a: the first\n• b: the second".to_string(),
			signature: Some(signature(&["a", "b"], vec![1, 2], Vec::new())),
		};
		assert_eq!(marked_description(&tooltip, 1), "The larger.\n• a: the first\n• **b: the second**");
		assert_eq!(signature_code(&tooltip, 0), "max(**a**, b)");
		assert_eq!(signature_code(&tooltip, 5), "max(a, b)", "an argument past the parameters marks none");

		let variadic = MathExpressionTooltip {
			signature: Some(MathExpressionSignature {
				range: "[0, ∞]".to_string(),
				..signature(&["a", "…"], vec![1, 2], Vec::new())
			}),
			..tooltip.clone()
		};
		assert_eq!(signature_code(&variadic, 4), "max(a, **…**) → [0, ∞]");
		assert_eq!(marked_description(&variadic, 4), "The larger.\n• a: the first\n• **b: the second**");
	}

	#[test]
	fn a_matrix_entry_being_typed_gets_an_arrow() {
		let pointer = MathExpressionPointer {
			line: 1,
			column: 2,
			arrow: "←".to_string(),
		};
		let tooltip = MathExpressionTooltip {
			label: "Matrix".to_string(),
			form: None,
			description: "A matrix.\n```\n[a b]\n[c d]\n```".to_string(),
			signature: Some(signature(&[], Vec::new(), vec![pointer])),
		};
		assert_eq!(marked_description(&tooltip, 0), "A matrix.\n```\n[a b]\n[c←d]\n```");
		assert_eq!(marked_description(&tooltip, 1), tooltip.description, "an entry without a pointer leaves the drawing");
	}
}
