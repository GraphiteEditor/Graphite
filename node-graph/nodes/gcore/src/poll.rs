use core_types::context::{CloneVarArgs, ExtractAll};
use core_types::list::{Bundle, Item};
use core_types::{CacheHash, Color, Context, Ctx, OwnedContextImpl, Poll};
use glam::{DAffine2, DVec2};
use graphic_types::vector_types::Gradient;
use graphic_types::{Artboard, Generator, Graphic, Vector};
use raster_types::{CPU, GPU, Raster};

/// The states of the content that the Fallback node uses its fallback in place of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, CacheHash, dyn_any::DynAny, node_macro::ChoiceType)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[widget(Dropdown)]
pub enum FallbackTrigger {
	/// Until the content has finished loading.
	WhileLoading,
	/// Where the content failed.
	#[default]
	OnFailure,
	/// Until the content has finished loading, and where it failed.
	Both,
}

impl FallbackTrigger {
	pub fn while_loading(self) -> bool {
		matches!(self, Self::WhileLoading | Self::Both)
	}

	pub fn on_failure(self) -> bool {
		matches!(self, Self::OnFailure | Self::Both)
	}
}

/// Uses the fallback in place of the content while the content is still loading, where it failed, or both.
#[node_macro::node(category("Routing"), keywords("Catch", "Placeholder"), icon("NodeFallback"), version(2))]
fn fallback<T>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll,
	/// The content to use normally. It may take time to load, like a resource fetched from the web, or it may fail.
	#[expose]
	#[implementations(
		Context -> Item<String>,
		Context -> Item<bool>,
		Context -> Item<f64>,
		Context -> Item<i64>,
		Context -> Item<DVec2>,
		Context -> Item<DAffine2>,
		Context -> Item<Vector>,
		Context -> Item<Graphic>,
		Context -> Item<Raster<CPU>>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<Generator>,
		Context -> Item<Artboard>,
		Context -> Item<Bundle<String>>,
		Context -> Item<Bundle<bool>>,
		Context -> Item<Bundle<f64>>,
		Context -> Item<Bundle<i64>>,
		Context -> Item<Bundle<DVec2>>,
		Context -> Item<Bundle<DAffine2>>,
		Context -> Item<Bundle<Vector>>,
		Context -> Item<Bundle<Graphic>>,
		Context -> Item<Bundle<Raster<CPU>>>,
		Context -> Item<Bundle<Raster<GPU>>>,
		Context -> Item<Bundle<Color>>,
		Context -> Item<Bundle<Gradient>>,
		Context -> Item<Bundle<Generator>>,
		Context -> Item<Bundle<Artboard>>,
	)]
	content: impl Node<Context<'static>, Output = T>,
	/// What to use in place of the content while it loads or where it failed, such as a loading graphic. It replaces any preview or stand-in value the content produced, and it's only computed when it's needed.
	#[implementations(
		Context -> Item<String>,
		Context -> Item<bool>,
		Context -> Item<f64>,
		Context -> Item<i64>,
		Context -> Item<DVec2>,
		Context -> Item<DAffine2>,
		Context -> Item<Vector>,
		Context -> Item<Graphic>,
		Context -> Item<Raster<CPU>>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<Generator>,
		Context -> Item<Artboard>,
		Context -> Item<Bundle<String>>,
		Context -> Item<Bundle<bool>>,
		Context -> Item<Bundle<f64>>,
		Context -> Item<Bundle<i64>>,
		Context -> Item<Bundle<DVec2>>,
		Context -> Item<Bundle<DAffine2>>,
		Context -> Item<Bundle<Vector>>,
		Context -> Item<Bundle<Graphic>>,
		Context -> Item<Bundle<Raster<CPU>>>,
		Context -> Item<Bundle<Raster<GPU>>>,
		Context -> Item<Bundle<Color>>,
		Context -> Item<Bundle<Gradient>>,
		Context -> Item<Bundle<Generator>>,
		Context -> Item<Bundle<Artboard>>,
	)]
	fallback: impl Node<Context<'static>, Output = T>,
	/// Whether the fallback stands in for content that's still loading, content that failed, or both.
	when: Item<FallbackTrigger>,
	/// Hides the error of failed content the fallback replaces, as the 'Suppress Error' node does, rather than still showing it.
	#[widget(ParsedWidgetOverride::Custom = "fallback_suppress_error")]
	suppress_error: Item<bool>,
) -> Poll<T> {
	let ctx = OwnedContextImpl::from(ctx).into_context();
	let when = *when.element();

	let error = match content.eval(&ctx) {
		// The fallback stands in provisionally, so the content replaces it once finished
		Poll::Pending | Poll::Partial(_) if when.while_loading() => {
			return match fallback.eval(&ctx) {
				Poll::Final(value) | Poll::Partial(value) => Poll::Partial(value),
				Poll::Fallback(boxed) => Poll::Partial(boxed.0),
				state => state,
			};
		}
		Poll::Fallback(boxed) if when.on_failure() => boxed.1,
		Poll::Error(error) if when.on_failure() => *error,
		state => return state,
	};

	// A suppressed error leaves the fallback's own result, including any error the fallback raises itself
	if *suppress_error.element() {
		return fallback.eval(&ctx);
	}

	// The content's error stays on, in place of any the fallback had
	match fallback.eval(&ctx) {
		Poll::Final(value) => Poll::Fallback(Box::new((value, error))),
		Poll::Fallback(boxed) => Poll::Fallback(Box::new((boxed.0, error))),
		state => state,
	}
}

