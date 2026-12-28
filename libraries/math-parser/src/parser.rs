use crate::ast::{BinaryOp, Binding, CallWhere, Case, Literal, Node, Syntax, UnaryOp};
use crate::context::{FunctionProvider, NothingMap};
use crate::lexer::{LexError, Lexer, Span, Token};
use crate::sort::sorted;
use chumsky::cache::{Cache, Cached};
use chumsky::error::{EmptyErr, LabelError, RichPattern, RichReason};
use chumsky::input::{Emitter, MapExtra, ValueInput};
use chumsky::{Parser, prelude::*};
use std::fmt;
use std::ops::Range;

/// One message per parse failure, each tagged with its byte range in the source expression.
#[derive(Debug)]
pub struct ParseError(Vec<ErrorMessage>);

impl ParseError {
	pub fn messages(&self) -> &[ErrorMessage] {
		&self.0
	}

	/// The error of a source that should be a lone operator or function name but isn't, spanning the given range of it.
	pub(crate) fn lone_reducer_expected(span: Range<usize>) -> Self {
		let message = ErrorMessage::from_prose("Expected a lone operator like `+` or a function name like `max`");
		Self(vec![ErrorMessage { span: Some(span), ..message }])
	}
}

impl fmt::Display for ParseError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		for (index, error) in self.0.iter().enumerate() {
			if index > 0 {
				writeln!(f)?;
			}
			write!(f, "{error}")?;
		}
		Ok(())
	}
}

/// A parse failure's message as prose and the code it quotes, so a host can render the code, which may be the user's own source,
/// safely apart, with the byte range of the source it points at, which a sort error has only where it blames a name.
#[derive(Debug, Clone, PartialEq)]
pub struct ErrorMessage {
	parts: Vec<MessagePart>,
	span: Option<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MessagePart {
	Text(String),
	/// Code the message quotes, like a keyword, an example, or the offending source text.
	Code(String),
}

impl ErrorMessage {
	pub fn parts(&self) -> &[MessagePart] {
		&self.parts
	}

	pub fn span(&self) -> Option<Range<usize>> {
		self.span.clone()
	}

	/// A message written with its code between backticks, which only the language's own wording uses, never the source text.
	fn from_prose(prose: &str) -> Self {
		Self::with_code_between(prose, '`')
	}

	/// A message whose code sits between a quote character that no code within can hold.
	fn with_code_between(message: &str, quote: char) -> Self {
		let parts = message.split(quote).enumerate().filter(|(_, part)| !part.is_empty());
		let parts = parts
			.map(|(index, part)| {
				if index % 2 == 0 {
					MessagePart::Text(part.to_string())
				} else {
					MessagePart::Code(part.to_string())
				}
			})
			.collect();
		Self { parts, span: None }
	}

	fn at(self, span: &Span) -> Self {
		Self {
			span: Some(span.start..span.end),
			..self
		}
	}
}

// Code goes between backticks and the span after the prose, the plain-text convention
impl fmt::Display for ErrorMessage {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		for part in &self.parts {
			match part {
				MessagePart::Text(text) => f.write_str(text)?,
				MessagePart::Code(code) => write!(f, "`{code}`")?,
			}
		}
		if let Some(span) = &self.span {
			write!(f, ", at {}..{}", span.start, span.end)?;
		}
		Ok(())
	}
}

impl std::error::Error for ParseError {}

/// Builds a parse error from a plain message, for a failure that no "expected ..., found ..." phrasing describes.
pub trait CustomError {
	fn custom(span: Span, message: &'static str) -> Self;
}

impl CustomError for EmptyErr {
	fn custom(_: Span, _: &'static str) -> Self {
		EmptyErr::default()
	}
}

impl<'src> CustomError for Rich<'src, Token<'src>, Span> {
	fn custom(span: Span, message: &'static str) -> Self {
		Rich::custom(span, message)
	}
}

impl Node {
	pub fn try_parse_from_str(src: &str) -> Result<Node, ParseError> {
		Self::try_parse_with_functions(src, &NothingMap)
	}

	/// Parses the source for a host that supplies functions, which shadow any builtin of the same name.
	pub fn try_parse_with_functions(src: &str, functions: &impl FunctionProvider) -> Result<Node, ParseError> {
		sorted(parse(src)?, src, functions).map_err(|error| {
			let message = ErrorMessage::from_prose(&error.to_string());
			ParseError(vec![ErrorMessage { span: error.span(), ..message }])
		})
	}
}

