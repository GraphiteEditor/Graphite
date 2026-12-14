use crate::graphene_hash::CacheHash;
use crate::list::{Item, List};
use crate::poll::{Interrupt, NodeError, Poll};
use crate::{Context, Node};
use std::hash::{DefaultHasher, Hasher};
use std::sync::{Mutex, PoisonError};

#[derive(Clone, Copy)]
pub struct ClonedNode<T: Clone>(pub T);

impl<T: Clone, I: ?Sized> Node<I> for ClonedNode<T> {
	type Output = T;
	#[inline(always)]
	fn eval(&self, _input: &I) -> Poll<T> {
		Poll::Final(self.0.clone())
	}
}

impl<T: Clone> ClonedNode<T> {
	pub const fn new(value: T) -> ClonedNode<T> {
		ClonedNode(value)
	}
}

impl<T: Clone> From<T> for ClonedNode<T> {
	fn from(value: T) -> Self {
		ClonedNode::new(value)
	}
}

/// Yields a precomputed `Item<T>`, ignoring its input context.
/// Generated list-content variants feed each already-evaluated content slot through this so the kernel's own
/// context modifications become no-ops (the slot was evaluated once, up front, at the ambient footprint).
pub struct PrecomputedItemNode<T>(pub Item<T>);

impl<T: Clone, I: ?Sized> Node<I> for PrecomputedItemNode<T> {
	type Output = Item<T>;
	#[inline(always)]
	fn eval(&self, _input: &I) -> Poll<Item<T>> {
		Poll::Final(self.0.clone())
	}
}

impl<T> PrecomputedItemNode<T> {
	pub const fn new(item: Item<T>) -> Self {
		Self(item)
	}
}

/// The items of a lazy content `List` that a list-content node variant feeds into its kernel one at a time, each through a [`ContentSlot`].
/// The list is evaluated only when a slot's kernel asks for its content, once for each distinct context any slot asks with, so the slots asking alike
/// (like effects all growing the footprint by the same reach) share one evaluation, and a kernel asking with a context of its own gets content evaluated with it.
/// The first context asked with gives the list's length, and so how many slots there are.
pub struct ContentSlots<'n, N, T> {
	content: &'n N,
	/// The hash of each context asked with and its list, in the order they were first asked for.
	evaluated: Mutex<Vec<(u64, Poll<List<T>>)>>,
}

impl<'n, N, T: Clone> ContentSlots<'n, N, T>
where
	N: Node<Context<'static>, Output = List<T>>,
{
	pub fn new(content: &'n N) -> Self {
		Self {
			content,
			evaluated: Mutex::new(Vec::new()),
		}
	}

	/// The slot feeding the item at `index`.
	pub fn slot(&self, index: usize) -> ContentSlot<'_, 'n, N, T> {
		ContentSlot { slots: self, index }
	}

	/// The list evaluated with `context`, evaluating it unless a slot already asked with the same context.
	pub fn evaluate(&self, context: &Context<'static>) -> Poll<List<T>> {
		let mut hasher = DefaultHasher::new();
		context.cache_hash(&mut hasher);
		let hash = hasher.finish();

		if let Some((_, list)) = self.evaluated.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|(evaluated, _)| *evaluated == hash) {
			return list.clone();
		}

		let list = self.content.eval(context);
		self.evaluated.lock().unwrap_or_else(PoisonError::into_inner).push((hash, list.clone()));
		list
	}

	/// How many items the list has at the first context a slot asked for it with, or what interrupted that evaluation. `None` until a slot has asked.
	pub fn first_length(&self) -> Option<Result<usize, Interrupt>> {
		let evaluated = self.evaluated.lock().unwrap_or_else(PoisonError::into_inner);
		let (_, first) = evaluated.first()?;
		Some(match first {
			Poll::Final(list) | Poll::Partial(list) => Ok(list.len()),
			Poll::Fallback(boxed) => Ok(boxed.0.len()),
			Poll::Pending => Err(Interrupt::Pending),
			Poll::Error(error) => Err(Interrupt::Error(error.clone())),
		})
	}

	/// The item at `index` of the list evaluated with `context`. Content whose count of items changes with the context (like a repetition culled to the footprint)
	/// can't be matched up item by item, so it keeps the item from the first context the list was evaluated with.
	fn item(&self, context: &Context<'static>, index: usize) -> Poll<Item<T>> {
		let list = self.evaluate(context);
		let first_length = self.first_length().and_then(Result::ok);

		// Keeps whether the list is partial or a fallback
		let picked = list.map(|list| match first_length.is_none_or(|length| length == list.len()) {
			true => list.clone_item(index),
			false => {
				let evaluated = self.evaluated.lock().unwrap_or_else(PoisonError::into_inner);
				evaluated.first().and_then(|(_, first)| first.clone().value()).and_then(|first| first.clone_item(index))
			}
		});

		let missing = || NodeError::new(format!("The content has no item {index}"));
		match picked {
			Poll::Final(Some(item)) => Poll::Final(item),
			Poll::Partial(Some(item)) => Poll::Partial(item),
			Poll::Fallback(boxed) => match *boxed {
				(Some(item), error) => Poll::Fallback(Box::new((item, error))),
				(None, error) => Poll::Error(Box::new(error)),
			},
			Poll::Final(None) | Poll::Partial(None) => Poll::Error(Box::new(missing())),
			Poll::Pending => Poll::Pending,
			Poll::Error(error) => Poll::Error(error),
		}
	}
}

