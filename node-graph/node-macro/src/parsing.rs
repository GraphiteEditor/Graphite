use convert_case::{Case, Casing};
use indoc::{formatdoc, indoc};
use proc_macro2::TokenStream as TokenStream2;
use quote::{ToTokens, format_ident, quote};
use syn::parse::{Parse, ParseStream, Parser};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::token::{Comma, RArrow};
use syn::{
	AttrStyle, Attribute, Error, Expr, FnArg, GenericParam, Ident, ItemFn, Lit, LitFloat, LitInt, LitStr, Meta, Pat, PatIdent, PatType, Path, ReturnType, TraitBound, Type, TypeImplTrait, TypeParam,
	TypeParamBound, Visibility, WhereClause, parse_quote,
};

use crate::codegen::generate_node_code;
use crate::crate_ident::CrateIdent;

#[derive(Clone, Debug)]
pub(crate) struct Implementation {
	pub(crate) input: Type,
	pub(crate) _arrow: RArrow,
	pub(crate) output: Type,
}

#[derive(Debug)]
pub(crate) struct ParsedNodeFn {
	pub(crate) vis: Visibility,
	pub(crate) attributes: NodeFnAttributes,
	pub(crate) fn_name: Ident,
	pub(crate) struct_name: Ident,
	pub(crate) mod_name: Ident,
	pub(crate) fn_generics: Vec<GenericParam>,
	pub(crate) where_clause: Option<WhereClause>,
	pub(crate) input: Input,
	pub(crate) output_type: Type,
	/// The peeled `Item` element of `output_type`, if the node returns `Item<T>`.
	pub(crate) output_element: Option<Type>,
	pub(crate) is_async: bool,
	pub(crate) fields: Vec<ParsedField>,
	pub(crate) body: TokenStream2,
	pub(crate) description: String,
}

/// Boolean node attributes. The registry-facing subset is emitted as `core_types::registry::NodeFlags`, which this proc-macro crate cannot depend on.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct NodeFlags {
	/// Whether the preprocessor should add a Cache node after this node in the generated subnetwork.
	pub(crate) memoize: bool,
	pub(crate) footprint_invariant: bool,
	pub(crate) forwards_input: bool,
	/// Whether this node provides a scope.
	pub(crate) inject_scope: bool,
	pub(crate) skip_impl: bool,
	/// Whether the node refuses placeholder data.
	pub(crate) no_partial: bool,
	pub(crate) transient: bool,
	/// Set on the `Destructure` derive's generated extractor nodes, which take the struct rather than an `Item` or `List`. Not parsed from source.
	pub(crate) destructure_extractor: bool,
	/// Whether type resolution may insert this node on an edge, and how it changes the wire.
	pub(crate) adapter: Option<AdapterKind>,
}

/// Mirrors `core_types::registry::AdapterKind`, which this proc-macro crate cannot depend on.
#[derive(Debug, Clone, Copy)]
pub(crate) enum AdapterKind {
	Conversion,
	Rank,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct NodeFnAttributes {
	/// The category's full name, such as `Raster: Filter`.
	pub(crate) category: Option<LitStr>,
	/// The node's group within its category and its position within that group, counting from 1. Only hidden nodes go without it.
	pub(crate) catalog_position: Option<(u32, u32)>,
	pub(crate) display_name: Option<LitStr>,
	pub(crate) icon: Option<LitStr>,
	pub(crate) keywords: Vec<LitStr>,
	pub(crate) path: Option<Path>,
	pub(crate) inspector_string: Option<LitStr>,
	/// whether to `#[cfg]` gate the node implementation, defaults to None
	pub(crate) cfg: Option<TokenStream2>,
	pub(crate) flags: NodeFlags,
	/// Fn producing an placeholder value used while node evaluation is pending
	pub(crate) placeholder: Option<Path>,
	/// The declaration version, starting at 1 when absent. Bumping it requires a migration from the previous version.
	pub(crate) version: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub enum ParsedValueSource {
	#[default]
	None,
	Default(TokenStream2),
	Scope(Box<Expr>),
	SourceId,
	NodePath,
}

// #[widget(ParsedWidgetOverride::Hidden)]
// #[widget(ParsedWidgetOverride::String = "Some string")]
// #[widget(ParsedWidgetOverride::Custom = "Custom string")]
#[derive(Clone, Debug, Default)]
pub enum ParsedWidgetOverride {
	#[default]
	None,
	Hidden,
	String(LitStr),
	Custom(LitStr),
}

impl Parse for ParsedWidgetOverride {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		// Parse the full path (e.g., ParsedWidgetOverride::Hidden)
		let path: Path = input.parse()?;

		// Ensure the path starts with `ParsedWidgetOverride`
		if path.segments.len() == 2 && path.segments[0].ident == "ParsedWidgetOverride" {
			let variant = &path.segments[1].ident;

			match variant.to_string().as_str() {
				"Hidden" => Ok(ParsedWidgetOverride::Hidden),
				"String" => {
					input.parse::<syn::Token![=]>()?;
					let lit: LitStr = input.parse()?;
					Ok(ParsedWidgetOverride::String(lit))
				}
				"Custom" => {
					input.parse::<syn::Token![=]>()?;
					let lit: LitStr = input.parse()?;
					Ok(ParsedWidgetOverride::Custom(lit))
				}
				_ => Err(Error::new(variant.span(), "Unknown ParsedWidgetOverride variant")),
			}
		} else {
			Err(Error::new(input.span(), "Expected ParsedWidgetOverride::<variant>"))
		}
	}
}

#[derive(Clone, Debug)]
pub struct ParsedField {
	pub pat_ident: PatIdent,
	pub name: Option<LitStr>,
	pub description: String,
	pub widget_override: ParsedWidgetOverride,
	pub ty: ParsedFieldType,
	pub number_display_decimal_places: Option<LitInt>,
	pub number_step: Option<LitFloat>,
	pub unit: Option<LitStr>,
	pub multiline: bool,
	pub progression: bool,
	pub constant: bool,
	pub baked: bool,
	pub is_data_field: bool,
}

impl ParsedField {
	pub(crate) fn hidden(name: &str, ty: Type, value_source: ParsedValueSource) -> Self {
		Self {
			pat_ident: PatIdent {
				attrs: Vec::new(),
				by_ref: None,
				mutability: None,
				ident: Ident::new(name, proc_macro2::Span::call_site()),
				subpat: None,
			},
			name: None,
			description: String::new(),
			widget_override: ParsedWidgetOverride::None,
			ty: ParsedFieldType::classify(RegularParsedField {
				ty,
				exposed: false,
				value_source,
				number_soft_min: None,
				number_soft_max: None,
				number_hard_min: None,
				number_hard_max: None,
				number_mode_range: false,
				implementations: Default::default(),
			}),
			number_display_decimal_places: None,
			number_step: None,
			unit: None,
			multiline: false,
			progression: false,
			constant: false,
			baked: false,
			is_data_field: false,
		}
	}

	/// Whether the field is environment rather than an argument: `#[data]` state, a `#[scope]`-injected wire, or a `#[source_id]` or `#[node_path]` value the compiler fills in.
	/// Environment fields never classify the node, never supply the element-wise frame, and broadcast by clone.
	pub(crate) fn is_environment(&self) -> bool {
		self.is_data_field || matches!(self.ty.value_source(), ParsedValueSource::Scope(_) | ParsedValueSource::SourceId | ParsedValueSource::NodePath)
	}
}

#[derive(Clone, Debug)]
pub enum ParsedFieldType {
	Regular(RegularParsedField),
	/// Declared `Item<T>`: a rank-0 cell carrying element `T`; the field's `ty` keeps the full declared type.
	Item {
		field: RegularParsedField,
		element: Type,
	},
	/// Declared `List<T>`: a whole-list wire carrying element `T`; the field's `ty` keeps the full declared type.
	List {
		field: RegularParsedField,
		element: Type,
	},
	Node(NodeParsedField),
}

/// Extracts `T` from a wrapper type like `Item<T>` or `List<T>`, if the type's outermost segment matches the wrapper name.
fn peel_wrapper(ty: &syn::Type, wrapper: &str) -> Option<syn::Type> {
	let syn::Type::Path(type_path) = ty else { return None };
	let segment = type_path.path.segments.last()?;
	if segment.ident != wrapper {
		return None;
	}

	let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else { return None };
	match arguments.args.first()? {
		syn::GenericArgument::Type(inner) => Some(inner.clone()),
		_ => None,
	}
}

pub(crate) fn peel_item(ty: &syn::Type) -> Option<syn::Type> {
	peel_wrapper(ty, "Item")
}

pub(crate) fn peel_list(ty: &syn::Type) -> Option<syn::Type> {
	peel_wrapper(ty, "List")
}

impl ParsedFieldType {
	/// Classifies a value field by its declared type: `Item<T>` and `List<T>` become the ranked variants carrying
	/// element `T` (the field keeps the full declared type), and anything else stays `Regular`.
	pub(crate) fn classify(field: RegularParsedField) -> ParsedFieldType {
		if let Some(element) = peel_item(&field.ty) {
			ParsedFieldType::Item { field, element }
		} else if let Some(element) = peel_list(&field.ty) {
			ParsedFieldType::List { field, element }
		} else {
			ParsedFieldType::Regular(field)
		}
	}

	/// The shared value-field data, present for every value field (`Regular`, `Item`, `List`) but not a lazy `Node`.
	pub fn regular(&self) -> Option<&RegularParsedField> {
		match self {
			ParsedFieldType::Regular(field) | ParsedFieldType::Item { field, .. } | ParsedFieldType::List { field, .. } => Some(field),
			ParsedFieldType::Node(_) => None,
		}
	}

	pub fn value_source(&self) -> &ParsedValueSource {
		match self {
			ParsedFieldType::Regular(field) | ParsedFieldType::Item { field, .. } | ParsedFieldType::List { field, .. } => &field.value_source,
			ParsedFieldType::Node(field) => &field.value_source,
		}
	}

	/// The element type `T` of a whole-list `List<T>` field, or `None` for any other shape.
	pub fn list_element(&self) -> Option<&Type> {
		match self {
			ParsedFieldType::List { element, .. } => Some(element),
			_ => None,
		}
	}
}

/// A single numeric endpoint within a `#[soft(..)]` or `#[hard(..)]` bounds range.
/// Accepts both integer literals (e.g. `1`, `-1`) and float literals (e.g. `1.`, `-500.`).
#[derive(Clone, Debug)]
pub struct NumberBound {
	is_negative: bool,
	literal: NumberBoundLiteral,
}

#[derive(Clone, Debug)]
enum NumberBoundLiteral {
	Float(LitFloat),
	Int(LitInt),
}

impl NumberBound {
	pub fn to_f64(&self) -> f64 {
		let magnitude = match &self.literal {
			NumberBoundLiteral::Float(lit) => lit.base10_parse::<f64>().unwrap_or_default(),
			NumberBoundLiteral::Int(lit) => lit.base10_parse::<u64>().unwrap_or_default() as f64,
		};
		if self.is_negative { -magnitude } else { magnitude }
	}
}

impl Parse for NumberBound {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		let is_negative = input.peek(syn::Token![-]);
		if is_negative {
			let _: syn::Token![-] = input.parse()?;
		}