/// The parser with zero-cost errors, built once per thread, since building the combinator tree costs as much as parsing a short
/// expression, and cached across input lifetimes by chumsky's cache.
struct FastParser;

impl Cached for FastParser {
	type Parser<'src> = Boxed<'src, 'src, Lexer<'src>, Syntax<'src>, extra::Default>;

	fn make_parser<'src>(self) -> <Self as Cached>::Parser<'src> {
		parser().boxed()
	}
}

/// The parser with rich errors, likewise built once per thread.
struct RichParser;

impl Cached for RichParser {
	type Parser<'src> = Boxed<'src, 'src, Lexer<'src>, Syntax<'src>, extra::Err<Rich<'src, Token<'src>, Span>>>;

	fn make_parser<'src>(self) -> <Self as Cached>::Parser<'src> {
		parser().boxed()
	}
}

thread_local! {
	static FAST_PARSER: Cache<FastParser> = Cache::new(FastParser);
	static RICH_PARSER: Cache<RichParser> = Cache::new(RichParser);
}

/// Limits on an expression's tokens, bracket nesting, and depth of chained operations, which keep the parser and the passes recursing
/// through its tree well within a thread's stack (1 MB in WebAssembly).
const MAX_TOKENS: usize = 512;
const MAX_NESTING: usize = 32;
const MAX_DEPTH: usize = 128;

/// A bracket level's chain of operations being read, the deepest group within that chain, and the deepest of its earlier chains.
#[derive(Default)]
struct ChainedLevel {
	chain: usize,
	deepest_group: usize,
	deepest_chain: usize,
}

impl ChainedLevel {
	/// How deep the level's tree can reach: each token of a chain nests at most one operation deeper, atop its deepest group.
	fn depth(&self) -> usize {
		self.deepest_chain.max(self.chain + self.deepest_group)
	}
}

/// Why the source is too large to read within the stack, where it is.
fn oversized(src: &str) -> Option<&'static str> {
	// A group closing counts as one token of the chain around it, which reaches as deep again as the group does
	fn close(levels: &mut Vec<ChainedLevel>) {
		if levels.len() > 1
			&& let Some(group) = levels.pop()
			&& let Some(level) = levels.last_mut()
		{
			level.chain += 1;
			level.deepest_group = level.deepest_group.max(group.depth());
		}
	}

	let mut tokens = 0;
	let mut levels = vec![ChainedLevel::default()];
	let mut deepest_nesting = 0;
	for token in Lexer::new(src) {
		tokens += 1;
		match token {
			Token::LParen | Token::LBracket | Token::LBrace | Token::BarOpen => {
				levels.push(ChainedLevel::default());
				deepest_nesting = deepest_nesting.max(levels.len() - 1);
			}
			Token::RParen | Token::RBracket | Token::RBrace | Token::BarClose => close(&mut levels),
			// A separator or keyword starts a new chain, whose operations are siblings of the last one's rather than nested within them
			Token::Comma | Token::Semicolon | Token::Equals | Token::Where | Token::If | Token::Otherwise => {
				if let Some(level) = levels.last_mut() {
					level.deepest_chain = level.depth();
					level.chain = 0;
					level.deepest_group = 0;
				}
			}
			_ => {
				if let Some(level) = levels.last_mut() {
					level.chain += 1;
				}
			}
		}
	}
	// Unclosed groups still nest within the chains around them
	while levels.len() > 1 {
		close(&mut levels);
	}
	let depth = levels.last().map_or(0, ChainedLevel::depth);

	if tokens > MAX_TOKENS || depth > MAX_DEPTH {
		Some("The expression is too long to read")
	} else if deepest_nesting > MAX_NESTING {
		Some("The expression's brackets nest too deeply to read")
	} else {
		None
	}
}

/// Parses the source as written with zero-cost errors, for a caller that needs only the tree, where the source has one.
pub(crate) fn parse_quietly(src: &str) -> Option<Syntax<'_>> {
	if oversized(src).is_some() {
		return None;
	}
	FAST_PARSER.with(|cache| cache.get().parse(Lexer::new(src)).into_result().ok())
}

