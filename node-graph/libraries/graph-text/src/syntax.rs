//! The grammar of graph text, parsed with syn from the tokens of a `graph!` invocation or a clipboard string.

use proc_macro2::{Span, TokenStream};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Error, Ident, Lit, LitInt, LitStr, Token, braced, bracketed, parenthesized};

/// The syntax version this parser reads, from the `#![syntax(N)]` header.
pub const SYNTAX_VERSION: u32 = 1;

/// A whole graph text: its header, its `use` section, and the graph it defines.
pub struct Source {
	pub uses: Vec<Use>,
	pub graph: GraphItem,
}

/// One node or graph named by the `use` section, like `math_nodes::add@1`.
pub struct Use {
	pub module: Vec<Ident>,
	pub name: Ident,
	pub version: u32,
	pub alias: Option<Ident>,
}

impl Use {
	/// The name the body calls it by.
	pub fn local_name(&self) -> &Ident {
		self.alias.as_ref().unwrap_or(&self.name)
	}

	pub fn module_path(&self) -> String {
		self.module.iter().map(Ident::to_string).collect::<Vec<_>>().join("::")
	}
}

/// An attribute item like `category("Graphic")`, `layer`, or `doc = "…"`. One `#[...]` can hold several, separated by commas.
pub struct Attribute {
	pub name: Ident,
	pub arguments: AttributeArguments,
}

pub enum AttributeArguments {
	None,
	List(TokenStream),
	Value(Lit),
}

impl Attribute {
	/// The parenthesized arguments, or an error naming the attribute if it has none.
	pub fn list(&self) -> syn::Result<TokenStream> {
		match &self.arguments {
			AttributeArguments::List(tokens) => Ok(tokens.clone()),
			_ => Err(Error::new(self.name.span(), format!("`{}` takes arguments in parentheses", self.name))),
		}
	}

	/// An error unless the attribute is written without arguments.
	pub fn flag(&self) -> syn::Result<()> {
		match &self.arguments {
			AttributeArguments::None => Ok(()),
			_ => Err(Error::new(self.name.span(), format!("`{}` takes no arguments", self.name))),
		}
	}

	pub fn string(&self) -> syn::Result<String> {
		syn::parse2::<LitStr>(self.list()?).map(|literal| literal.value())
	}
}

pub struct GraphItem {
	pub attributes: Vec<Attribute>,
	pub name: Ident,
	pub version: u32,
	pub imports: Vec<Import>,
	pub exports: Vec<Export>,
	pub bindings: Vec<Binding>,
	/// The final expression, which gives one value per export.
	pub result: Expression,
}

pub struct Import {
	pub attributes: Vec<Attribute>,
	/// The import's name, or `None` for an unused primary import written `_`.
	pub name: Option<Ident>,
}

pub struct Export {
	pub attributes: Vec<Attribute>,
	pub name: Ident,
}

pub struct Binding {
	pub name: Ident,
	pub value: Expression,
}

pub enum Expression {
	Name(Ident),
	Value(Value),
	Call(Call),
	/// `upstream >> downstream`, which feeds the upstream into the downstream node's primary input.
	Feed {
		upstream: Box<Expression>,
		downstream: Box<Expression>,
		span: Span,
	},
	/// A node's output chosen by name, like `.captures`.
	Output {
		node: Box<Expression>,
		output: Ident,
	},
	Tuple {
		elements: Vec<Expression>,
		span: Span,
	},
}

impl Expression {
	pub fn span(&self) -> Span {
		match self {
			Self::Name(name) => name.span(),
			Self::Value(value) => value.span,
			Self::Call(call) => call.name.span(),
			Self::Feed { span, .. } | Self::Tuple { span, .. } => *span,
			Self::Output { output, .. } => output.span(),
		}
	}
}

pub struct Value {
	pub kind: ValueKind,
	pub span: Span,
}

pub enum ValueKind {
	Integer(i64),
	Number(f64),
	Bool(bool),
	String(String),
	Vec2(f64, f64),
}

pub struct Call {
	pub name: Ident,
	pub arguments: Vec<Argument>,
	pub states: Vec<State>,
}