/// Keeps the value a failed node still gave, and hides its error. A failure without a value still stops everything that depends on it.
#[node_macro::node(category("Routing"), keywords("Ignore Error"), icon("NodeSuppressError"))]
fn suppress_error<T>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll,
	/// The content whose error is hidden, as long as the failing node still produced a stand-in value to continue with.
	#[expose]
	#[implementations(
		Context -> Item<String>,
		Context -> Item<bool>,
		Context -> Item<f64>,
		Context -> Item<i64>,
		Context -> Item<DVec2>,
		Context -> Item<DAffine2>,
		Context -> Item<Vector>,
		Context -> Item<Graphic>,
		Context -> Item<Raster<CPU>>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<Generator>,
		Context -> Item<Artboard>,
		Context -> Item<Bundle<String>>,
		Context -> Item<Bundle<bool>>,
		Context -> Item<Bundle<f64>>,
		Context -> Item<Bundle<i64>>,
		Context -> Item<Bundle<DVec2>>,
		Context -> Item<Bundle<DAffine2>>,
		Context -> Item<Bundle<Vector>>,
		Context -> Item<Bundle<Graphic>>,
		Context -> Item<Bundle<Raster<CPU>>>,
		Context -> Item<Bundle<Raster<GPU>>>,
		Context -> Item<Bundle<Color>>,
		Context -> Item<Bundle<Gradient>>,
		Context -> Item<Bundle<Generator>>,
		Context -> Item<Bundle<Artboard>>,
	)]
	content: impl Node<Context<'static>, Output = T>,
) -> Poll<T> {
	match content.eval(&OwnedContextImpl::from(ctx).into_context()) {
		Poll::Fallback(boxed) => Poll::Final(boxed.0),
		state => state,
	}
}

/// Raises an error with the message while the condition is true, so a custom node can reject input it can't work with.
#[node_macro::node(category("Routing"), keywords("Warning", "Report Error", "Assert", "Raise Error"), icon("NodeThrowError"))]
fn throw_error<T>(
	_: impl Ctx,
	/// The value passed through unchanged while the condition is false.
	#[implementations(
		Item<String>,
		Item<bool>,
		Item<f64>,
		Item<i64>,
		Item<DVec2>,
		Item<DAffine2>,
		Item<Vector>,
		Item<Graphic>,
		Item<Raster<CPU>>,
		Item<Raster<GPU>>,
		Item<Color>,
		Item<Gradient>,
		Item<Generator>,
		Item<Artboard>,
		Item<Bundle<String>>,
		Item<Bundle<bool>>,
		Item<Bundle<f64>>,
		Item<Bundle<i64>>,
		Item<Bundle<DVec2>>,
		Item<Bundle<DAffine2>>,
		Item<Bundle<Vector>>,
		Item<Bundle<Graphic>>,
		Item<Bundle<Raster<CPU>>>,
		Item<Bundle<Raster<GPU>>>,
		Item<Bundle<Color>>,
		Item<Bundle<Gradient>>,
		Item<Bundle<Generator>>,
		Item<Bundle<Artboard>>,
	)]
	value: T,
	/// Whether to raise the error. Usually wired from a comparison that detects an unacceptable value.
	condition: Item<bool>,
	/// The error text shown to the user, which should explain what's wrong with the input and how to fix it.
	#[default("Error")]
	message: Item<String>,
	/// Whether to let the value continue onward despite the error. When off, everything that depends on this node stops until the condition is false again.
	keep_value: Item<bool>,
) -> Poll<T> {
	if !*condition.element() {
		return Poll::Final(value);
	}

	let message = message.into_element();
	if *keep_value.element() { Poll::fallback(value, message) } else { Poll::error(message) }
}

#[cfg(test)]
mod test {
	use super::*;
	use core_types::Node;

	struct Fixed<T>(Poll<T>);