/// The keywords the grammar accepts right after the source, for an editor to offer only where one could follow.
pub(crate) fn keywords_accepted_after(src: &str) -> Vec<&'static str> {
	if oversized(src).is_some() {
		return Vec::new();
	}

	// A character that's no token forces an error there, whose expected tokens are what the grammar would take in its place
	let probe = format!("{src} @");
	let at = probe.len() - 1;
	let Err(errors) = RICH_PARSER.with(|cache| cache.get().parse(Lexer::new(&probe)).into_result()) else {
		return Vec::new();
	};

	let expected = errors.iter().filter(|error| error.span().start == at).flat_map(|error| error.expected());
	expected
		.filter_map(|pattern| match pattern {
			RichPattern::Token(token) => match **token {
				Token::If => Some("if"),
				Token::Otherwise => Some("otherwise"),
				Token::Where => Some("where"),
				_ => None,
			},
			_ => None,
		})
		.collect()
}

/// Where a range's parenthesis meets a square bracket, like `[0..1)` or `(0..1]`, from whatever opens the range to the closer at the given
/// position, or from the range itself where it's one part of a longer list.
fn half_open_range(src: &str, closer: Range<usize>) -> Option<Range<usize>> {
	// Each open group's current part, by where it starts and whether it holds a range's `..`
	let mut parts = vec![(0, false)];
	// Whether the next token begins a part, after a separator
	let mut begins_part = false;

	let mut lexer = Lexer::new(src);
	while let Some((span, token)) = lexer.next_spanned()
		&& span.start < closer.start
	{
		if begins_part && let Some(part) = parts.last_mut() {
			*part = (span.start, false);
		}
		begins_part = matches!(token, Token::Comma | Token::Semicolon);

		match token {
			Token::LParen | Token::LBracket | Token::LBrace | Token::BarOpen => parts.push((span.start, false)),
			Token::RParen | Token::RBracket | Token::RBrace | Token::BarClose => {
				parts.pop();
			}
			Token::DotDot => {
				if let Some((_, is_range)) = parts.last_mut() {
					*is_range = true;
				}
			}
			_ => {}
		}
	}

	let (start, is_range) = parts.pop()?;
	// With nothing left open, the closer is only a stray one
	(is_range && !parts.is_empty()).then_some(start..closer.end)
}

/// Parses the source as written, before its sorts are read.
fn parse(src: &str) -> Result<Syntax<'_>, ParseError> {
	if let Some(reason) = oversized(src) {
		return Err(ParseError(vec![ErrorMessage::from_prose(reason)]));
	}

	// Parse with zero-cost errors first (several times faster), then re-parse invalid input with rich errors to build the messages
	if let Some(ast) = parse_quietly(src) {
		return Ok(ast);
	}

	match RICH_PARSER.with(|cache| cache.get().parse(Lexer::new(src)).into_result()) {
		Ok(ast) => Ok(ast),
		Err(parse_errs) => Err(ParseError(
			parse_errs
				.into_iter()
				.map(|e| {
					// Where `==` could have come next, the unexpected token followed a complete operand
					let after_operand = e.expected().any(|pattern| matches!(pattern, RichPattern::Token(token) if **token == Token::EqEq));

					match e.found() {
						Some(Token::Percent) => ErrorMessage::from_prose("`%` is reserved for percentages, so the remainder is written `mod(a, b)`").at(e.span()),
						Some(Token::If) => ErrorMessage::from_prose("`if` joins a case's value to its condition, like `{a if x > 0, b otherwise}`").at(e.span()),
						Some(Token::Otherwise) => ErrorMessage::from_prose("`otherwise` ends the one case with no condition, like `{a if x > 0, b otherwise}`").at(e.span()),
						Some(Token::Equals) if after_operand => ErrorMessage::from_prose("`=` names a value in a `where` clause, so equality is written `==`").at(e.span()),
						Some(Token::Where) if after_operand => {
							ErrorMessage::from_prose("`where` defines names for the whole expression or within parentheses, like `2 (a + b where a = 1, b = 2)`").at(e.span())
						}
						Some(Token::RParen | Token::RBracket) if after_operand && let Some(range) = half_open_range(src, e.span().start..e.span().end) => {
							ErrorMessage::from_prose("A range always includes both of its ends, so both of its brackets are square, like `[0..1]`").at(&range.into())
						}
						// The offending source is quoted as its own part, since it may hold anything, backticks included
						Some(Token::Error(error)) => {
							let text = src.get(e.span().start..e.span().end).unwrap_or_default();
							let reason = match error {
								LexError::Unrecognized => "is not recognized",
								LexError::MalformedNumber => "is not a valid number",
								LexError::NumberAfterNumber => "can't follow another number, so write them as one or put `*` between them",
								LexError::LeadingDotAfterOperand => "needs its leading zero after an operand, like `0.5`",
							};
							let reason = ErrorMessage::from_prose(&format!(" {reason}"));
							let parts = std::iter::once(MessagePart::Code(text.to_string())).chain(reason.parts).collect();
							ErrorMessage { parts, span: None }.at(e.span())
						}
						_ => match e.reason() {
							RichReason::Custom(message) => ErrorMessage::from_prose(message).at(e.span()),
							// Chumsky's wording: lowercase "found ... expected ...", no comma, tokens in single quotes, and "a, or b" for two alternatives
							RichReason::ExpectedFound { .. } => {
								let mut message = e.to_string().replacen(" expected ", ", expected ", 1);
								if e.expected().len() == 2 {
									message = message.replacen(", or ", " or ", 1);
								}
								let mut characters = message.chars();
								let sentence_case: String = characters.next().into_iter().flat_map(char::to_uppercase).chain(characters).collect();
								ErrorMessage::with_code_between(&sentence_case, '\'').at(e.span())
							}
						},
					}
				})
				.collect(),
		)),
	}
}

