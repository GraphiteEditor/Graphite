use core_types::graphene_hash::CacheHash;
use core_types::registry::{DowncastBothNode, DynAnyNode, NODE_REGISTRY, NodeConstructor, PanicNode, TypeErasedBox};
use core_types::{Context, NodeIO, NodeIOTypes, Poll, WasmNotSend, concrete, fn_type};
use dyn_any::StaticType;
use std::hash::DefaultHasher;
use std::hash::Hasher;
use std::sync::Arc;
use std::sync::Mutex;

/// Helps speed up repeated renders in a computationally-heavy part of the node graph.
///
/// Stores the data that last flowed through this node for each of the last two contexts it was evaluated with, and immediately returns that data on subsequent renders with either context.
#[node_macro::node(category("Routing"), icon("NodeMemoize"), path(graphene_core::memo), skip_impl, forwards_input)]
fn memoize<I: CacheHash + Clone + Send, T: Clone + WasmNotSend>(
	input: I,
	/// The expensive upstream computation to cache. Its results for the last two contexts it was evaluated in with a usable value are kept, so it recomputes whenever the context changes to another, such as each frame of an animation it depends on.
	content: impl Node<I, Output = T>,
	#[data] cache: Arc<Mutex<[Option<(u64, Poll<T>)>; 2]>>,
) -> Poll<T> {
	// Caches the output of a given node for each of the last two inputs it was called with, the most recently used first.
	// Two, so a node whose output is read both at a context and at one a downstream node changes (like an effect asking for its content over a footprint grown by its reach)
	// is evaluated once for each rather than alternating between them on every render.
	//
	// A cache hit occurs when an entry has the hash of the call argument, which the node returns without re-evaluating the inner node, moving it to the front.
	// A cache miss evaluates the inner node and stores the result at the front, dropping the least recently used entry.

	let mut hasher = DefaultHasher::new();
	input.cache_hash(&mut hasher);
	let hash = hasher.finish();

	{
		let mut entries = cache.lock().unwrap();
		if let Some(index) = entries.iter().position(|entry| entry.as_ref().is_some_and(|entry| entry.0 == hash)) {
			entries[..=index].rotate_right(1);
			return entries[0].as_ref().expect("the hit entry was moved to the front").1.clone();
		}
	}

	let state = content.eval(&input);
	if !matches!(state, Poll::Pending | Poll::Error(_)) {
		let mut entries = cache.lock().unwrap();
		entries.rotate_right(1);
		entries[0] = Some((hash, state.clone()));
	}
	state
}

/// Registers the Memoize implementation for `T`, as `#[derive(node_macro::Destructure)]` does for each multi-output node struct.
pub fn register_memoize<T: Clone + Send + Sync + StaticType<Static: Sized> + 'static>() {
	let memoize_constructor: NodeConstructor = |mut arguments| {
		let node = MemoizeNode::new(DowncastBothNode::<Context, T>::new(arguments.pop().expect("Not enough arguments provided to construct node")));
		let any: DynAnyNode<Context, _, _> = DynAnyNode::new(node);
		Box::new(any) as TypeErasedBox
	};

	let memoize_types: NodeIOTypes = {
		let node = MemoizeNode::new(PanicNode::<Context, T>::new());
		let mut node_io = NodeIO::<Context>::to_node_io(&node, vec![fn_type!(Context, T)]);
		node_io.call_argument = concrete!(<Context as StaticType>::Static);
		node_io
	};

	let mut registry = NODE_REGISTRY.lock().unwrap();
	registry.entry(memoize::IDENTIFIER).or_default().push((memoize_constructor, memoize_types));
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::Node;
	use std::sync::atomic::{AtomicU32, Ordering};

	struct Fail;

	impl Node<()> for Fail {
		type Output = u32;
		fn eval(&self, _: &()) -> Poll<u32> {
			Poll::error("error")
		}
	}

	#[test]
	fn an_error_records_the_index_of_the_memoized_input() {
		let Poll::Error(error) = MemoizeNode::new(Fail).eval(&()) else { unreachable!() };
		assert_eq!(error.trace(), [0]);
	}

	struct StandIn(Arc<AtomicU32>);

	impl Node<()> for StandIn {
		type Output = u32;
		fn eval(&self, _: &()) -> Poll<u32> {
			self.0.fetch_add(1, Ordering::Relaxed);
			Poll::fallback(1, "stand-in")
		}
	}

	#[test]
	fn a_fallback_is_memoized_with_its_error() {
		let evaluations = Arc::new(AtomicU32::new(0));
		let memo = MemoizeNode::new(StandIn(evaluations.clone()));

		let first = memo.eval(&());
		assert!(matches!(first, Poll::Fallback(_)));
		assert_eq!(memo.eval(&()), first);
		assert_eq!(evaluations.load(Ordering::Relaxed), 1);
	}

	#[test]
	fn a_reset_evaluates_the_memoized_input_again() {
		let evaluations = Arc::new(AtomicU32::new(0));
		let memo = MemoizeNode::new(StandIn(evaluations.clone()));

		memo.eval(&());
		memo.reset();
		memo.eval(&());

		assert_eq!(evaluations.load(Ordering::Relaxed), 2);
	}

	struct Counted(Arc<AtomicU32>);

	impl Node<u32> for Counted {
		type Output = u32;
		fn eval(&self, input: &u32) -> Poll<u32> {
			self.0.fetch_add(1, Ordering::Relaxed);
			Poll::Final(input * 2)
		}
	}

	#[test]
	fn two_alternating_inputs_are_each_evaluated_once_and_a_third_drops_the_least_recent() {
		let evaluations = Arc::new(AtomicU32::new(0));
		let memo = MemoizeNode::new(Counted(evaluations.clone()));

		for _ in 0..3 {
			assert_eq!(memo.eval(&1), Poll::Final(2));
			assert_eq!(memo.eval(&2), Poll::Final(4));
		}
		assert_eq!(evaluations.load(Ordering::Relaxed), 2);

		// The input 1 was used less recently than 2, so a third input drops it
		assert_eq!(memo.eval(&3), Poll::Final(6));
		assert_eq!(memo.eval(&2), Poll::Final(4));
		assert_eq!(evaluations.load(Ordering::Relaxed), 3);
		assert_eq!(memo.eval(&1), Poll::Final(2));
		assert_eq!(evaluations.load(Ordering::Relaxed), 4);
	}
}