	impl<T: Clone> Node<Context<'static>> for Fixed<T> {
		type Output = T;
		fn eval(&self, _: &Context<'static>) -> Poll<T> {
			self.0.clone()
		}
	}

	fn item<T>(value: T) -> Item<T> {
		Item::new_from_element(value)
	}

	fn eval<N: Node<Context<'static>>>(node: N) -> Poll<N::Output> {
		node.eval(&Context::default())
	}

	fn error_of<T>(state: Poll<T>) -> (String, Vec<usize>) {
		let error = match state {
			Poll::Fallback(boxed) => boxed.1,
			Poll::Error(error) => *error,
			_ => panic!("Expected an error"),
		};
		(error.to_string(), error.trace().to_vec())
	}

	fn fallback_of(content: Poll<Item<f64>>, fallback: Poll<Item<f64>>, when: FallbackTrigger, suppress_error: bool) -> Poll<Item<f64>> {
		eval(FallbackNode::new(
			Fixed(content),
			Fixed(fallback),
			Fixed(Poll::Final(item(when))),
			Fixed(Poll::Final(item(suppress_error))),
		))
	}

	#[test]
	fn while_loading_replaces_only_unfinished_content() {
		let fallback = |content| fallback_of(content, Poll::Final(item(2.)), FallbackTrigger::WhileLoading, false);
		assert_eq!(fallback(Poll::Pending), Poll::Partial(item(2.)));
		assert_eq!(fallback(Poll::Partial(item(1.))), Poll::Partial(item(2.)));
		assert_eq!(fallback(Poll::Final(item(1.))), Poll::Final(item(1.)));
		assert_eq!(error_of(fallback(Poll::error("failed"))), ("failed".to_string(), vec![0]));

		let suppressed = fallback_of(Poll::error("failed"), Poll::Final(item(2.)), FallbackTrigger::WhileLoading, true);
		assert_eq!(error_of(suppressed), ("failed".to_string(), vec![0]), "Suppressing has no effect while loading");
	}

	#[test]
	fn on_failure_keeps_the_content_error() {
		let fallback = |content| fallback_of(content, Poll::Final(item(2.)), FallbackTrigger::OnFailure, false);
		assert_eq!(fallback(Poll::Final(item(1.))), Poll::Final(item(1.)));
		assert_eq!(fallback(Poll::Pending), Poll::Pending);

		let Poll::Fallback(boxed) = fallback(Poll::error("failed")) else {
			panic!("A failure should fall back")
		};
		assert_eq!(boxed.0, item(2.));
		assert_eq!(error_of(Poll::Fallback(boxed)), ("failed".to_string(), vec![0]));

		let Poll::Fallback(boxed) = fallback(Poll::fallback(item(1.), "own stand-in")) else {
			panic!("A failure should fall back")
		};
		assert_eq!(boxed.0, item(2.), "The fallback replaces the failed node's own stand-in");
		assert_eq!(error_of(Poll::Fallback(boxed)), ("own stand-in".to_string(), vec![0]));

		let provisional = fallback_of(Poll::error("failed"), Poll::Partial(item(2.)), FallbackTrigger::OnFailure, false);
		assert_eq!(provisional, Poll::Partial(item(2.)), "An error with a provisional value is held back");
	}

	#[test]
	fn on_failure_with_the_error_suppressed_uses_the_fallback_alone() {
		let fallback = |content| fallback_of(content, Poll::Final(item(2.)), FallbackTrigger::OnFailure, true);
		assert_eq!(fallback(Poll::Final(item(1.))), Poll::Final(item(1.)));
		assert_eq!(fallback(Poll::Partial(item(1.))), Poll::Partial(item(1.)));
		assert_eq!(fallback(Poll::Pending), Poll::Pending);
		assert_eq!(fallback(Poll::fallback(item(1.), "stand-in")), Poll::Final(item(2.)));
		assert_eq!(fallback(Poll::error("failed")), Poll::Final(item(2.)));

		let failing_fallback = fallback_of(Poll::error("first"), Poll::error("second"), FallbackTrigger::OnFailure, true);
		assert_eq!(error_of(failing_fallback), ("second".to_string(), vec![1]));
	}

	#[test]
	fn both_replaces_unfinished_and_failed_content() {
		let fallback = |content| fallback_of(content, Poll::Final(item(2.)), FallbackTrigger::Both, false);
		assert_eq!(fallback(Poll::Pending), Poll::Partial(item(2.)));
		assert_eq!(fallback(Poll::Final(item(1.))), Poll::Final(item(1.)));

		let Poll::Fallback(boxed) = fallback(Poll::error("failed")) else {
			panic!("A failure should fall back")
		};
		assert_eq!(boxed.0, item(2.));
	}

	#[test]
	fn suppress_error_hides_only_an_error_with_a_value() {
		let suppress = |content| eval(SuppressErrorNode::new(Fixed(content)));
		assert_eq!(suppress(Poll::fallback(item(1.), "stand-in")), Poll::Final(item(1.)));
		assert_eq!(suppress(Poll::Partial(item(1.))), Poll::Partial(item(1.)));
		assert_eq!(error_of(suppress(Poll::error("failed"))), ("failed".to_string(), vec![0]));
	}

	#[test]
	fn throw_error_stops_or_keeps_the_value() {
		let message = || Item::new_from_element("too small".to_string());
		let flag = Item::new_from_element;

		assert_eq!(throw_error((), item(1.), flag(false), message(), flag(false)), Poll::Final(item(1.)));
		assert_eq!(error_of(throw_error((), item(1.), flag(true), message(), flag(false))), ("too small".to_string(), vec![]));
		let Poll::Fallback(boxed) = throw_error((), item(1.), flag(true), message(), flag(true)) else {
			panic!("Keeping the value should fall back")
		};
		assert_eq!(boxed.0, item(1.));
		assert_eq!(boxed.1.to_string(), "too small");
	}
}