/// A `where` clause: bindings separated by commas, each a value like `a = 1` or a function like `f(t) = t^2`, whose defining
/// expression has no clause of its own unless parenthesized.
fn where_clause<'src, I, E>(expression: impl Parser<'src, I, Syntax<'src>, E> + Clone) -> impl Parser<'src, I, Vec<Binding<'src>>, E> + Clone
where
	I: ValueInput<'src, Token = Token<'src>, Span = Span>,
	E: extra::ParserExtra<'src, I>,
	E::Error: LabelError<'src, I, &'static str> + CustomError,
{
	// The `\` prefix always reaches the language's own builtin, so no clause can define a name that has it
	let name = select! {Token::Ident(name) => name}.labelled("a name").validate(|name: &'src str, extra, emitter| {
		if name.starts_with('\\') {
			emitter.emit(CustomError::custom(extra.span(), "A `\\` name is always the builtin, so no `where` clause can define one"));
		}
		name
	});

	let parameters = name.separated_by(just(Token::Comma)).at_least(1).collect::<Vec<&'src str>>();
	let binding = name
		.then(parameters.delimited_by(just(Token::LParen), just(Token::RParen)).or_not())
		.then_ignore(just(Token::Equals))
		.then(expression)
		.map(|((name, parameters), value)| Binding {
			name,
			parameters: parameters.unwrap_or_default(),
			value,
		});

	just(Token::Where).ignore_then(binding.separated_by(just(Token::Comma)).at_least(1).collect())
}

/// The expression, within the names its `where` clause defines if it has one.
fn with_bindings<'src>((body, bindings): (Syntax<'src>, Option<Vec<Binding<'src>>>)) -> Syntax<'src> {
	match bindings {
		Some(bindings) => Syntax::Where { body: Box::new(body), bindings },
		None => body,
	}
}

/// An expression as parsed, with the span of the range it begins with where that range has no brackets of its own.
type Unbracketed<'src> = (Syntax<'src>, Option<Span>);

/// The expression, with an error for a range it holds without brackets.
fn brackets_required<'src, I, E>((syntax, bare_range): Unbracketed<'src>, _: &mut MapExtra<'src, '_, I, E>, emitter: &mut Emitter<E::Error>) -> Syntax<'src>
where
	I: ValueInput<'src, Token = Token<'src>, Span = Span>,
	E: extra::ParserExtra<'src, I>,
	E::Error: CustomError,
{
	if let Some(span) = bare_range {
		emitter.emit(CustomError::custom(span, "A range is written in square brackets, like `[0..1]`"));
	}
	syntax
}