pub struct Argument {
	pub attributes: Vec<Attribute>,
	/// The parameter set by `parameter = value`, or `None` for a positional argument, which for a node is the shorthand `name`.
	pub parameter: Option<Ident>,
	pub value: Expression,
}

/// A node state method after a call, like `.offset(0, 2)`.
pub struct State {
	pub kind: StateKind,
	pub span: Span,
}

#[derive(Clone, PartialEq)]
pub enum StateKind {
	At(i32, i32),
	Offset(i32, i32),
	Named(String),
	Hidden,
	Locked,
	Pinned,
	Layer,
}

impl Parse for Source {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		parse_header(input)?;

		let mut uses = Vec::new();
		while input.peek(Token![use]) {
			uses.extend(parse_use(input)?);
		}

		let graph = input.parse()?;
		if !input.is_empty() {
			return Err(input.error("Graph text defines one graph"));
		}

		Ok(Self { uses, graph })
	}
}

/// Reads `#![syntax(N)]`, which every graph text starts with.
fn parse_header(input: ParseStream) -> syn::Result<()> {
	if !(input.peek(Token![#]) && input.peek2(Token![!])) {
		return Err(input.error(format!("Graph text starts with its syntax version, like `#![syntax({SYNTAX_VERSION})]`")));
	}
	input.parse::<Token![#]>()?;
	input.parse::<Token![!]>()?;

	let content;
	bracketed!(content in input);
	let name: Ident = content.parse()?;
	if name != "syntax" {
		return Err(Error::new(name.span(), "The header is `#![syntax(N)]`"));
	}

	let arguments;
	parenthesized!(arguments in content);
	let literal: LitInt = arguments.parse()?;
	let version: u32 = literal.base10_parse()?;
	if version != SYNTAX_VERSION {
		return Err(Error::new(literal.span(), format!("Syntax version {version} isn't supported, only {SYNTAX_VERSION} is")));
	}

	Ok(())
}

/// Reads `use path::name@N;` or `use path::{a@N, b@N as c};`.
fn parse_use(input: ParseStream) -> syn::Result<Vec<Use>> {
	let use_token: Token![use] = input.parse()?;

	let mut module = Vec::new();
	let entries = loop {
		if input.peek(syn::token::Brace) {
			let content;
			braced!(content in input);
			break Punctuated::<UseEntry, Token![,]>::parse_terminated(&content)?.into_iter().collect::<Vec<_>>();
		}

		let segment: Ident = input.parse()?;
		if input.peek(Token![::]) {
			input.parse::<Token![::]>()?;
			module.push(segment);
		} else {
			break vec![UseEntry::parse_after_name(segment, input)?];
		}
	};
	input.parse::<Token![;]>()?;

	if module.is_empty() {
		return Err(Error::new(use_token.span, "Name a node by its full path, like `use math_nodes::add@1;`"));
	}

	Ok(entries
		.into_iter()
		.map(|entry| Use {
			module: module.clone(),
			name: entry.name,
			version: entry.version,
			alias: entry.alias,
		})
		.collect())
}

struct UseEntry {
	name: Ident,
	version: u32,
	alias: Option<Ident>,
}

impl UseEntry {
	fn parse_after_name(name: Ident, input: ParseStream) -> syn::Result<Self> {
		let version = parse_version(input)?;
		let alias = if input.peek(Token![as]) {
			input.parse::<Token![as]>()?;
			Some(input.parse()?)
		} else {
			None
		};
		Ok(Self { name, version, alias })
	}
}

impl Parse for UseEntry {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		let name = input.parse()?;
		Self::parse_after_name(name, input)
	}
}

/// Reads `@N`, the version a node or graph is declared or used at.
fn parse_version(input: ParseStream) -> syn::Result<u32> {
	if !input.peek(Token![@]) {
		return Err(input.error("Give the version, like `@1`"));
	}
	input.parse::<Token![@]>()?;

	let literal: LitInt = input.parse()?;
	if !literal.suffix().is_empty() {
		return Err(Error::new(literal.span(), "Write the version without a type suffix"));
	}
	let version: u32 = literal.base10_parse()?;
	if version == 0 {
		return Err(Error::new(literal.span(), "Versions start at 1"));
	}
	Ok(version)
}

/// Reads any number of `#[...]` groups, each holding comma-separated attribute items.
fn parse_attributes(input: ParseStream) -> syn::Result<Vec<Attribute>> {
	let mut attributes = Vec::new();

	while input.peek(Token![#]) && !input.peek2(Token![!]) {
		input.parse::<Token![#]>()?;
		let content;
		bracketed!(content in input);

		while !content.is_empty() {
			let name = content.call(Ident::parse_any)?;
			let arguments = if content.peek(syn::token::Paren) {
				let arguments;
				parenthesized!(arguments in content);
				AttributeArguments::List(arguments.parse()?)
			} else if content.peek(Token![=]) {
				content.parse::<Token![=]>()?;
				AttributeArguments::Value(content.parse()?)
			} else {
				AttributeArguments::None
			};
			attributes.push(Attribute { name, arguments });

			if content.is_empty() {
				break;
			}
			content.parse::<Token![,]>()?;
		}
	}

	Ok(attributes)
}

/// The `///` lines among the attributes, each trimmed and joined by line breaks.
pub fn doc_comment(attributes: &[Attribute]) -> String {
	attributes
		.iter()
		.filter(|attribute| attribute.name == "doc")
		.filter_map(|attribute| match &attribute.arguments {
			AttributeArguments::Value(Lit::Str(text)) => Some(text.value().trim().to_string()),
			_ => None,
		})
		.collect::<Vec<_>>()
		.join("\n")
		.trim()
		.to_string()
}

impl Parse for GraphItem {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		let attributes = parse_attributes(input)?;
		input.parse::<Token![fn]>()?;
		let name: Ident = input.parse()?;
		let version = parse_version(input)?;

		let parameters;
		parenthesized!(parameters in input);
		let imports = Punctuated::<Import, Token![,]>::parse_terminated(&parameters)?.into_iter().collect();

		input.parse::<Token![->]>()?;
		let exports: Vec<Export> = if input.peek(syn::token::Paren) {
			let content;
			parenthesized!(content in input);
			Punctuated::<Export, Token![,]>::parse_terminated(&content)?.into_iter().collect()
		} else {
			vec![input.parse()?]
		};
		if exports.is_empty() {
			return Err(Error::new(name.span(), "Name at least one export, like `-> (out)`"));
		}

		let body;
		braced!(body in input);
		let mut bindings = Vec::new();
		while body.peek(Token![let]) {
			bindings.push(body.parse()?);
		}

		if body.is_empty() {
			return Err(Error::new(name.span(), "A graph ends its body with one value per export"));
		}
		let result = parse_expression(&body)?;
		if body.peek(Token![;]) {
			return Err(body.error("The graph ends with its exports, written without a semicolon"));
		}
		if !body.is_empty() {
			return Err(body.error("Each statement in a graph is a `let` binding, followed by the exports it ends with"));
		}

		Ok(Self {
			attributes,
			name,
			version,
			imports,
			exports,
			bindings,
			result,
		})
	}
}

impl Parse for Import {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		let attributes = parse_attributes(input)?;
		let name = if input.peek(Token![_]) {
			input.parse::<Token![_]>()?;
			None
		} else {
			Some(input.parse()?)
		};
		if input.peek(Token![:]) {
			return Err(input.error("Imports take no type, since it's inferred from the inputs they feed"));
		}

		Ok(Self { attributes, name })
	}
}

impl Parse for Export {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		let attributes = parse_attributes(input)?;
		let name = input.call(Ident::parse_any)?;
		Ok(Self { attributes, name })
	}
}

impl Parse for Binding {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		input.parse::<Token![let]>()?;
		let name = input.parse()?;
		input.parse::<Token![=]>()?;
		let value = parse_expression(input)?;
		input.parse::<Token![;]>()?;
		Ok(Self { name, value })
	}
}