/// One slot of [`ContentSlots`], evaluating to its item of the content list evaluated with whatever context it's evaluated with.
pub struct ContentSlot<'s, 'n, N, T> {
	slots: &'s ContentSlots<'n, N, T>,
	index: usize,
}

impl<N, T: Clone> Node<Context<'static>> for ContentSlot<'_, '_, N, T>
where
	N: Node<Context<'static>, Output = List<T>>,
{
	type Output = Item<T>;

	fn eval(&self, context: &Context<'static>) -> Poll<Item<T>> {
		self.slots.item(context, self.index)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ExtractFootprint;
	use crate::context::OwnedContextImpl;
	use crate::transform::Footprint;
	use glam::UVec2;
	use std::sync::atomic::{AtomicU32, Ordering};

	/// A list of as many items as its footprint is pixels wide, each its index plus that width, counting its evaluations.
	struct Widths(AtomicU32);

	impl Node<Context<'static>> for Widths {
		type Output = List<u32>;
		fn eval(&self, context: &Context<'static>) -> Poll<List<u32>> {
			self.0.fetch_add(1, Ordering::Relaxed);
			let width = context.try_footprint().map_or(0, |footprint| footprint.resolution.x);
			Poll::Final(List::new_from_elements((0..width).map(|index| index + width).collect()))
		}
	}

	fn context_of_width(width: u32) -> OwnedContextImpl {
		let footprint = Footprint {
			resolution: UVec2::new(width, 1),
			..Footprint::DEFAULT
		};
		OwnedContextImpl::default().with_footprint(footprint)
	}

	fn element(poll: Poll<Item<u32>>) -> Option<u32> {
		poll.value().map(Item::into_element)
	}

	#[test]
	fn slots_evaluate_the_content_once_for_each_context_they_ask_with() {
		let content = Widths(AtomicU32::new(0));
		let slots = ContentSlots::new(&content);
		assert!(slots.first_length().is_none(), "nothing is evaluated until a slot asks");

		// Every slot asking with the same context shares one evaluation, which gives how many slots there are
		for index in 0..3 {
			assert_eq!(element(slots.slot(index).eval(&context_of_width(3).into_context())), Some(index as u32 + 3));
		}
		assert_eq!(content.0.load(Ordering::Relaxed), 1);
		assert_eq!(slots.first_length(), Some(Ok(3)));

		// A slot asking with another context gets the content evaluated with it, once
		let other = || context_of_width(3).with_real_time(1.).into_context();
		for _ in 0..2 {
			assert_eq!(element(slots.slot(1).eval(&other())), Some(4));
		}
		assert_eq!(content.0.load(Ordering::Relaxed), 2);
	}

	#[test]
	fn content_with_another_count_of_items_keeps_each_slots_first_item() {
		let content = Widths(AtomicU32::new(0));
		let slots = ContentSlots::new(&content);
		assert_eq!(element(slots.slot(1).eval(&context_of_width(2).into_context())), Some(3));

		// Four items can't be matched up with the first two, so the slot keeps its item from the first context
		assert_eq!(element(slots.slot(1).eval(&context_of_width(4).into_context())), Some(3));
		assert!(slots.slot(2).eval(&context_of_width(4).into_context()).value().is_none(), "no first item to keep");
	}
}