pub fn parser<'src, I, E>() -> impl Parser<'src, I, Syntax<'src>, E>
where
	I: ValueInput<'src, Token = Token<'src>, Span = Span>,
	E: extra::ParserExtra<'src, I>,
	E::Error: LabelError<'src, I, &'static str> + CustomError,
{
	let expression = recursive(|unbracketed| {
		// Only a square bracket's contents may be a range as they stand
		let expr = unbracketed.clone().validate(brackets_required);

		let constant = select! {
			Token::Integer(integer) => Syntax::Lit(Literal::Integer(integer)),
			Token::Float(float) => Syntax::Lit(Literal::Float(float)),
		};

		let args = expr
			.clone()
			.separated_by(just(Token::Comma))
			.collect::<Vec<_>>()
			.then(where_clause(expr.clone()).or_not())
			.delimited_by(just(Token::LParen), just(Token::RParen));

		// Each case is a value then its condition, except the one `otherwise` case, which may stand anywhere since case order means nothing
		let case = expr.clone().then(choice((just(Token::If).ignore_then(expr.clone()).map(Some), just(Token::Otherwise).map(|_| None))));
		let piecewise = case
			.separated_by(just(Token::Comma))
			.at_least(1)
			.collect::<Vec<(Syntax<'src>, Option<Syntax<'src>>)>>()
			.delimited_by(just(Token::LBrace), just(Token::RBrace))
			// Emitted rather than failed, since a failure at the atom's start would be relabeled as a missing atom
			.validate(|written_cases, extra, emitter| {
				let mut cases = Vec::new();
				let mut otherwise = None;
				for (value, condition) in written_cases {
					match condition {
						Some(condition) => cases.push(Case { value, condition }),
						None if otherwise.is_none() => otherwise = Some(Box::new(value)),
						None => emitter.emit(CustomError::custom(extra.span(), "A piecewise has at most one `otherwise` case")),
					}
				}
				Syntax::Piecewise { cases, otherwise }
			});

		// Square brackets hold a lone range, or else a matrix literal's whole values as rows with `;` or as columns with `,`
		let further_entries = |separator: Token<'src>, by_rows: bool| {
			let entries = just(separator).ignore_then(unbracketed.clone()).repeated().at_least(1).collect::<Vec<Unbracketed<'src>>>();
			entries.map(move |entries| (entries, by_rows))
		};
		let bracketed = unbracketed
			.clone()
			.then(choice((further_entries(Token::Semicolon, true), further_entries(Token::Comma, false))).or_not())
			.delimited_by(just(Token::LBracket), just(Token::RBracket))
			.validate(|(first, further), extra, emitter| {
				if further.is_none() && matches!(first, (Syntax::Range { .. }, Some(_))) {
					return first.0;
				}

				let (further, by_rows) = further.unwrap_or((Vec::new(), true));
				let (entries, bare_ranges): (Vec<Syntax<'src>>, Vec<Option<Span>>) = std::iter::once(first).chain(further).unzip();
				if bare_ranges.iter().any(Option::is_some) {
					emitter.emit(CustomError::custom(
						extra.span(),
						"Square brackets hold either a lone range, like `[0..1]`, or a list of values, like `[a, b]`",
					));
				}
				if entries.len() > 4 {
					emitter.emit(CustomError::custom(extra.span(), "A matrix literal has at most four entries, one per part `1`, `i`, `j`, `k`"));
				}
				Syntax::Matrix { entries, by_rows }
			});

		let ident = select! {Token::Ident(s) => s}.labelled("a name");

		// An ident followed by parenthesized args is a function call, otherwise a variable
		let call_or_var = ident.then(args.or_not()).map(|(name, args)| match args {
			Some((args, None)) => Syntax::FnCall { name, expr: args },
			Some((arguments, Some(bindings))) => Syntax::CallWhere(Box::new(CallWhere { name, arguments, bindings })),
			None => Syntax::Var(name),
		});

		let parens = expr
			.clone()
			.then(where_clause(expr.clone()).or_not())
			.map(with_bindings)
			.delimited_by(just(Token::LParen), just(Token::RParen));
		let magnitude = expr.clone().delimited_by(just(Token::BarOpen), just(Token::BarClose)).map(|expr| Syntax::UnaryOp {
			op: UnaryOp::Magnitude,
			expr: Box::new(expr),
		});

		let atom = choice((constant, piecewise, bracketed, call_or_var, parens, magnitude)).labelled("a value");

		let add_op = choice((just(Token::Plus).to(BinaryOp::Add), just(Token::Minus).to(BinaryOp::Sub)));
		let mul_op = choice((just(Token::Star).to(BinaryOp::Mul), just(Token::Slash).to(BinaryOp::Div)));
		let pow_op = just(Token::Caret).to(BinaryOp::Pow);
		let unary_op = choice((
			just(Token::Minus).to(UnaryOp::Neg),
			just(Token::Plus).to(UnaryOp::Pos),
			just(Token::Bang).to(UnaryOp::Not),
			just(Token::Not).to(UnaryOp::Not),
		));
		let and_op = just(Token::AndAnd).to(BinaryOp::And);
		let or_op = just(Token::OrOr).to(BinaryOp::Or);
		let cmp_op = choice((
			just(Token::Lt).to(BinaryOp::Lt),
			just(Token::Le).to(BinaryOp::Leq),
			just(Token::Gt).to(BinaryOp::Gt),
			just(Token::Ge).to(BinaryOp::Geq),
			just(Token::Neq).to(BinaryOp::Neq),
			just(Token::EqEq).to(BinaryOp::Eq),
		));

		// The postfix operators, the factorial `x!` and the transpose `A^T`
		let postfix_op = choice((just(Token::Bang).to(UnaryOp::Fac), just(Token::Transpose).to(UnaryOp::Transpose)));
		let postfix = atom.clone().foldl(postfix_op.repeated(), |expr, op| Syntax::UnaryOp { op, expr: Box::new(expr) });

		// Exponentiation is right-associative (`2^2^3` is `2^(2^3)`) and the exponent may carry unary signs like `2^-3`
		let pow = recursive(|pow| {
			let exponent = unary_op.clone().repeated().foldr(pow, |op, expr| Syntax::UnaryOp { op, expr: Box::new(expr) });
			postfix.clone().then(pow_op.ignore_then(exponent).or_not()).map(|(base, exponent)| match exponent {
				Some(exponent) => Syntax::BinOp {
					lhs: Box::new(base),
					op: BinaryOp::Pow,
					rhs: Box::new(exponent),
				},
				None => base,
			})
		});

		let unary = unary_op.clone().repeated().foldr(pow.clone(), |op, expr| Syntax::UnaryOp { op, expr: Box::new(expr) });

		// Juxtaposed factors like `2pi` or `2sqrt(4)` multiply implicitly at the same precedence as `*` and `/`.
		// The implicit operand is a `pow`, not a full unary, so `2 -3` stays a subtraction; the lexer rejects a number right after another number (`10 000` is not `10*000`).
		let implicit_mul = pow.map(|rhs| (BinaryOp::Mul, rhs));
		let product = unary
			.clone()
			.then(choice((mul_op.then(unary), implicit_mul)).repeated().collect::<Vec<_>>())
			.map(|(first, mut rest): (Syntax<'src>, Vec<(BinaryOp, Syntax<'src>)>)| {
				// Two factors group only one way, while a longer chain is grouped by the sort pass, which knows the matrices
				if rest.len() <= 1 {
					return match rest.pop() {
						Some((op, second)) => Syntax::BinOp {
							lhs: Box::new(first),
							op,
							rhs: Box::new(second),
						},
						None => first,
					};
				}

				Syntax::Product { first: Box::new(first), rest }
			});

		let add = product.clone().foldl(add_op.then(product).repeated(), |lhs, (op, rhs)| Syntax::BinOp {
			lhs: Box::new(lhs),
			op,
			rhs: Box::new(rhs),
		});

		// A range's ends are arithmetic, and one without its brackets is read here too, so its error can point at the whole of it
		let range = add
			.clone()
			.then(just(Token::DotDot).ignore_then(add).repeated().collect::<Vec<_>>())
			.validate(|(from, mut ends): (Syntax<'src>, Vec<Syntax<'src>>), extra, emitter| {
				let Some(to) = ends.pop() else { return (from, None) };

				let bare_range = if ends.is_empty() {
					Some(extra.span())
				} else {
					emitter.emit(CustomError::custom(extra.span(), "A range has only two ends, like `[0..1]`"));
					None
				};
				let range = Syntax::Range {
					from: Box::new(from),
					to: Box::new(to),
				};
				(range, bare_range)
			});
		let operand = range.clone().validate(brackets_required);

		// A chain like `0 <= x < 1` is one predicate over its adjacent pairs, not an implicit `(0 <= x) < 1` (which is only read that way when its parentheses are written out), and must read in one direction
		let cmp = range
			.then(cmp_op.then(operand).repeated().collect::<Vec<_>>())
			// Emitted rather than failed, since chumsky's `try_map` moves the deepest error found inside it back to its own start, hiding it behind the operator
			.validate(|((first, bare_range), mut rest): (Unbracketed<'src>, Vec<(BinaryOp, Syntax<'src>)>), extra, emitter| {
				// A lone comparison is an ordinary binary operation
				if rest.len() <= 1 {
					let syntax = match rest.pop() {
						Some((op, second)) => Syntax::BinOp {
							lhs: Box::new(first),
							op,
							rhs: Box::new(second),
						},
						None => first,
					};
					return (syntax, bare_range);
				}

				let ops: Vec<BinaryOp> = rest.iter().map(|(op, _)| *op).collect();
				if !BinaryOp::chain_in_one_direction(&ops) {
					emitter.emit(CustomError::custom(
						extra.span(),
						"A comparison chain must read in one direction: all ascending (`<`, `<=`, `==`), all descending (`>`, `>=`, `==`), or all `!=`",
					));
				}

				(Syntax::Comparison { first: Box::new(first), rest }, bare_range)
			});

		let logical = |(lhs, bare_range): Unbracketed<'src>, (op, rhs)| {
			let syntax = Syntax::BinOp {
				lhs: Box::new(lhs),
				op,
				rhs: Box::new(rhs),
			};
			(syntax, bare_range)
		};
		let and = cmp.clone().foldl(and_op.then(cmp.validate(brackets_required)).repeated(), logical);
		and.clone().foldl(or_op.then(and.validate(brackets_required)).repeated(), logical)
	})
	.validate(brackets_required);

	expression.clone().then(where_clause(expression).or_not()).map(with_bindings)
}