impl Parse for Expression {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		parse_expression(input)
	}
}

/// Reads a chain of `>>`, which binds loosest and groups from the left.
fn parse_expression(input: ParseStream) -> syn::Result<Expression> {
	let mut expression = parse_postfix(input)?;

	while input.peek(Token![>>]) {
		let token: Token![>>] = input.parse()?;
		let downstream = parse_postfix(input)?;
		expression = Expression::Feed {
			upstream: Box::new(expression),
			downstream: Box::new(downstream),
			span: token.span(),
		};
	}

	Ok(expression)
}

/// Reads a primary expression followed by node state methods and output choices.
fn parse_postfix(input: ParseStream) -> syn::Result<Expression> {
	let mut expression = parse_primary(input)?;

	while input.peek(Token![.]) && !input.peek(Token![..]) {
		input.parse::<Token![.]>()?;
		let name = input.call(Ident::parse_any)?;

		if !input.peek(syn::token::Paren) {
			if matches!(expression, Expression::Output { .. }) {
				return Err(Error::new(name.span(), "An output is already chosen here"));
			}
			expression = Expression::Output {
				node: Box::new(expression),
				output: name,
			};
			continue;
		}

		let arguments;
		parenthesized!(arguments in input);
		let call = match &mut expression {
			Expression::Call(call) => call,
			Expression::Output { .. } => {
				return Err(Error::new(name.span(), "Node state goes before the output it chooses, like `regex_find().at(0, 0).captures`"));
			}
			_ => return Err(Error::new(name.span(), "Node state goes directly after the call it modifies, not on a binding")),
		};

		let state = parse_state(&name, &arguments)?;
		if call.states.iter().any(|existing| std::mem::discriminant(&existing.kind) == std::mem::discriminant(&state.kind)) {
			return Err(Error::new(name.span(), format!("`.{name}()` is already set on this node")));
		}
		call.states.push(state);
	}

	Ok(expression)
}

