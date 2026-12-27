pub trait ChoiceTypeStatic: Sized + Copy + crate::AsU32 + Send + Sync {
	const WIDGET_HINT: ChoiceWidgetHint;
	const DESCRIPTION: Option<&'static str>;
	fn list() -> &'static [&'static [(Self, VariantMetadata)]];
}

pub enum ChoiceWidgetHint {
	Dropdown,
	RadioButtons,
}

/// Translation struct between macro and definition.
#[derive(Clone, Debug)]
pub struct VariantMetadata {
	/// Name as declared in source code.
	pub name: &'static str,

	/// Name to be displayed in UI.
	pub label: &'static str,

	/// User-facing documentation text.
	pub description: Option<&'static str>,

	/// Name of icon to display in radio buttons and such.
	pub icon: Option<&'static str>,
}

/// The name a choice's variant is declared with, for saving it in formats read back with [`choice_from_name`].
pub fn choice_name<T: ChoiceTypeStatic + PartialEq + 'static>(value: T) -> Option<&'static str> {
	T::list()
		.iter()
		.flat_map(|group| group.iter())
		.find(|(variant, _)| *variant == value)
		.map(|(_, metadata)| metadata.name)
}

/// The variant of a choice declared with this name, as written by [`choice_name`].
pub fn choice_from_name<T: ChoiceTypeStatic + 'static>(name: &str) -> Option<T> {
	T::list().iter().flat_map(|group| group.iter()).find(|(_, metadata)| metadata.name == name).map(|(variant, _)| *variant)
}