#[cfg(test)]
mod tests {
	use super::*;

	macro_rules! test_parser {
		($($name:ident: $input:expr_2021 => $expected:expr_2021),* $(,)?) => {
			$(
				#[test]
				fn $name() {

					let result = match parse($input) {
						Ok(expr) => expr,
						Err(err) => panic!("failed to parse `{}`: {err}", $input),
					};
					assert_eq!(result, $expected);
				}
			)*
		};
	}

	test_parser! {
		test_parse_int_literal: "42" => Syntax::Lit(Literal::Integer(42)),
		test_parse_float_literal: "3.14" => Syntax::Lit(Literal::Float(#[allow(clippy::approx_constant)] 3.14)),
		test_parse_ident: "x" => Syntax::Var("x"),
		test_matrix_rows: "[1;i]" => Syntax::Matrix {
			entries: vec![Syntax::Lit(Literal::Integer(1)), Syntax::Var("i")],
			by_rows: true,
		},
		test_matrix_columns: "[i,j]" => Syntax::Matrix {
			entries: vec![Syntax::Var("i"), Syntax::Var("j")],
			by_rows: false,
		},
		test_range_ends_are_arithmetic: "[-1..2pi]" => Syntax::Range {
			from: Box::new(Syntax::UnaryOp {
				op: UnaryOp::Neg,
				expr: Box::new(Syntax::Lit(Literal::Integer(1))),
			}),
			to: Box::new(Syntax::BinOp {
				lhs: Box::new(Syntax::Lit(Literal::Integer(2))),
				op: BinaryOp::Mul,
				rhs: Box::new(Syntax::Var("pi")),
			}),
		},
		test_product_chain_stays_flat: "2 * 3 / 4" => Syntax::Product {
			first: Box::new(Syntax::Lit(Literal::Integer(2))),
			rest: vec![(BinaryOp::Mul, Syntax::Lit(Literal::Integer(3))), (BinaryOp::Div, Syntax::Lit(Literal::Integer(4)))],
		},
		test_range_in_a_comparison: "[0..1] == I" => Syntax::BinOp {
			lhs: Box::new(Syntax::Range {
				from: Box::new(Syntax::Lit(Literal::Integer(0))),
				to: Box::new(Syntax::Lit(Literal::Integer(1))),
			}),
			op: BinaryOp::Eq,
			rhs: Box::new(Syntax::Var("I")),
		},
		test_transpose_then_inverse: "A^T^-1" => Syntax::BinOp {
			lhs: Box::new(Syntax::UnaryOp {
				op: UnaryOp::Transpose,
				expr: Box::new(Syntax::Var("A")),
			}),
			op: BinaryOp::Pow,
			rhs: Box::new(Syntax::UnaryOp {
				op: UnaryOp::Neg,
				expr: Box::new(Syntax::Lit(Literal::Integer(1))),
			}),
		},
		test_parse_unary_neg: "-42" => Syntax::UnaryOp {
			expr: Box::new(Syntax::Lit(Literal::Integer(42))),
			op: UnaryOp::Neg,
		},
		test_parse_binary_add: "1 + 2" => Syntax::BinOp {
			lhs: Box::new(Syntax::Lit(Literal::Integer(1))),
			op: BinaryOp::Add,
			rhs: Box::new(Syntax::Lit(Literal::Integer(2))),
		},
		test_parse_binary_mul: "3 * 4" => Syntax::BinOp {
			lhs: Box::new(Syntax::Lit(Literal::Integer(3))),
			op: BinaryOp::Mul,
			rhs: Box::new(Syntax::Lit(Literal::Integer(4))),
		},
		test_parse_binary_pow: "2 ^ 3" => Syntax::BinOp {
			lhs: Box::new(Syntax::Lit(Literal::Integer(2))),
			op: BinaryOp::Pow,
			rhs: Box::new(Syntax::Lit(Literal::Integer(3))),
		},
		test_parse_sqrt_call: "sqrt(16)" => Syntax::FnCall {
			name: "sqrt",
			expr: vec![Syntax::Lit(Literal::Integer(16))],
		},
		test_parse_ii_call: "ii(16)" => Syntax::FnCall {
			name: "ii",
			expr: vec![Syntax::Lit(Literal::Integer(16))],
		},
		// `i` is a name a binding may shadow, so only the evaluator can read this call as `i` times its argument
		test_parse_i_mul: "i(16)" => Syntax::FnCall {
			name: "i",
			expr: vec![Syntax::Lit(Literal::Integer(16))],
		},
		test_call_where_clause: "max(a, b where a = 1)" => Syntax::CallWhere(Box::new(CallWhere {
			name: "max",
			arguments: vec![Syntax::Var("a"), Syntax::Var("b")],
			bindings: vec![Binding {
				name: "a",
				parameters: vec![],
				value: Syntax::Lit(Literal::Integer(1)),
			}],
		})),
		test_parse_complex_expr: "(1 + 2) * 3 - 4 ^ 2" => Syntax::BinOp {
			lhs: Box::new(Syntax::BinOp {
				lhs: Box::new(Syntax::BinOp {
					lhs: Box::new(Syntax::Lit(Literal::Integer(1))),
					op: BinaryOp::Add,
					rhs: Box::new(Syntax::Lit(Literal::Integer(2))),
				}),
				op: BinaryOp::Mul,
				rhs: Box::new(Syntax::Lit(Literal::Integer(3))),
			}),
			op: BinaryOp::Sub,
			rhs: Box::new(Syntax::BinOp {
				lhs: Box::new(Syntax::Lit(Literal::Integer(4))),
				op: BinaryOp::Pow,
				rhs: Box::new(Syntax::Lit(Literal::Integer(2))),
			}),
		},
		test_where_clause: "a where a = 1, f(t, u) = t" => Syntax::Where {
			body: Box::new(Syntax::Var("a")),
			bindings: vec![
				Binding {
					name: "a",
					parameters: vec![],
					value: Syntax::Lit(Literal::Integer(1)),
				},
				Binding {
					name: "f",
					parameters: vec!["t", "u"],
					value: Syntax::Var("t"),
				},
			],
		},
		test_piecewise_expr: "{0 otherwise, x + 3 if x < 0}" => Syntax::Piecewise {
			cases: vec![Case {
				value: Syntax::BinOp {
					lhs: Box::new(Syntax::Var("x")),
					op: BinaryOp::Add,
					rhs: Box::new(Syntax::Lit(Literal::Integer(3))),
				},
				condition: Syntax::BinOp {
					lhs: Box::new(Syntax::Var("x")),
					op: BinaryOp::Lt,
					rhs: Box::new(Syntax::Lit(Literal::Integer(0))),
				},
			}],
			otherwise: Some(Box::new(Syntax::Lit(Literal::Integer(0)))),
		}
	}
}