fn parse_state(name: &Ident, arguments: ParseStream) -> syn::Result<State> {
	let method = name.to_string();
	let no_arguments = || match arguments.is_empty() {
		true => Ok(()),
		false => Err(arguments.error(format!("`.{method}()` takes no arguments"))),
	};
	let coordinates = || -> syn::Result<(i32, i32)> {
		let x = parse_grid_coordinate(arguments)?;
		arguments.parse::<Token![,]>()?;
		let y = parse_grid_coordinate(arguments)?;
		if !arguments.is_empty() {
			return Err(arguments.error("Give two coordinates in grid units"));
		}
		Ok((x, y))
	};

	let kind = match method.as_str() {
		"at" => {
			let (x, y) = coordinates()?;
			StateKind::At(x, y)
		}
		"offset" => {
			let (x, y) = coordinates()?;
			StateKind::Offset(x, y)
		}
		"named" => {
			let display_name: LitStr = arguments.parse()?;
			StateKind::Named(display_name.value())
		}
		"hidden" => no_arguments().map(|_| StateKind::Hidden)?,
		"locked" => no_arguments().map(|_| StateKind::Locked)?,
		"pinned" => no_arguments().map(|_| StateKind::Pinned)?,
		"layer" => no_arguments().map(|_| StateKind::Layer)?,
		_ => {
			return Err(Error::new(
				name.span(),
				format!("Unknown node state `.{method}()`. Parameters go inside the call's parentheses, like `node({method} = ...)`"),
			));
		}
	};

	Ok(State { kind, span: name.span() })
}

fn parse_grid_coordinate(input: ParseStream) -> syn::Result<i32> {
	let negative = input.peek(Token![-]);
	if negative {
		input.parse::<Token![-]>()?;
	}

	let literal: LitInt = input.parse().map_err(|error| Error::new(error.span(), "Positions are integers in grid units"))?;
	if !literal.suffix().is_empty() {
		return Err(Error::new(literal.span(), "Write the position without a type suffix"));
	}
	let magnitude: i32 = literal.base10_parse()?;
	Ok(if negative { -magnitude } else { magnitude })
}