		let literal = if input.peek(LitFloat) {
			NumberBoundLiteral::Float(input.parse()?)
		} else if input.peek(LitInt) {
			NumberBoundLiteral::Int(input.parse()?)
		} else {
			return Err(input.error("expected a numeric literal (integer or float)"));
		};

		Ok(NumberBound { is_negative, literal })
	}
}

impl ToTokens for NumberBound {
	fn to_tokens(&self, stream: &mut TokenStream2) {
		match (&self.literal, self.is_negative) {
			(NumberBoundLiteral::Float(lit), false) => lit.to_tokens(stream),
			(NumberBoundLiteral::Float(lit), true) => stream.extend(quote!(-#lit)),
			(NumberBoundLiteral::Int(lit), false) => stream.extend(quote!(#lit as f64)),
			(NumberBoundLiteral::Int(lit), true) => stream.extend(quote!(-(#lit as f64))),
		}
	}
}

/// A pair of numeric bounds parsed from the `#[soft(a..b)]` and `#[hard(a..b)]` attributes.
/// Either endpoint may be omitted for an open-ended bound (`a..` or `..b`), and each endpoint
/// independently accepts an integer or float literal (each cast to `f64`), so a mixed range like
/// `0..3.14159` is valid.
///
/// The operator is always the bare `..`; both endpoints are treated as inclusive (clamping reaches them).
/// Unlike a Rust range there is no `..=` form, `..` is purely this attribute DSL's bounds operator.
#[derive(Clone, Debug)]
pub struct NumberRange {
	start: Option<NumberBound>,
	end: Option<NumberBound>,
}

impl Parse for NumberRange {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		if input.is_empty() {
			return Err(input.error("expected a range like `0..100`, `..100`, or `0..`"));
		}

		// A leading endpoint is present unless the range opens directly into the `..` operator.
		let start = if input.peek(syn::Token![..=]) || input.peek(syn::Token![..]) {
			None
		} else {
			Some(input.parse::<NumberBound>()?)
		};

		// Only the bare `..` is accepted. `..=` is rejected even though both endpoints are inclusive here:
		// this DSL treats `..` as its own bounds operator, deliberately diverging from Rust's range semantics.
		if input.peek(syn::Token![..=]) {
			return Err(input.error("use `..` rather than `..=` for number bounds; both endpoints are always inclusive (e.g. `0..100`)"));
		}
		if !input.peek(syn::Token![..]) {
			return Err(input.error("expected a range like `0..100`, `..100`, or `0..`"));
		}
		input.parse::<syn::Token![..]>()?;

		let end = if input.is_empty() { None } else { Some(input.parse::<NumberBound>()?) };

		if start.is_none() && end.is_none() {
			return Err(input.error("a bounds range must specify at least a lower or upper bound"));
		}

		Ok(NumberRange { start, end })
	}
}

/// a param of any kind, either a concrete type or a generic type with a set of possible types specified via
/// `#[implementation(type)]`
#[derive(Clone, Debug)]
pub struct RegularParsedField {
	pub ty: Type,
	pub exposed: bool,
	pub value_source: ParsedValueSource,
	pub number_soft_min: Option<NumberBound>,
	pub number_soft_max: Option<NumberBound>,
	pub number_hard_min: Option<NumberBound>,
	pub number_hard_max: Option<NumberBound>,
	/// Whether the number input renders as a draggable slider (the `#[range]` attribute) rather than the default increment field.
	pub number_mode_range: bool,
	pub implementations: Punctuated<Type, Comma>,
}

/// a param of `impl Node` with `#[implementation(in -> out)]`
#[derive(Clone, Debug)]
pub struct NodeParsedField {
	pub input_type: Type,
	pub output_type: Type,
	/// The peeled `Item` element of `output_type`, if the lazy input's `Output` is declared `Item<T>`.
	pub output_element: Option<Box<Type>>,
	pub implementations: Punctuated<Implementation, Comma>,
	pub value_source: ParsedValueSource,
}

#[derive(Clone, Debug)]
pub(crate) struct Input {
	pub(crate) pat_ident: PatIdent,
	pub(crate) ty: Type,
	pub(crate) implementations: Punctuated<Type, Comma>,
	pub(crate) context_features: Vec<Ident>,
}

impl Parse for Implementation {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		let input_type: Type = input.parse().map_err(|e| {
			Error::new(
				input.span(),
				formatdoc!(
					"Failed to parse input type for #[implementation(...)]. Expected a valid Rust type.
					Error: {}",
					e,
				),
			)
		})?;
		let arrow: RArrow = input.parse().map_err(|_| {
			Error::new(
				input.span(),
				indoc!(
					"Expected `->` arrow after input type in #[implementations(...)] on a field of type `impl Node`.
					The correct syntax is `InputType -> OutputType`."
				),
			)
		})?;
		let output_type: Type = input.parse().map_err(|e| {
			Error::new(
				input.span(),
				formatdoc!(
					"Failed to parse output type for #[implementation(...)]. Expected a valid Rust type after `->`.
					Error: {}",
					e
				),
			)
		})?;

		Ok(Implementation {
			input: input_type,
			_arrow: arrow,
			output: output_type,
		})
	}
}

impl Parse for NodeFnAttributes {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		let mut category = None;
		let mut catalog_position = None;
		let mut display_name = None;
		let mut icon = None;
		let mut keywords = Vec::new();
		let mut path = None;
		let mut inspector_string = None;
		let mut cfg = None;
		let mut flags = NodeFlags::default();
		let mut placeholder = None;
		let mut version = None;

		let content = input;
		// let content;
		// syn::parenthesized!(content in input);

		let nested = content.call(Punctuated::<Meta, Comma>::parse_terminated)?;
		for meta in nested.iter() {
			let name = meta.path().get_ident().ok_or_else(|| Error::new_spanned(meta.path(), "Node macro expects a known Ident, not a path"))?;
			match name.to_string().as_str() {
				// User-facing category in the node catalog, with its subcategory if it has them, then the node's group within it and position within that group.
				// Dividers separate the groups. Both numbers count from 1, and no two nodes of a category can share the same pair.
				// An empty category, or one starting with `_` for generated nodes, hides the node from the catalog and takes no numbers.
				//
				// Example usage:
				// #[node_macro::node(..., category("Numeric", "Arithmetic", 1, 2), ...)]
				// #[node_macro::node(..., category("Transform", 1, 2), ...)]
				// #[node_macro::node(..., category(""), ...)]
				"category" => {
					let meta = meta.require_list()?;
					if category.is_some() {
						return Err(Error::new_spanned(meta, "Multiple 'category' attributes are not allowed"));
					}
					let (name, position) = parse_category(meta)?;
					category = Some(name);
					catalog_position = position;
				}
				// Override for the display name in the node catalog in place of the auto-generated name taken from the function name with inferred Title Case formatting.
				// Use this if capitalization or formatting needs to be overridden.
				//
				// Example usage:
				// #[node_macro::node(..., name("Request URL"), ...)]
				"name" => {
					let meta = meta.require_list()?;
					if display_name.is_some() {
						return Err(Error::new_spanned(meta, "Multiple 'name' attributes are not allowed"));
					}
					let parsed_name: LitStr = meta.parse_args().map_err(|_| Error::new_spanned(meta, "Expected a string for 'name', e.g., name(\"Cache\")"))?;
					display_name = Some(parsed_name);
				}
				// Name of the icon, from the frontend's icon registry, shown for this node in the node graph.
				//
				// Example usage:
				// #[node_macro::node(..., icon("NodeCircle"), ...)]
				"icon" => {
					let meta = meta.require_list()?;
					if icon.is_some() {
						return Err(Error::new_spanned(meta, "Multiple 'icon' attributes are not allowed"));
					}
					let parsed_icon: LitStr = meta.parse_args().map_err(|_| Error::new_spanned(meta, "Expected a string for 'icon', e.g., icon(\"NodeCircle\")"))?;
					icon = Some(parsed_icon);
				}
				// Other words the node catalog's search also finds this node by, like its names in other apps, ranked below a match on its name.
				//
				// Example usage:
				// #[node_macro::node(..., keywords("Drop Shadow", "Glow"), ...)]
				"keywords" => {
					let meta = meta.require_list()?;
					if !keywords.is_empty() {
						return Err(Error::new_spanned(meta, "Multiple 'keywords' attributes are not allowed"));
					}
					let parsed_keywords = meta
						.parse_args_with(Punctuated::<LitStr, Comma>::parse_terminated)
						.map_err(|_| Error::new_spanned(meta, "Expected strings for 'keywords', e.g., keywords(\"Drop Shadow\", \"Glow\")"))?;
					if parsed_keywords.is_empty() {
						return Err(Error::new_spanned(meta, "Expected at least one string for 'keywords', e.g., keywords(\"Drop Shadow\", \"Glow\")"));
					}
					keywords = parsed_keywords.into_iter().collect();
				}
				// Override for the fully qualified path used by Graphene to identify the node implementation.
				// If not provided, the path will be inferred from the module path and function name.
				// Use this if the node implementation has moved to a different module or crate but a migration to that new path is not desired.
				//
				// Example usage:
				// #[node_macro::node(..., path(core_types::vector), ...)]
				"path" => {
					let meta = meta.require_list()?;
					if path.is_some() {
						return Err(Error::new_spanned(meta, "Multiple 'path' attributes are not allowed"));
					}
					let parsed_path: Path = meta
						.parse_args()
						.map_err(|_| Error::new_spanned(meta, "Expected a valid path for 'path', e.g., path(crate::CacheNode)"))?;
					path = Some(parsed_path);
				}
				// Indicator that the node should allow generic type arguments but skip the automatic generation of concrete type implementations.
				// It allows the type arguments in this node to not include the normally required `#[implementations(...)]` attribute on each generic parameter.
				// Instead, concrete implementations must be manually listed in the Node Registry, or where impossible, produced at runtime by the compile server.
				// This is used by a few advanced nodes that need to support many types where listing them all would be cumbersome or impossible.
				//
				// Example usage:
				// #[node_macro::node(..., skip_impl, ...)]
				"skip_impl" => set_flag(&mut flags.skip_impl, meta, "skip_impl")?,
				// Override UI layout generator function name defined in `node_inspector.rs` that returns a custom Inspector layout for this node.
				// This is used to create custom UI for the input parameters of the node in cases where the defaults generated from the type and attributes are insufficient.
				//
				// Example usage:
				// #[node_macro::node(..., inspector("channel_mixer_inspector"), ...)]
				"inspector" => {
					let meta = meta.require_list()?;
					if inspector_string.is_some() {
						return Err(Error::new_spanned(path, "Multiple 'inspector' attributes are not allowed"));
					}
					let parsed_inspector_string: LitStr = meta
						.parse_args()
						.map_err(|_| Error::new_spanned(meta, "Expected a string for 'inspector', e.g., inspector(\"channel_mixer_inspector\")"))?;

					inspector_string = Some(parsed_inspector_string);
				}
				// Conditional compilation tokens to gate when this node is included in the build.
				//
				// Example usage:
				// #[node_macro::node(..., cfg(feature = "gpu"), ...)]
				"cfg" => {
					if cfg.is_some() {
						return Err(Error::new_spanned(path, "Multiple 'cfg' attributes are not allowed"));
					}
					let meta = meta.require_list()?;
					cfg = Some(meta.tokens.clone());
				}
				// Instructs the preprocessor to insert a Cache node after this node in the generated subnetwork,
				// caching its output across evaluations with identical inputs.
				//
				// Example usage:
				// #[node_macro::node(..., memoize, ...)]
				"memoize" => set_flag(&mut flags.memoize, meta, "memoize")?,
				// Warns at compile time when an upstream node of this node reads the footprint.
				//
				// Example usage:
				// #[node_macro::node(..., footprint_invariant, ...)]
				"footprint_invariant" => set_flag(&mut flags.footprint_invariant, meta, "footprint_invariant")?,
				// Marks the node's output as its first input's value, so a compile-time constant stays constant through it.
				//
				// Example usage:
				// #[node_macro::node(..., forwards_input, ...)]
				"forwards_input" => set_flag(&mut flags.forwards_input, meta, "forwards_input")?,
				// Marks the node as an adapter that type resolution may insert on an edge, either converting the wire's element type or changing its rank.
				//
				// Example usage:
				// #[node_macro::node(..., adapter(conversion), ...)]
				// #[node_macro::node(..., adapter(rank), ...)]
				"adapter" => {
					let meta = meta.require_list()?;
					if flags.adapter.is_some() {
						return Err(Error::new_spanned(meta, "Multiple 'adapter' attributes are not allowed"));
					}
					let kind: Ident = meta
						.parse_args()
						.map_err(|_| Error::new_spanned(meta, "Expected 'conversion' or 'rank' for 'adapter', e.g., adapter(rank)"))?;
					flags.adapter = Some(match kind.to_string().as_str() {
						"conversion" => AdapterKind::Conversion,
						"rank" => AdapterKind::Rank,
						_ => return Err(Error::new_spanned(kind, "Expected 'conversion' or 'rank' for 'adapter', e.g., adapter(rank)")),
					});
				}
				// Instructs the preprocessor to make this node available as a scope.
				// Other nodes can then access it with `#[scope(node::IDENTIFIER)]`.
				//
				// Example usage:
				// #[node_macro::node(..., inject_scope, ...)]
				// The version of the node's declaration. Bump it whenever its inputs or behavior change in a way older documents
				// would load wrongly, and add a migration from the previous version (`cargo run migration new <identifier>`).
				//
				// Example usage:
				// #[node_macro::node(..., version(2), ...)]
				"version" => {
					let meta = meta.require_list()?;
					if version.is_some() {
						return Err(Error::new_spanned(meta, "Multiple 'version' attributes are not allowed"));
					}
					let literal: LitInt = meta.parse_args().map_err(|_| Error::new_spanned(meta, "Expected an integer for 'version', e.g., version(2)"))?;
					let parsed: u32 = literal.base10_parse()?;
					if parsed == 0 {
						return Err(Error::new_spanned(literal, "Versions start at 1"));
					}
					version = Some(parsed);
				}
				"inject_scope" => set_flag(&mut flags.inject_scope, meta, "inject_scope")?,
				// The placeholder value used while a node's evaluation is pending.
				//
				// Example usage:
				// #[node_macro::node(..., placeholder = get_placeholder, ...)]
				"placeholder" => {
					let meta = meta.require_name_value()?;
					if placeholder.is_some() {
						return Err(Error::new_spanned(meta, "Multiple 'placeholder' attributes are not allowed"));
					}
					let parsed_path: Path =
						syn::parse2(meta.value.to_token_stream()).map_err(|_| Error::new_spanned(meta, "Expected a fn path for 'placeholder', e.g., placeholder = get_placeholder"))?;
					placeholder = Some(parsed_path);
				}
				// Maps `Partial` inputs to `Pending`, for nodes where placeholder data makes no sense.
				//
				// Example usage:
				// #[node_macro::node(..., no_partial, ...)]
				"no_partial" => set_flag(&mut flags.no_partial, meta, "no_partial")?,
				// Marks a node that only code inserts into networks at runtime, so users never place it and documents never store it.
				// It replaces 'category', keeps the node out of the node catalog, and exempts it from versions and migrations.
				//
				// Example usage:
				// #[node_macro::node(transient, ...)]
				"transient" => set_flag(&mut flags.transient, meta, "transient")?,
				_ => {
					return Err(Error::new_spanned(
						meta,
						indoc!(
							r#"
							Unsupported attribute in `node`.
							Supported attributes are 'category', 'name', 'icon', 'keywords', 'path', 'skip_impl', 'inspector', 'cfg', 'memoize', 'footprint_invariant', 'forwards_input', 'adapter', 'inject_scope', 'placeholder', 'no_partial', 'transient', and 'version'.
							Example usage:
							#[node_macro::node(..., name("Test Node"), ...)]
							"#
						),
					));
				}
			}
		}

		match (&category, flags.transient) {
			(Some(category), true) => {
				return Err(Error::new_spanned(category, "The attributes 'transient' and 'category' cannot be combined"));
			}
			(None, false) => {
				return Err(Error::new_spanned(
					nested,
					indoc!(
						r#"
						One of the attributes 'category' or 'transient' is required.
						Example usage:
						#[node_macro::node(..., category("Raster", "Filter", 1, 2), ...)]
						"#,
					),
				));
			}
			_ => {}
		}
		if flags.transient
			&& let Some(version) = nested.iter().find(|meta| meta.path().is_ident("version"))
		{
			return Err(Error::new_spanned(version, "The attributes 'transient' and 'version' cannot be combined"));
		}

		Ok(NodeFnAttributes {
			category,
			catalog_position,
			display_name,
			icon,
			keywords,
			path,
			inspector_string,
			cfg,
			flags,
			placeholder,
			version,
		})
	}
}

/// Parses `category("Raster", "Filter", 1, 2)` into the category's full name and the node's group and position in it.
fn parse_category(meta: &syn::MetaList) -> syn::Result<(LitStr, Option<(u32, u32)>)> {
	const USAGE: &str = "Expected a category, its subcategory if it has them, then the node's group and its position in that group, e.g., category(\"Raster\", \"Filter\", 1, 2), or category(\"\") to hide the node from the catalog";
	let usage_error = || Error::new_spanned(meta, USAGE);

	let arguments: Vec<Lit> = meta.parse_args_with(Punctuated::<Lit, Comma>::parse_terminated).map_err(|_| usage_error())?.into_iter().collect();
	let names: Vec<&LitStr> = arguments.iter().map_while(|argument| if let Lit::Str(name) = argument { Some(name) } else { None }).collect();
	let numbers: Vec<u32> = arguments[names.len()..]
		.iter()
		.map(|argument| if let Lit::Int(number) = argument { number.base10_parse() } else { Err(usage_error()) })
		.collect::<syn::Result<_>>()?;

	if let Some(name) = names.iter().find(|name| name.value().contains(':')) {
		return Err(Error::new_spanned(name, "Give the subcategory as its own string, e.g., category(\"Raster\", \"Filter\", 1, 2)"));
	}

	let hidden = names.first().is_some_and(|name| name.value().is_empty() || name.value().starts_with('_'));
	match (names.as_slice(), numbers.as_slice()) {
		([name], []) if hidden => Ok(((*name).clone(), None)),
		([_] | [_, _], [group, position]) if !hidden => {
			if *group == 0 || *position == 0 {
				return Err(Error::new_spanned(meta, "The node's group and its position in that group count from 1"));
			}

			let full_name = names.iter().map(|name| name.value()).collect::<Vec<_>>().join(": ");
			Ok((LitStr::new(&full_name, names[0].span()), Some((*group, *position))))
		}
		_ => Err(usage_error()),
	}
}

fn set_flag(flag: &mut bool, meta: &Meta, name: &str) -> syn::Result<()> {
	let path = meta.require_path_only()?;
	if *flag {
		return Err(Error::new_spanned(path, format!("Multiple '{name}' attributes are not allowed")));
	}
	*flag = true;
	Ok(())
}

pub(crate) fn parse_node_fn(attr: TokenStream2, item: TokenStream2) -> syn::Result<ParsedNodeFn> {
	let attributes = syn::parse2::<NodeFnAttributes>(attr.clone()).map_err(|e| Error::new(e.span(), format!("Failed to parse node_fn attributes:\n{e}")))?;
	let input_fn = syn::parse2::<ItemFn>(item.clone()).map_err(|e| Error::new(e.span(), format!("Failed to parse function: {e}. Make sure it's a valid Rust function.")))?;

	let vis = input_fn.vis;
	let fn_name = input_fn.sig.ident.clone();
	let struct_name = format_ident!("{}", fn_name.to_string().to_case(Case::Pascal));
	let mod_name = fn_name.clone();
	let fn_generics = input_fn.sig.generics.params.into_iter().collect();
	let is_async = input_fn.sig.asyncness.is_some();

	let (input, fields) = parse_inputs(&input_fn.sig.inputs)?;
	let output_type = parse_output(&input_fn.sig.output)?;
	let output_element = peel_item(&output_payload(&output_type));
	let where_clause = input_fn.sig.generics.where_clause;
	let body = input_fn.block.to_token_stream();
	let description = input_fn
		.attrs
		.iter()
		.filter_map(|a| {
			if a.style != AttrStyle::Outer {
				return None;
			}
			let Meta::NameValue(name_val) = &a.meta else { return None };
			if name_val.path.get_ident().map(|x| x.to_string()) != Some("doc".into()) {
				return None;
			}
			let Expr::Lit(expr_lit) = &name_val.value else { return None };
			let Lit::Str(ref text) = expr_lit.lit else { return None };
			Some(text.value().trim().to_string())
		})
		.fold(String::new(), |acc, b| acc + &b + "\n");

	Ok(ParsedNodeFn {
		vis,
		attributes,
		fn_name,
		struct_name,
		mod_name,
		fn_generics,
		input,
		output_type,
		output_element,
		is_async,
		fields,
		where_clause,
		body,
		description,
	})
}

fn parse_inputs(inputs: &Punctuated<FnArg, Comma>) -> syn::Result<(Input, Vec<ParsedField>)> {
	let mut fields = Vec::new();
	let mut input = None;

	for (index, arg) in inputs.iter().enumerate() {
		if let FnArg::Typed(PatType { pat, ty, attrs, .. }) = arg {
			// Call argument
			if index == 0 {
				if extract_attribute(attrs, "default").is_some() {
					return Err(Error::new_spanned(&attrs[0], "Call argument cannot be given a default value".to_string()));
				}
				if extract_attribute(attrs, "expose").is_some() {
					return Err(Error::new_spanned(&attrs[0], "Call argument cannot be exposed".to_string()));
				}
				if let Some(baked) = extract_attribute(attrs, "baked") {
					return Err(Error::new_spanned(baked, "Call argument cannot be #[baked]"));
				}
				let pat_ident = match (**pat).clone() {
					Pat::Ident(pat_ident) => pat_ident,
					Pat::Wild(wild) => PatIdent {
						attrs: wild.attrs,
						by_ref: None,
						mutability: None,
						ident: wild.underscore_token.into(),
						subpat: None,
					},
					_ => continue,
				};

				let implementations = extract_attribute(attrs, "implementations")
					.map(|attr| parse_implementations(attr, &pat_ident.ident))
					.transpose()?
					.unwrap_or_default();
				let context_features = parse_context_feature_idents(ty);
				input = Some(Input {
					pat_ident,
					ty: (**ty).clone(),
					implementations,
					context_features,
				});
			} else if let Pat::Ident(pat_ident) = &**pat {
				let field = parse_field(pat_ident.clone(), (**ty).clone(), attrs).map_err(|e| Error::new_spanned(pat_ident, format!("Failed to parse argument '{}': {}", pat_ident.ident, e)))?;
				fields.push(field);
			} else {
				return Err(Error::new_spanned(pat, "Expected a simple identifier for the field name"));
			}
		} else {
			return Err(Error::new_spanned(arg, "Expected a typed argument (e.g., `x: i32`)"));
		}
	}

	let input = input.ok_or_else(|| Error::new_spanned(inputs, "Expected at least one input argument. The first argument should be the node input type."))?;
	Ok((input, fields))
}

/// Parse context feature identifiers from the trait bounds of a context parameter.
fn parse_context_feature_idents(ty: &Type) -> Vec<Ident> {
	let mut features = Vec::new();

	// Check if this is an impl trait (impl Ctx + ...)
	if let Type::ImplTrait(TypeImplTrait { bounds, .. }) = ty {
		for bound in bounds {
			if let TypeParamBound::Trait(TraitBound { path, .. }) = bound {
				// Extract the last segment of the trait path
				if let Some(segment) = path.segments.last() {
					match segment.ident.to_string().as_str() {
						"ExtractFootprint"
						| "ExtractRealTime"
						| "ExtractAnimationTime"
						| "ExtractPointerPosition"
						| "ExtractPosition"
						| "ExtractIndex"
						| "ExtractVarArgs"
						| "InjectFootprint"
						| "InjectRealTime"
						| "InjectAnimationTime"
						| "InjectPointerPosition"
						| "InjectPosition"
						| "InjectIndex"
						| "InjectVarArgs" => {
							features.push(segment.ident.clone());
						}
						// Skip Modify* traits as they don't affect usage tracking
						// Also ignore other traits like Ctx, ExtractAll, etc.
						_ => {}
					}
				}
			}
		}
	}

	features
}

fn parse_implementations(attr: &Attribute, name: &Ident) -> syn::Result<Punctuated<Type, Comma>> {
	let content: TokenStream2 = attr.parse_args()?;
	let parser = Punctuated::<Type, Comma>::parse_terminated;
	parser.parse2(content.clone()).map_err(|e| {
		let span = e.span(); // Get the span of the error
		Error::new(span, format!("Failed to parse implementations for argument '{name}': {e}"))
	})
}

fn parse_node_implementations<T: Parse>(attr: &Attribute, name: &Ident) -> syn::Result<Punctuated<T, Comma>> {
	let content: TokenStream2 = attr.parse_args()?;
	let parser = Punctuated::<T, Comma>::parse_terminated;
	parser.parse2(content.clone()).map_err(|e| {
		Error::new(
			e.span(),
			formatdoc!(
				"Invalid #[implementations(...)] for argument `{}`.
				Expected a comma-separated list of `InputType -> OutputType` pairs.
				Example: #[implementations(i32 -> f64, String -> Vec<u8>)]
				Error: {}",
				name,
				e
			),
		)
	})
}

fn parse_field(pat_ident: PatIdent, ty: Type, attrs: &[Attribute]) -> syn::Result<ParsedField> {
	let ident = &pat_ident.ident;

	// Checks for the #[data] attribute, indicating that this is a data field rather than an input parameter to the node.
	// Data fields act as internal state, using interior mutability to cache data between node evaluations.
	//
	// Normally, an input parameter is a construction argument to the node that is stored as a field on the node struct.
	// Specifically, its struct field stores the connected upstream node (an evaluatable lambda that returns data of the connection wire's type).
	// By comparison, a data field is also stored as a field on the node struct, allowing it to persist state between evaluations.
	// But it acts as internal state only, not exposed as a parameter in the UI or able to be wired to another node.
	//
	// Nodes implemented using a data field must ensure the persistent state is used in a manner that respects the invariant of idempotence,
	// meaning the node's output is always deterministic whether or not the internal state is present.
	let is_data_field = extract_attribute(attrs, "data").is_some();

	let default_value = extract_attribute(attrs, "default")
		.map(|attr| attr.parse_args().map_err(|e| Error::new_spanned(attr, format!("Invalid `default` value for argument '{ident}': {e}"))))
		.transpose()?;

	let scope = extract_attribute(attrs, "scope")
		.map(|attr| attr.parse_args().map_err(|e| Error::new_spanned(attr, format!("Invalid `scope` value for argument '{ident}': {e}"))))
		.transpose()?;

	let name = extract_attribute(attrs, "name")
		.map(|attr| attr.parse_args().map_err(|e| Error::new_spanned(attr, format!("Invalid `name` value for argument '{ident}': {e}"))))
		.transpose()?;

	let widget_override = extract_attribute(attrs, "widget")
		.map(|attr| {
			attr.parse_args()
				.map_err(|e| Error::new_spanned(attr, format!("Invalid `widget override` value for argument '{ident}': {e}")))
		})
		.transpose()?
		.unwrap_or_default();

	// The `#[slider]` marker puts a slider beside the number input, which `#[slider(wrap)]` makes wrap a typed number past its ends back into them
	let slider = extract_attribute(attrs, "slider");
	let widget_override = match slider {
		None => widget_override,
		Some(attr) if !matches!(widget_override, ParsedWidgetOverride::None) => {
			return Err(Error::new_spanned(attr, format!("Argument '{ident}' can't take both `slider` and `widget`")));
		}
		Some(attr) => {
			let name = match &attr.meta {
				Meta::Path(_) => "slider",
				Meta::List(_) if attr.parse_args::<Ident>().is_ok_and(|mode| mode == "wrap") => "wrapping_slider",
				_ => return Err(Error::new_spanned(attr, format!("Invalid `slider` value for argument '{ident}', which takes nothing or `wrap`"))),
			};
			ParsedWidgetOverride::Custom(LitStr::new(name, attr.span()))
		}
	};

	let exposed = extract_attribute(attrs, "expose").is_some();

	// The `#[constant]` marker makes the compiler reject inputs not fed by a value known at compile time
	let constant = extract_attribute(attrs, "constant").is_some();

	// The `#[baked]` marker has the compiler carry out the effects pending on the input's image before the node gets it
	let baked = extract_attribute(attrs, "baked").is_some();

	// Gives a synchronous node its `SourceId`, as async nodes get it, so it can bump its own generation
	let source_id = extract_attribute(attrs, "source_id").is_some();

	// Gives a node the path of the document node it was placed as
	let node_path = extract_attribute(attrs, "node_path").is_some();

	// Validate data field attributes
	if is_data_field {
		if default_value.is_some() {
			return Err(Error::new_spanned(
				&pat_ident,
				"Data fields (#[data]) cannot have #[default] attribute. They are automatically initialized with Default::default()",
			));
		}
		if scope.is_some() {
			return Err(Error::new_spanned(&pat_ident, "Data fields (#[data]) cannot have #[scope] attribute"));
		}
		if exposed {
			return Err(Error::new_spanned(
				&pat_ident,
				"Data fields (#[data]) cannot be exposed (#[expose]). They are internal state, not node parameters",
			));
		}
		if constant {
			return Err(Error::new_spanned(
				&pat_ident,
				"Data fields (#[data]) cannot be #[constant]. They are internal state, not node parameters",
			));
		}
		if source_id {
			return Err(Error::new_spanned(&pat_ident, "Data fields (#[data]) cannot have #[source_id] attribute"));
		}
		if node_path {
			return Err(Error::new_spanned(&pat_ident, "Data fields (#[data]) cannot have #[node_path] attribute"));
		}
	}
	if source_id && node_path {
		return Err(Error::new_spanned(&pat_ident, "Cannot have both `source_id` and `node_path` attributes"));
	}
	if exposed && (source_id || node_path) {
		return Err(Error::new_spanned(
			&pat_ident,
			"Inputs the compiler fills in (#[source_id] or #[node_path]) cannot be exposed (#[expose]). They aren't set in the graph",
		));
	}
	if exposed && ident.to_string().starts_with('_') {
		return Err(Error::new_spanned(
			&pat_ident,
			"Parameters named with a leading `_` cannot be exposed (#[expose]). They are internal state, which is never exposed to the graph",
		));
	}
	if baked && (is_data_field || scope.is_some() || source_id || node_path) {
		return Err(Error::new_spanned(
			&pat_ident,
			"Only inputs wired in the graph can be #[baked], not #[data], #[scope], #[source_id], or #[node_path] ones",
		));
	}
	// A lazy input (`impl Node<_, Output = Item<Image>>`) is baked too, its node evaluating the bake in the context it chooses
	let baked_type = ty.to_token_stream().to_string().replace(' ', "");
	if baked && baked_type != "Item<Image>" && !(baked_type.starts_with("implNode<") && baked_type.ends_with("Output=Item<Image>>")) {
		return Err(Error::new_spanned(
			&pat_ident,
			"#[baked] applies to `Item<Image>` inputs, eager or lazy, the only type with effects to carry out so far",
		));
	}

	let value_source = match (default_value, scope) {
		(Some(_), Some(_)) => return Err(Error::new_spanned(&pat_ident, "Cannot have both `default` and `scope` attributes")),
		(Some(_), _) | (_, Some(_)) if source_id => return Err(Error::new_spanned(&pat_ident, "`source_id` cannot have a `default` or `scope` attribute")),
		(Some(_), _) | (_, Some(_)) if node_path => return Err(Error::new_spanned(&pat_ident, "`node_path` cannot have a `default` or `scope` attribute")),
		(Some(default_value), _) => ParsedValueSource::Default(default_value),
		(_, Some(scope)) => ParsedValueSource::Scope(Box::new(scope)),
		_ if source_id => ParsedValueSource::SourceId,
		_ if node_path => ParsedValueSource::NodePath,
		_ => ParsedValueSource::None,
	};

	// The slider's interactive extent (`#[soft(a..b)]`) and the enforced clamp (`#[hard(a..b)]`), each an
	// optionally open-ended range. They decompose into the four bound values used by codegen and the UI.
	let number_soft_bounds = extract_attribute(attrs, "soft")
		.map(|attr| {
			attr.parse_args::<NumberRange>()
				.map_err(|e| Error::new_spanned(attr, format!("Invalid `soft` bounds for argument '{ident}': {e}\nUSAGE EXAMPLE: #[soft(0..100)]")))
		})
		.transpose()?;
	let number_hard_bounds = extract_attribute(attrs, "hard")
		.map(|attr| {
			attr.parse_args::<NumberRange>()
				.map_err(|e| Error::new_spanned(attr, format!("Invalid `hard` bounds for argument '{ident}': {e}\nUSAGE EXAMPLE: #[hard(0..100)]")))
		})
		.transpose()?;
	let number_soft_min = number_soft_bounds.as_ref().and_then(|range| range.start.clone());
	let number_soft_max = number_soft_bounds.as_ref().and_then(|range| range.end.clone());
	let number_hard_min = number_hard_bounds.as_ref().and_then(|range| range.start.clone());
	let number_hard_max = number_hard_bounds.as_ref().and_then(|range| range.end.clone());

	// The `#[range]` marker selects the slider widget; its extent is derived from the soft (then hard) bounds.
	let number_mode_range = extract_attribute(attrs, "range").is_some() || slider.is_some();

	// A wrapping slider's period is its soft range
	let wraps = matches!(&widget_override, ParsedWidgetOverride::Custom(name) if name.value() == "wrapping_slider");
	if let Some(attr) = slider.filter(|_| wraps && (number_soft_min.is_none() || number_soft_max.is_none())) {
		return Err(Error::new_spanned(
			attr,
			format!("`slider(wrap)` on argument '{ident}' needs #[soft] bounds at both ends, which set its period"),
		));
	}

	let unit = extract_attribute(attrs, "unit")
		.map(|attr| attr.parse_args::<LitStr>().map_err(|_e| Error::new_spanned(attr, "Expected a unit type as string".to_string())))
		.transpose()?;

	// Widget-selection markers: `#[multiline]` gives a `String` parameter the multi-line text area widget, and `#[progression]`
	// splits a number into fractional-progress and whole-element-number fields
	let multiline = extract_attribute(attrs, "multiline").is_some();
	let progression = extract_attribute(attrs, "progression").is_some();

	let number_display_decimal_places = extract_attribute(attrs, "display_decimal_places")
		.map(|attr| {
			attr.parse_args::<LitInt>().map_err(|e| {
				Error::new_spanned(
					attr,
					format!("Invalid whole number of decimal places for argument '{ident}': {e}\nUSAGE EXAMPLE: #[display_decimal_places(2)]"),
				)
			})
		})
		.transpose()?
		.map(|f| {
			if let Err(e) = f.base10_parse::<u32>() {
				Err(Error::new_spanned(f, format!("Expected a `u32` for `display_decimal_places` for '{ident}': {e}")))
			} else {
				Ok(f)
			}
		})
		.transpose()?;
	let number_step = extract_attribute(attrs, "step")
		.map(|attr| {
			attr.parse_args::<LitFloat>()
				.map_err(|e| Error::new_spanned(attr, format!("Invalid `step` for argument '{ident}': {e}\nUSAGE EXAMPLE: #[step(2.)]")))
		})
		.transpose()?;

	let (is_node, node_input_type, node_output_type) = parse_node_type(&ty);
	let description = attrs
		.iter()
		.filter_map(|a| {
			if a.style != AttrStyle::Outer {
				return None;
			}
			let Meta::NameValue(name_val) = &a.meta else { return None };
			if name_val.path.get_ident().map(|x| x.to_string()) != Some("doc".into()) {
				return None;
			}
			let Expr::Lit(expr_lit) = &name_val.value else { return None };
			let Lit::Str(ref text) = expr_lit.lit else { return None };
			Some(text.value().trim().to_string())
		})
		.fold(String::new(), |acc, b| acc + &b + "\n");

	if is_node {
		// Data fields cannot be impl Node types
		if is_data_field {
			return Err(Error::new_spanned(
				&ty,
				"Data fields (#[data]) cannot be of type `impl Node`. Data fields must be concrete types that implement Default",
			));
		}

		let (input_type, output_type) = node_input_type
			.zip(node_output_type)
			.ok_or_else(|| Error::new_spanned(&ty, "Invalid Node type. Expected `impl Node<Input, Output = OutputType>`"))?;
		if !matches!(&value_source, ParsedValueSource::None | ParsedValueSource::Scope(_)) {
			return Err(Error::new_spanned(&ty, "No default values for `impl Node` allowed"));
		}
		let implementations = extract_attribute(attrs, "implementations")
			.map(|attr| parse_node_implementations(attr, ident))
			.transpose()?
			.unwrap_or_default();

		let output_element = peel_item(&output_type).map(Box::new);

		Ok(ParsedField {
			pat_ident,
			ty: ParsedFieldType::Node(NodeParsedField {
				input_type,
				output_type,
				output_element,
				implementations,
				value_source,
			}),
			name,
			description,
			widget_override,
			number_display_decimal_places,
			number_step,
			unit,
			multiline,
			progression,
			constant,
			baked,
			is_data_field,
		})
	} else {
		let implementations = extract_attribute(attrs, "implementations")
			.map(|attr| parse_implementations(attr, ident))
			.transpose()?
			.unwrap_or_default();

		// Error if a float literal is given for a bound on an integer-typed field
		if is_integer_type(&ty) {
			let bound_attrs = [
				(&number_soft_min, "soft", "lower"),
				(&number_soft_max, "soft", "upper"),
				(&number_hard_min, "hard", "lower"),
				(&number_hard_max, "hard", "upper"),
			];
			for (bound, attr_name, end) in bound_attrs {
				if let Some(NumberBound {
					literal: NumberBoundLiteral::Float(_),
					..
				}) = bound
				{
					return Err(Error::new_spanned(
						&pat_ident,
						format!("The {end} `#[{attr_name}]` bound on `{ident}` is a float literal, but `{ident}` is an integer type. Use an integer literal without a decimal point."),
					));
				}
			}
		}

		Ok(ParsedField {
			pat_ident,
			ty: ParsedFieldType::classify(RegularParsedField {
				exposed,
				number_soft_min,
				number_soft_max,
				number_hard_min,
				number_hard_max,
				number_mode_range,
				ty,
				value_source,
				implementations,
			}),
			name,
			description,
			widget_override,
			number_display_decimal_places,
			number_step,
			unit,
			multiline,
			progression,
			constant,
			baked,
			is_data_field,
		})
	}
}

fn parse_node_type(ty: &Type) -> (bool, Option<Type>, Option<Type>) {
	if let Type::ImplTrait(impl_trait) = ty {
		for bound in &impl_trait.bounds {
			if let syn::TypeParamBound::Trait(trait_bound) = bound
				&& trait_bound.path.segments.last().is_some_and(|seg| seg.ident == "Node")
				&& let syn::PathArguments::AngleBracketed(args) = &trait_bound.path.segments.last().unwrap().arguments
			{
				let input_type = args.args.iter().find_map(|arg| if let syn::GenericArgument::Type(ty) = arg { Some(ty.clone()) } else { None });
				let output_type = args.args.iter().find_map(|arg| {
					if let syn::GenericArgument::AssocType(assoc_type) = arg {
						if assoc_type.ident == "Output" { Some(assoc_type.ty.clone()) } else { None }
					} else {
						None
					}
				});
				return (true, input_type, output_type);
			}
		}
	}
	(false, None, None)
}

fn is_integer_type(ty: &Type) -> bool {
	let Type::Path(type_path) = ty else { return false };
	let Some(segment) = type_path.path.segments.last() else { return false };
	matches!(
		segment.ident.to_string().as_str(),
		"u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128" | "isize"
	)
}

fn parse_output(output: &ReturnType) -> syn::Result<Type> {
	match output {
		ReturnType::Default => Ok(syn::parse_quote!(())),
		ReturnType::Type(_, ty) => Ok((**ty).clone()),
	}
}

fn extract_attribute<'a>(attrs: &'a [Attribute], name: &str) -> Option<&'a Attribute> {
	attrs.iter().find(|attr| attr.path().is_ident(name))
}

// Modify the new_node_fn function to use the code generation
pub fn new_node_fn(attr: TokenStream2, item: TokenStream2) -> syn::Result<TokenStream2> {
	let parsed_node = parse_node_fn(attr, item).map_err(|e| Error::new(e.span(), format!("Failed to parse node function:\n{e}")))?;
	generate_parsed_node_fn(parsed_node)
}

/// Builds one of the `Destructure` derive's extractor nodes, which take the struct rather than an `Item` or `List`, so they are
/// exempt from the ranked-input validation.
pub(crate) fn new_destructure_extractor_fn(attr: TokenStream2, item: TokenStream2) -> syn::Result<TokenStream2> {
	let mut parsed_node = parse_node_fn(attr, item).map_err(|e| Error::new(e.span(), format!("Failed to parse node function:\n{e}")))?;
	parsed_node.attributes.flags.destructure_extractor = true;
	generate_parsed_node_fn(parsed_node)
}

fn generate_parsed_node_fn(mut parsed_node: ParsedNodeFn) -> syn::Result<TokenStream2> {
	let crate_ident = CrateIdent::default();
	parsed_node.replace_impl_trait_in_input();
	crate::validation::validate_node_fn(&parsed_node).map_err(|e| Error::new(e.span(), format!("Validation error:\n{e}")))?;
	generate_node_code(&crate_ident, &parsed_node).map_err(|e| Error::new(e.span(), format!("Failed to generate node code:\n{e}")))
}

impl ParsedNodeFn {
	/// The node's primary: the first argument (non-environment) field, whose declared shape classifies the node
	/// as an element-wise kernel, aggregation, or generator. Returns the field with its index in `fields`.
	pub(crate) fn primary_input_field(&self) -> Option<(usize, &ParsedField)> {
		self.fields.iter().enumerate().find(|(_, field)| !field.is_environment())
	}

	pub fn replace_impl_trait_in_input(&mut self) {
		if let Type::ImplTrait(impl_trait) = self.input.ty.clone() {
			let ident = Ident::new("_Input", impl_trait.span());
			let mut bounds = impl_trait.bounds;
			bounds.push(parse_quote!(Clone));
			self.fn_generics.push(GenericParam::Type(TypeParam {
				attrs: Default::default(),
				ident: ident.clone(),
				colon_token: Some(Default::default()),
				bounds,
				default: None,
			}));
			self.input.ty = parse_quote!(#ident);
			if self.input.implementations.is_empty() {
				self.input.implementations.push(parse_quote!(gcore::Context));
			}
		}
		if self.input.pat_ident.ident == "_" {
			self.input.pat_ident.ident = Ident::new("__ctx", self.input.pat_ident.ident.span());
		}
	}
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum NodeOutputTier {
	/// `-> T`
	Plain,
	/// `-> Result<T, E>` where `E: Into<NodeError>`
	Error,
	/// `-> Result<T, (T, E)>` where `E: Into<NodeError>`
	Fallback,
	/// `-> Result<T, Interrupt>`
	Interrupt,
	/// `-> Poll<T>`
	Poll,
}

pub(crate) fn output_tier(output_type: &Type) -> NodeOutputTier {
	let Type::Path(type_path) = output_type else { return NodeOutputTier::Plain };
	let Some(segment) = type_path.path.segments.last() else { return NodeOutputTier::Plain };
	let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else {
		return NodeOutputTier::Plain;
	};
	match (segment.ident.to_string().as_str(), arguments.args.len()) {
		("Poll", 1) => NodeOutputTier::Poll,
		("Result", 2) => match arguments.args.last() {
			Some(syn::GenericArgument::Type(Type::Tuple(_))) => NodeOutputTier::Fallback,
			Some(syn::GenericArgument::Type(Type::Path(error))) if error.path.segments.last().is_some_and(|segment| segment.ident == "Interrupt") => NodeOutputTier::Interrupt,
			_ => NodeOutputTier::Error,
		},
		_ => NodeOutputTier::Plain,
	}
}

pub(crate) fn output_payload(output_type: &Type) -> Type {
	if output_tier(output_type) == NodeOutputTier::Plain {
		return output_type.clone();
	}
	let Type::Path(type_path) = output_type else { unreachable!() };
	let syn::PathArguments::AngleBracketed(arguments) = &type_path.path.segments.last().unwrap().arguments else {
		unreachable!()
	};
	match arguments.args.first() {
		Some(syn::GenericArgument::Type(payload)) => payload.clone(),
		_ => output_type.clone(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use proc_macro2::Span;
	use quote::{quote, quote_spanned};
	use syn::parse_quote;
	fn pat_ident(name: &str) -> PatIdent {
		PatIdent {
			attrs: Vec::new(),
			by_ref: None,
			mutability: None,
			ident: Ident::new(name, Span::call_site()),
			subpat: None,
		}
	}

	fn assert_parsed_node_fn(parsed: &ParsedNodeFn, expected: &ParsedNodeFn) {
		assert_eq!(parsed.fn_name, expected.fn_name);
		assert_eq!(parsed.struct_name, expected.struct_name);
		assert_eq!(parsed.mod_name, expected.mod_name);
		assert_eq!(parsed.is_async, expected.is_async);
		assert_eq!(format!("{:?}", parsed.input), format!("{:?}", expected.input));
		assert_eq!(format!("{:?}", parsed.output_type), format!("{:?}", expected.output_type));
		assert_eq!(parsed.attributes.category, expected.attributes.category);
		assert_eq!(parsed.attributes.display_name, expected.attributes.display_name);
		assert_eq!(parsed.attributes.path, expected.attributes.path);
		assert_eq!(parsed.attributes.flags.skip_impl, expected.attributes.flags.skip_impl);
		assert_eq!(parsed.fields.len(), expected.fields.len());
		assert_eq!(parsed.description, expected.description);

		for (parsed_field, expected_field) in parsed.fields.iter().zip(expected.fields.iter()) {
			match (parsed_field, expected_field) {
				(
					ParsedField {
						pat_ident: p_name,
						ty: ParsedFieldType::Regular(RegularParsedField {
							ty: p_ty,
							exposed: p_exp,
							value_source: p_default,
							..
						}),
						..
					},
					ParsedField {
						pat_ident: e_name,
						ty: ParsedFieldType::Regular(RegularParsedField {
							ty: e_ty,
							exposed: e_exp,
							value_source: e_default,
							..
						}),
						..
					},
				) => {
					assert_eq!(p_name, e_name);
					assert_eq!(p_exp, e_exp);
					match (p_default, e_default) {
						(ParsedValueSource::None, ParsedValueSource::None) => {}
						(ParsedValueSource::Default(p), ParsedValueSource::Default(e)) => {
							assert_eq!(p.to_token_stream().to_string(), e.to_token_stream().to_string());
						}
						(ParsedValueSource::Scope(p), ParsedValueSource::Scope(e)) => {
							assert_eq!(p.to_token_stream().to_string(), e.to_token_stream().to_string());
						}
						_ => panic!("Mismatched default values"),
					}
					assert_eq!(format!("{p_ty:?}"), format!("{:?}", e_ty));
				}
				(
					ParsedField {
						pat_ident: p_name,
						ty: ParsedFieldType::Node(NodeParsedField {
							input_type: p_input,
							output_type: p_output,
							..
						}),
						..
					},
					ParsedField {
						pat_ident: e_name,
						ty: ParsedFieldType::Node(NodeParsedField {
							input_type: e_input,
							output_type: e_output,
							..
						}),
						..
					},
				) => {
					assert_eq!(p_name, e_name);
					assert_eq!(format!("{p_input:?}"), format!("{:?}", e_input));
					assert_eq!(format!("{p_output:?}"), format!("{:?}", e_output));
				}
				_ => panic!("Mismatched field types"),
			}
		}
	}

	#[test]
	fn test_basic_node() {
		let attr = quote!(category("Math", "Arithmetic", 1, 1), path(core_types::TestNode), skip_impl);
		let input = quote!(
			/// Multi
			/// Line
			fn add(a: f64, b: f64) -> f64 {
				a + b
			}
		);

		let parsed = parse_node_fn(attr, input).unwrap();
		let expected = ParsedNodeFn {
			vis: Visibility::Inherited,
			attributes: NodeFnAttributes {
				category: Some(parse_quote!("Math: Arithmetic")),
				path: Some(parse_quote!(core_types::TestNode)),
				flags: NodeFlags {
					skip_impl: true,
					..Default::default()
				},
				..Default::default()
			},
			fn_name: Ident::new("add", Span::call_site()),
			struct_name: Ident::new("Add", Span::call_site()),
			mod_name: Ident::new("add", Span::call_site()),
			fn_generics: vec![],
			where_clause: None,
			input: Input {
				pat_ident: pat_ident("a"),
				ty: parse_quote!(f64),
				implementations: Punctuated::new(),
				context_features: vec![],
			},
			output_type: parse_quote!(f64),
			output_element: None,
			is_async: false,
			fields: vec![ParsedField {
				pat_ident: pat_ident("b"),
				name: None,
				description: String::new(),
				widget_override: ParsedWidgetOverride::None,
				ty: ParsedFieldType::Regular(RegularParsedField {
					ty: parse_quote!(f64),
					exposed: false,
					value_source: ParsedValueSource::None,
					number_soft_min: None,
					number_soft_max: None,
					number_hard_min: None,
					number_hard_max: None,
					number_mode_range: false,
					implementations: Punctuated::new(),
				}),
				number_display_decimal_places: None,
				number_step: None,
				unit: None,
				multiline: false,
				progression: false,
				constant: false,
				baked: false,
				is_data_field: false,
			}],
			body: TokenStream2::new(),
			description: String::from("Multi\nLine\n"),
		};

		assert_parsed_node_fn(&parsed, &expected);
	}

	#[test]
	fn test_node_with_impl_node() {
		let attr = quote!(category("General", 1, 1));
		let input = quote!(
			/**
				Hello
				World
			*/
			fn transform<T: 'static>(footprint: Footprint, transform_target: impl Node<Footprint, Output = T>, translate: DVec2) -> T {
				// Implementation details...
			}
		);

		let parsed = parse_node_fn(attr, input).unwrap();
		let expected = ParsedNodeFn {
			vis: Visibility::Inherited,
			attributes: NodeFnAttributes {
				category: Some(parse_quote!("General")),
				..Default::default()
			},
			fn_name: Ident::new("transform", Span::call_site()),
			struct_name: Ident::new("Transform", Span::call_site()),
			mod_name: Ident::new("transform", Span::call_site()),
			fn_generics: vec![parse_quote!(T: 'static)],
			where_clause: None,
			input: Input {
				pat_ident: pat_ident("footprint"),
				ty: parse_quote!(Footprint),
				implementations: Punctuated::new(),
				context_features: vec![],
			},
			output_type: parse_quote!(T),
			output_element: None,
			is_async: false,
			fields: vec![
				ParsedField {
					pat_ident: pat_ident("transform_target"),
					name: None,
					description: String::new(),
					widget_override: ParsedWidgetOverride::None,
					ty: ParsedFieldType::Node(NodeParsedField {
						input_type: parse_quote!(Footprint),
						output_type: parse_quote!(T),
						output_element: None,
						implementations: Punctuated::new(),
						value_source: ParsedValueSource::None,
					}),
					number_display_decimal_places: None,
					number_step: None,
					unit: None,
					multiline: false,
					progression: false,
					constant: false,
					baked: false,
					is_data_field: false,
				},
				ParsedField {
					pat_ident: pat_ident("translate"),
					name: None,
					description: String::new(),
					widget_override: ParsedWidgetOverride::None,
					ty: ParsedFieldType::Regular(RegularParsedField {
						ty: parse_quote!(DVec2),
						exposed: false,
						value_source: ParsedValueSource::None,
						number_soft_min: None,
						number_soft_max: None,
						number_hard_min: None,
						number_hard_max: None,
						number_mode_range: false,
						implementations: Punctuated::new(),
					}),
					number_display_decimal_places: None,
					number_step: None,
					unit: None,
					multiline: false,
					progression: false,
					constant: false,
					baked: false,
					is_data_field: false,
				},
			],
			body: TokenStream2::new(),
			description: String::from("Hello\n\t\t\t\tWorld\n"),
		};

		assert_parsed_node_fn(&parsed, &expected);
	}

	#[test]
	fn test_node_with_default_values() {
		let attr = quote!(category("Vector", "Shape", 1, 1));
		let input = quote!(
			/// Test
			fn circle(_: impl Ctx + ExtractFootprint, #[default(50.)] radius: f64) -> Vector {
				// Implementation details...
			}
		);

		let parsed = parse_node_fn(attr, input).unwrap();
		let expected = ParsedNodeFn {
			vis: Visibility::Inherited,
			attributes: NodeFnAttributes {
				category: Some(parse_quote!("Vector: Shape")),
				..Default::default()
			},
			fn_name: Ident::new("circle", Span::call_site()),
			struct_name: Ident::new("Circle", Span::call_site()),
			mod_name: Ident::new("circle", Span::call_site()),
			fn_generics: vec![],
			where_clause: None,
			input: Input {
				pat_ident: pat_ident("_"),
				ty: parse_quote!(impl Ctx + ExtractFootprint),
				implementations: Punctuated::new(),
				context_features: vec![format_ident!("ExtractFootprint")],
			},
			output_type: parse_quote!(Vector),
			output_element: None,
			is_async: false,
			fields: vec![ParsedField {
				pat_ident: pat_ident("radius"),
				name: None,
				description: String::new(),
				widget_override: ParsedWidgetOverride::None,
				ty: ParsedFieldType::Regular(RegularParsedField {
					ty: parse_quote!(f64),
					exposed: false,
					value_source: ParsedValueSource::Default(quote!(50.)),
					number_soft_min: None,
					number_soft_max: None,
					number_hard_min: None,
					number_hard_max: None,
					number_mode_range: false,
					implementations: Punctuated::new(),
				}),
				number_display_decimal_places: None,
				number_step: None,
				unit: None,
				multiline: false,
				progression: false,
				constant: false,
				baked: false,
				is_data_field: false,
			}],
			body: TokenStream2::new(),
			description: "Test\n".into(),
		};

		assert_parsed_node_fn(&parsed, &expected);
	}

	#[test]
	fn test_node_with_implementations() {
		let attr = quote!(category("Raster", "Adjustment", 1, 1));
		let input = quote!(
			fn levels<P: Pixel>(image: List<Raster<P>>, #[implementations(f32, f64)] shadows: f64) -> List<Raster<P>> {
				// Implementation details...
			}
		);

		let parsed = parse_node_fn(attr, input).unwrap();
		let expected = ParsedNodeFn {
			vis: Visibility::Inherited,
			attributes: NodeFnAttributes {
				category: Some(parse_quote!("Raster: Adjustment")),
				..Default::default()
			},
			fn_name: Ident::new("levels", Span::call_site()),
			struct_name: Ident::new("Levels", Span::call_site()),
			mod_name: Ident::new("levels", Span::call_site()),
			fn_generics: vec![parse_quote!(P: Pixel)],
			where_clause: None,
			input: Input {
				pat_ident: pat_ident("image"),
				ty: parse_quote!(List<Raster<P>>),
				implementations: Punctuated::new(),
				context_features: vec![],
			},
			output_type: parse_quote!(List<Raster<P>>),
			output_element: None,
			is_async: false,
			fields: vec![ParsedField {
				pat_ident: pat_ident("shadows"),
				name: None,
				description: String::new(),
				widget_override: ParsedWidgetOverride::None,
				ty: ParsedFieldType::Regular(RegularParsedField {
					ty: parse_quote!(f64),
					exposed: false,
					value_source: ParsedValueSource::None,
					number_soft_min: None,
					number_soft_max: None,
					number_hard_min: None,
					number_hard_max: None,
					number_mode_range: false,
					implementations: {
						let mut p = Punctuated::new();
						p.push(parse_quote!(f32));
						p.push(parse_quote!(f64));
						p
					},
				}),
				number_display_decimal_places: None,
				number_step: None,
				unit: None,
				multiline: false,
				progression: false,
				constant: false,
				baked: false,
				is_data_field: false,
			}],
			body: TokenStream2::new(),
			description: String::new(),
		};

		assert_parsed_node_fn(&parsed, &expected);
	}

	#[test]
	fn test_number_min_max_range_mode() {
		let attr = quote!(category("Math", "Arithmetic", 1, 1), path(core_types::TestNode));
		let input = quote!(
			fn add(
				a: f64,
				/// b
				#[range]
				#[soft(0..100)]
				#[hard(-500..500)]
				b: f64,
			) -> f64 {
				a + b
			}
		);

		let parsed = parse_node_fn(attr, input).unwrap();
		let expected = ParsedNodeFn {
			vis: Visibility::Inherited,
			attributes: NodeFnAttributes {
				category: Some(parse_quote!("Math: Arithmetic")),
				path: Some(parse_quote!(core_types::TestNode)),
				..Default::default()
			},
			fn_name: Ident::new("add", Span::call_site()),
			struct_name: Ident::new("Add", Span::call_site()),
			mod_name: Ident::new("add", Span::call_site()),
			fn_generics: vec![],
			where_clause: None,
			input: Input {
				pat_ident: pat_ident("a"),
				ty: parse_quote!(f64),
				implementations: Punctuated::new(),
				context_features: vec![],
			},
			output_type: parse_quote!(f64),
			output_element: None,
			is_async: false,
			fields: vec![ParsedField {
				pat_ident: pat_ident("b"),
				name: None,
				description: String::from("b"),
				widget_override: ParsedWidgetOverride::None,
				ty: ParsedFieldType::Regular(RegularParsedField {
					ty: parse_quote!(f64),
					exposed: false,
					value_source: ParsedValueSource::None,
					number_soft_min: Some(parse_quote!(0)),
					number_soft_max: Some(parse_quote!(100)),
					number_hard_min: Some(parse_quote!(-500)),
					number_hard_max: Some(parse_quote!(500)),
					number_mode_range: true,
					implementations: Punctuated::new(),
				}),
				number_display_decimal_places: None,
				number_step: None,
				unit: None,
				multiline: false,
				progression: false,
				constant: false,
				baked: false,
				is_data_field: false,
			}],
			body: TokenStream2::new(),
			description: String::new(),
		};

		assert_parsed_node_fn(&parsed, &expected);
	}

	#[test]
	fn test_empty_bounds_range() {
		let attr = quote!(category("Math", "Arithmetic", 1, 1));
		let input = quote!(
			fn add(a: f64, #[soft()] b: f64) -> f64 {
				a + b
			}
		);

		let result = parse_node_fn(attr, input);
		assert!(result.is_err());
		let error_message = result.unwrap_err().to_string();
		assert!(error_message.contains("expected a range like `0..100`, `..100`, or `0..`"));
	}

	#[test]
	fn test_version() {
		let input = quote!(
			fn add(a: f64, b: f64) -> f64 {
				a + b
			}
		);

		let unversioned = parse_node_fn(quote!(category("Math", "Arithmetic", 1, 1)), input.clone()).unwrap();
		assert_eq!(unversioned.attributes.version, None);

		let versioned = parse_node_fn(quote!(category("Math", "Arithmetic", 1, 1), version(3)), input.clone()).unwrap();
		assert_eq!(versioned.attributes.version, Some(3));

		let error_message = parse_node_fn(quote!(category("Math", "Arithmetic", 1, 1), version(0)), input).unwrap_err().to_string();
		assert!(error_message.contains("Versions start at 1"));
	}

	#[test]
	fn test_keywords() {
		let input = quote!(
			fn add(a: f64, b: f64) -> f64 {
				a + b
			}
		);

		let without_keywords = parse_node_fn(quote!(category("Math", "Arithmetic", 1, 1)), input.clone()).unwrap();
		assert!(without_keywords.attributes.keywords.is_empty());

		let with_keywords = parse_node_fn(quote!(category("Math", "Arithmetic", 1, 1), keywords("Sum", "Plus Sign")), input.clone()).unwrap();
		let keywords: Vec<String> = with_keywords.attributes.keywords.iter().map(LitStr::value).collect();
		assert_eq!(keywords, ["Sum", "Plus Sign"]);

		let error_message = parse_node_fn(quote!(category("Math", "Arithmetic", 1, 1), keywords()), input.clone()).unwrap_err().to_string();
		assert!(error_message.contains("Expected at least one string for 'keywords'"));

		let error_message = parse_node_fn(quote!(category("Math", "Arithmetic", 1, 1), keywords("Sum"), keywords("Plus")), input.clone())
			.unwrap_err()
			.to_string();
		assert!(error_message.contains("Multiple 'keywords' attributes are not allowed"));

		let error_message = parse_node_fn(quote!(category("Math", "Arithmetic", 1, 1), keywords(Sum)), input).unwrap_err().to_string();
		assert!(error_message.contains("Expected strings for 'keywords'"));
	}

	#[test]
	fn test_transient() {
		let input = quote!(
			fn add(a: f64, b: f64) -> f64 {
				a + b
			}
		);

		let transient = parse_node_fn(quote!(transient, memoize), input.clone()).unwrap();
		assert!(transient.attributes.flags.transient);
		assert_eq!(transient.attributes.category, None);

		let error_message = parse_node_fn(quote!(transient, category("Math", "Arithmetic", 1, 1)), input.clone()).unwrap_err().to_string();
		assert!(error_message.contains("'transient' and 'category' cannot be combined"));

		let error_message = parse_node_fn(quote!(transient, version(2)), input.clone()).unwrap_err().to_string();
		assert!(error_message.contains("'transient' and 'version' cannot be combined"));

		let error_message = parse_node_fn(quote!(memoize), input).unwrap_err().to_string();
		assert!(error_message.contains("One of the attributes 'category' or 'transient' is required"));
	}

	#[test]
	fn test_async_node() {
		let attr = quote!(category("IO", 1, 1));
		let input = quote!(
			async fn load_image(api: &PlatformEditorApi, #[expose] path: String) -> List<Image> {
				// Implementation details...
			}
		);

		let parsed = parse_node_fn(attr, input).unwrap();
		let expected = ParsedNodeFn {
			vis: Visibility::Inherited,
			attributes: NodeFnAttributes {
				category: Some(parse_quote!("IO")),
				..Default::default()
			},
			fn_name: Ident::new("load_image", Span::call_site()),
			struct_name: Ident::new("LoadImage", Span::call_site()),
			mod_name: Ident::new("load_image", Span::call_site()),
			fn_generics: vec![],
			where_clause: None,
			input: Input {
				pat_ident: pat_ident("api"),
				ty: parse_quote!(&PlatformEditorApi),
				implementations: Punctuated::new(),
				context_features: vec![],
			},
			output_type: parse_quote!(List<Image>),
			output_element: None,
			is_async: true,
			fields: vec![ParsedField {
				pat_ident: pat_ident("path"),
				name: None,
				description: String::new(),
				widget_override: ParsedWidgetOverride::None,
				ty: ParsedFieldType::Regular(RegularParsedField {
					ty: parse_quote!(String),
					exposed: true,
					value_source: ParsedValueSource::None,
					number_soft_min: None,
					number_soft_max: None,
					number_hard_min: None,
					number_hard_max: None,
					number_mode_range: false,
					implementations: Punctuated::new(),
				}),
				number_display_decimal_places: None,
				number_step: None,
				unit: None,
				multiline: false,
				progression: false,
				constant: false,
				baked: false,
				is_data_field: false,
			}],
			body: TokenStream2::new(),
			description: String::new(),
		};

		assert_parsed_node_fn(&parsed, &expected);
	}

	#[test]
	fn test_node_with_custom_name() {
		let attr = quote!(category("Custom", 1, 1), name("CustomNode2"));
		let input = quote!(
			fn custom_node(input: i32) -> i32 {
				input * 2
			}
		);

		let parsed = parse_node_fn(attr, input).unwrap();
		let expected = ParsedNodeFn {
			vis: Visibility::Inherited,
			attributes: NodeFnAttributes {
				category: Some(parse_quote!("Custom")),
				display_name: Some(parse_quote!("CustomNode2")),
				..Default::default()
			},
			fn_name: Ident::new("custom_node", Span::call_site()),
			struct_name: Ident::new("CustomNode", Span::call_site()),
			mod_name: Ident::new("custom_node", Span::call_site()),
			fn_generics: vec![],
			where_clause: None,
			input: Input {
				pat_ident: pat_ident("input"),
				ty: parse_quote!(i32),
				implementations: Punctuated::new(),
				context_features: vec![],
			},
			output_type: parse_quote!(i32),
			output_element: None,
			is_async: false,
			fields: vec![],
			body: TokenStream2::new(),
			description: String::new(),
		};

		assert_parsed_node_fn(&parsed, &expected);
	}

	#[test]
	fn categories_place_visible_nodes_and_only_those() {
		let input = quote!(
			fn add(_: impl Ctx, a: Item<f64>) -> Item<f64> {
				a
			}
		);
		let parse = |attr: TokenStream2| parse_node_fn(attr, input.clone()).map(|parsed| (parsed.attributes.category.unwrap().value(), parsed.attributes.catalog_position));
		let error = |attr: TokenStream2| parse(attr).unwrap_err().to_string();

		assert_eq!(parse(quote!(category("Raster", "Filter", 3, 2))).unwrap(), ("Raster: Filter".to_string(), Some((3, 2))));
		assert_eq!(parse(quote!(category("Transform", 1, 4))).unwrap(), ("Transform".to_string(), Some((1, 4))));
		assert_eq!(parse(quote!(category(""))).unwrap(), (String::new(), None));
		assert_eq!(parse(quote!(category("_Generated"))).unwrap(), ("_Generated".to_string(), None));

		assert!(error(quote!(category("Raster", "Filter"))).contains("its position in that group"));
		assert!(error(quote!(category("Raster", "Filter", 3))).contains("its position in that group"));
		assert!(error(quote!(category("", 1, 1))).contains("its position in that group"));
		assert!(error(quote!(category("Raster", "Filter", 0, 1))).contains("count from 1"));
		assert!(error(quote!(category("Raster: Filter", 1, 1))).contains("as its own string"));
	}

	#[test]
	#[should_panic(expected = "Multiple 'category' attributes are not allowed")]
	fn test_multiple_categories() {
		let attr = quote!(category("Math", "Arithmetic", 1, 1), category("General", 1, 1));
		let input = quote!(
			fn add(a: i32, b: i32) -> i32 {
				a + b
			}
		);
		parse_node_fn(attr, input).unwrap();
	}

	#[test]
	#[should_panic(expected = "Call argument cannot be given a default value")]
	fn test_default_value_for_first_arg() {
		let attr = quote!(category("Invalid", 1, 1));
		let input = quote!(
			fn invalid_node(#[default(())] node: impl Node<(), Output = i32>) -> i32 {
				node.eval(())
			}
		);
		parse_node_fn(attr, input).unwrap();
	}

	#[test]
	#[should_panic(expected = "No default values for `impl Node` allowed")]
	fn test_default_value_for_impl_node() {
		let attr = quote!(category("Invalid", 1, 1));
		let input = quote!(
			fn invalid_node(_: (), #[default(())] node: impl Node<(), Output = i32>) -> i32 {
				node.eval(())
			}
		);
		parse_node_fn(attr, input).unwrap();
	}

	#[test]
	fn test_scope_for_impl_node() {
		let attr = quote!(category(""));
		let input = quote!(
			fn scoped_node(_: impl Ctx, content: Item<f64>, #[scope("pipeline")] pipeline: impl Node<Context<'static>, Output = Item<u32>>) -> Item<f64> {
				content
			}
		);
		let parsed = parse_node_fn(attr, input).unwrap();
		let pipeline = &parsed.fields[1];
		assert!(matches!(pipeline.ty.value_source(), ParsedValueSource::Scope(_)));
		assert!(pipeline.is_environment());
	}

	#[test]
	#[should_panic(expected = "Data fields (#[data]) cannot be #[constant]")]
	fn test_constant_data_field() {
		let attr = quote!(category("Invalid", 1, 1));
		let input = quote!(
			fn invalid_node(
				_: impl Ctx,
				input: i32,
				#[data]
				#[constant]
				cache: i32,
			) -> i32 {
				input
			}
		);
		parse_node_fn(attr, input).unwrap();
	}

	#[test]
	#[should_panic(expected = "#[baked] applies to `Item<Image>` inputs")]
	fn test_baked_input_without_an_image() {
		let attr = quote!(category("Invalid", 1, 1));
		let input = quote!(
			fn invalid_node(_: impl Ctx, #[baked] input: Item<f64>) -> Item<f64> {
				input
			}
		);
		parse_node_fn(attr, input).unwrap();
	}

	#[test]
	#[should_panic(expected = "Call argument cannot be #[baked]")]
	fn test_baked_call_argument() {
		let attr = quote!(category("Invalid", 1, 1));
		let input = quote!(
			fn invalid_node(#[baked] _: impl Ctx, input: Item<f64>) -> Item<f64> {
				input
			}
		);
		parse_node_fn(attr, input).unwrap();
	}

	#[test]
	#[should_panic(expected = "Inputs the compiler fills in (#[source_id] or #[node_path]) cannot be exposed (#[expose])")]
	fn test_exposed_node_path() {
		let attr = quote!(category("Invalid", 1, 1));
		let input = quote!(
			fn invalid_node(
				_: impl Ctx,
				content: Item<f64>,
				#[expose]
				#[node_path]
				node_path: Item<NodeIdPath>,
			) -> Item<f64> {
				content
			}
		);
		parse_node_fn(attr, input).unwrap();
	}

	#[test]
	#[should_panic(expected = "Unsupported attribute in `node`")]
	fn test_unsupported_attribute() {
		let attr = quote!(unsupported("Value"));
		let input = quote!(
			fn test_node(input: i32) -> i32 {
				input
			}
		);
		parse_node_fn(attr, input).unwrap();
	}

	#[test]
	fn test_invalid_implementation_syntax() {
		let attr = quote!(category("Test", 1, 1));
		let input = quote!(
			fn test_node(_: (), #[implementations((Footprint, Color), (Footprint, List<Image>))] input: impl Node<Footprint, Output = T>) -> T {
				// Implementation details...
			}
		);

		let result = parse_node_fn(attr, input);
		assert!(result.is_err());
		let error = result.unwrap_err();
		let error_message = error.to_string();
		assert!(error_message.contains("Invalid #[implementations(...)] for argument `input`"));
		assert!(error_message.contains("Expected a comma-separated list of `InputType -> OutputType` pairs"));
		assert!(error_message.contains("Expected `->` arrow after input type in #[implementations(...)] on a field of type `impl Node`"));
	}

	#[test]
	fn test_implementation_on_first_arg() {
		let attr = quote!(category("Test", 1, 1));

		// Use quote_spanned! to attach a specific span to the problematic part
		let problem_span = Span::call_site(); // You could create a custom span here if needed
		let tuples = quote_spanned!(problem_span=> () ());
		let input = quote! {
			fn test_node(
				#[implementations((), #tuples, Footprint)]
				footprint: F,
				#[implementations(
					() -> List<Image>,
					() -> List<Color>,
					() -> List<Gradient>,
					Footprint -> List<Image>,
					Footprint -> List<Color>,
					Footprint -> List<Gradient>,
				)]
				image: impl Node<F, Output = T>,
			) -> T {
				// Implementation details...
			}
		};

		let result = parse_node_fn(attr, input);
		assert!(result.is_err(), "Expected an error, but parsing succeeded");

		let error = result.unwrap_err();
		let error_string = error.to_string();
		assert!(error_string.contains("Failed to parse implementations for argument 'footprint'"));
		assert!(error_string.contains("expected `,`"));

		// Instead of checking for exact line and column,
		// verify that the error span is the one we specified
		assert_eq!(error.span().start(), problem_span.start());
	}

	#[test]
	fn a_kernel_is_classified_by_its_declared_return_type() {
		let payload: Type = parse_quote!(Item<u32>);
		for (ty, tier) in [
			(parse_quote!(Item<u32>), NodeOutputTier::Plain),
			(parse_quote!(Result<Item<u32>, NodeError>), NodeOutputTier::Error),
			(parse_quote!(Result<Item<u32>, std::num::ParseIntError>), NodeOutputTier::Error),
			(parse_quote!(Result<Item<u32>, Interrupt>), NodeOutputTier::Interrupt),
			(parse_quote!(Result<Item<u32>, (Item<u32>, NodeError)>), NodeOutputTier::Fallback),
			(parse_quote!(Result<Item<u32>, (Item<u32>, std::num::ParseIntError)>), NodeOutputTier::Fallback),
			(parse_quote!(Poll<Item<u32>>), NodeOutputTier::Poll),
		] {
			let ty: Type = ty;
			assert_eq!(output_tier(&ty), tier);
			assert_eq!(output_payload(&ty), payload);
		}
	}
}