fn parse_primary(input: ParseStream) -> syn::Result<Expression> {
	let span = input.span();

	if input.peek(syn::token::Paren) {
		let content;
		parenthesized!(content in input);
		let elements = Punctuated::<Expression, Token![,]>::parse_terminated(&content)?;
		if elements.is_empty() {
			return Err(Error::new(span, "Empty parentheses aren't part of the graph syntax"));
		}
		if elements.len() == 1 && !elements.trailing_punct() {
			return Ok(elements.into_iter().next().expect("there is one element"));
		}
		return Ok(Expression::Tuple {
			elements: elements.into_iter().collect(),
			span,
		});
	}

	if input.peek(syn::token::Bracket) {
		let content;
		bracketed!(content in input);
		let numbers = Punctuated::<Value, Token![,]>::parse_terminated(&content)?;
		let components: Vec<f64> = numbers
			.iter()
			.filter_map(|number| match number.kind {
				ValueKind::Number(number) => Some(number),
				ValueKind::Integer(integer) => Some(integer as f64),
				_ => None,
			})
			.collect();
		let [x, y] = components.as_slice() else {
			return Err(Error::new(span, "A value array is a two-number Vec2, like `[1., 2.]`"));
		};
		return Ok(Expression::Value(Value { kind: ValueKind::Vec2(*x, *y), span }));
	}

	if input.peek(Lit) || input.peek(Token![-]) {
		return input.parse().map(Expression::Value);
	}

	if input.peek(Ident) {
		let name: Ident = input.parse()?;
		if !input.peek(syn::token::Paren) {
			return Ok(Expression::Name(name));
		}

		let content;
		parenthesized!(content in input);
		let arguments = Punctuated::<Argument, Token![,]>::parse_terminated(&content)?.into_iter().collect();
		return Ok(Expression::Call(Call { name, arguments, states: Vec::new() }));
	}

	Err(input.error("This isn't part of the graph syntax"))
}

impl Parse for Value {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		let span = input.span();
		let negative = input.peek(Token![-]);
		if negative {
			input.parse::<Token![-]>()?;
		}

		let literal: Lit = input.parse()?;
		let kind = match &literal {
			Lit::Int(integer) => {
				if !integer.suffix().is_empty() {
					return Err(Error::new(integer.span(), "Write the integer without a type suffix. Its type is `i64`"));
				}
				let value: i64 = integer.base10_parse()?;
				ValueKind::Integer(if negative { -value } else { value })
			}
			Lit::Float(float) => {
				if !float.suffix().is_empty() {
					return Err(Error::new(float.span(), "Write the number without a type suffix. Its type is `f64`"));
				}
				let value: f64 = float.base10_parse()?;
				ValueKind::Number(if negative { -value } else { value })
			}
			Lit::Bool(boolean) if !negative => ValueKind::Bool(boolean.value),
			Lit::Str(string) if !negative => ValueKind::String(string.value()),
			_ if negative => return Err(Error::new(literal.span(), "Only a number can be negated")),
			_ => return Err(Error::new(literal.span(), "Unsupported literal")),
		};

		Ok(Self { kind, span })
	}
}

impl Parse for Argument {
	fn parse(input: ParseStream) -> syn::Result<Self> {
		let attributes = parse_attributes(input)?;

		let parameter = if input.peek(Ident) && input.peek2(Token![=]) && !input.peek2(Token![==]) {
			let parameter = input.parse()?;
			input.parse::<Token![=]>()?;
			Some(parameter)
		} else {
			None
		};
		let value = parse_expression(input)?;

		Ok(Self { attributes, parameter, value })
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn parse(text: &str) -> syn::Result<Source> {
		syn::parse_str(text)
	}

	fn error_message(text: &str) -> String {
		match parse(text) {
			Ok(_) => panic!("the graph text should be rejected"),
			Err(error) => error.to_string(),
		}
	}

	#[test]
	fn reads_the_header_uses_and_graph() {
		let source = parse(
			r#"
			#![syntax(1)]
			use graphic_nodes::graphic::{as_graphic@1, extend@2 as append};
			use graphic_nodes::graphic::into_group@1;

			/// Merges content.
			#[category("Graphic"), layer]
			fn merge@3(base, #[expose] content) -> (out) {
				let grouped = content >> into_group();
				base >> as_graphic() >> append(new = grouped)
			}
			"#,
		)
		.expect("the graph text should parse");

		let uses: Vec<String> = source.uses.iter().map(|entry| format!("{}::{}@{}", entry.module_path(), entry.local_name(), entry.version)).collect();
		assert_eq!(
			uses,
			["graphic_nodes::graphic::as_graphic@1", "graphic_nodes::graphic::append@2", "graphic_nodes::graphic::into_group@1"]
		);

		let graph = &source.graph;
		assert_eq!(graph.name, "merge");
		assert_eq!(graph.version, 3);
		assert_eq!(doc_comment(&graph.attributes), "Merges content.");
		assert_eq!(graph.imports.len(), 2);
		assert_eq!(graph.bindings.len(), 1);
		assert!(matches!(graph.result, Expression::Feed { .. }));
	}

	#[test]
	fn reads_state_values_and_outputs() {
		let source = parse(
			r#"
			#![syntax(1)]
			use a::b::{f@1, g@1};
			fn state@1(_, x) -> (match, other) {
				let node = f(#[exposed] flag = false, offset = -2.5, size = [1, -2.], count = 3, label = "text", x).named("N").offset(0, -2).hidden();
				(node.match, node >> g())
			}
			"#,
		)
		.expect("the graph text should parse");

		let graph = &source.graph;
		assert!(graph.imports[0].name.is_none());
		assert_eq!(graph.exports[0].name, "match");

		let Expression::Call(call) = &graph.bindings[0].value else {
			panic!("the binding should be a call")
		};
		let kinds: Vec<StateKind> = call.states.iter().map(|state| state.kind.clone()).collect();
		assert!(kinds == [StateKind::Named("N".into()), StateKind::Offset(0, -2), StateKind::Hidden]);
		assert!(matches!(call.arguments[1].value, Expression::Value(Value { kind: ValueKind::Number(-2.5), .. })));
		assert!(matches!(call.arguments[2].value, Expression::Value(Value { kind: ValueKind::Vec2(1., -2.), .. })));
		assert!(matches!(call.arguments[3].value, Expression::Value(Value { kind: ValueKind::Integer(3), .. })));
		assert!(call.arguments[5].parameter.is_none());

		let Expression::Tuple { elements, .. } = &graph.result else {
			panic!("the result should be a tuple")
		};
		assert!(matches!(&elements[0], Expression::Output { output, .. } if output == "match"));
	}

	#[test]
	fn rejects_text_without_a_supported_header() {
		assert!(error_message("fn a@1() -> (out) { b() }").contains("starts with its syntax version"));
		assert!(error_message("#![syntax(2)] fn a@1() -> (out) { b() }").contains("isn't supported"));
	}

	#[test]
	fn rejects_unversioned_and_unqualified_names() {
		assert!(error_message("#![syntax(1)] use a::b; fn a@1() -> (out) { b() }").contains("Give the version"));
		assert!(error_message("#![syntax(1)] use b@1; fn a@1() -> (out) { b() }").contains("full path"));
		assert!(error_message("#![syntax(1)] fn a() -> (out) { b() }").contains("Give the version"));
		assert!(error_message("#![syntax(1)] fn a@0() -> (out) { b() }").contains("start at 1"));
	}

	#[test]
	fn rejects_typed_imports_and_suffixed_literals() {
		assert!(error_message("#![syntax(1)] fn a@1(x: Item<f64>) -> (out) { b(x) }").contains("take no type"));
		assert!(error_message("#![syntax(1)] fn a@1() -> (out) { b(c = 1_u32) }").contains("without a type suffix"));
		assert!(error_message("#![syntax(1)] fn a@1() -> (out) { b(c = 1.5_f32) }").contains("without a type suffix"));
	}

	#[test]
	fn rejects_misplaced_state() {
		assert!(error_message("#![syntax(1)] fn a@1() -> (out) { let n = b(); n.hidden() }").contains("not on a binding"));
		assert!(error_message("#![syntax(1)] fn a@1() -> (out) { b().out.hidden() }").contains("before the output"));
		assert!(error_message("#![syntax(1)] fn a@1() -> (out) { b().hidden().hidden() }").contains("already set"));
		assert!(error_message("#![syntax(1)] fn a@1() -> (out) { b().weight(2) }").contains("Unknown node state"));
		assert!(error_message("#![syntax(1)] fn a@1() -> (out) { b().at(1.5, 2) }").contains("integers in grid units"));
	}

	#[test]
	fn rejects_a_semicolon_after_the_exports() {
		assert!(error_message("#![syntax(1)] fn a@1() -> (out) { b(); }").contains("without a semicolon"));
	}
}
