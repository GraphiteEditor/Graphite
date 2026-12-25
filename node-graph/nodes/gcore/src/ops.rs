use core_types::graphene_hash::CacheHash;
use core_types::list::{AttributeValueDyn, Bundle, Item, List};
use core_types::{Ctx, ops::Convert};
use std::marker::PhantomData;

// Re-export TypeNode from core-types for convenience
pub use core_types::ops::TypeNode;

/// Passes through the input value without changing it. The node graph draws it as a redirect dot, for routing a wire around other nodes.
#[node_macro::node(category(""), skip_impl, forwards_input, version(2))]
fn passthrough<'i, T: 'i + Send>(
	_: impl Ctx,
	/// Data of any type, given back as is. Placing several of these lets a long wire be routed around other nodes.
	content: T,
) -> T {
	content
}

/// Shifts a whole wire value onto a connector's type through the std `Into` trait, serving the whole-`List` erasure onto `ListDyn` under the input adapter identifier.
#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn into<'i, T: 'i + Send + Into<O>, O: 'i + Send>(_: impl Ctx, value: T, _out_ty: PhantomData<O>) -> O {
	value.into()
}

/// Raises an `Item` wire onto a `List` connector as its one-element list.
#[node_macro::node(transient, skip_impl, adapter(rank))]
fn item_to_list<'i, T: 'i + Send>(_: impl Ctx, value: Item<T>) -> List<T> {
	value.into()
}

/// Boxes a ranked wire's element into a type-erased attribute value, carrying the cell's attributes through the wire.
#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn item_to_attribute_value<'i, T: 'i + Clone + Send + Sync + Default + std::fmt::Debug + PartialEq + CacheHash + 'static>(
	_: impl Ctx,
	value: Item<T>,
	_element_ty: PhantomData<AttributeValueDyn>,
) -> Item<AttributeValueDyn> {
	let (element, attributes) = value.into_parts();
	Item::from_parts(AttributeValueDyn(Box::new(element)), attributes)
}

/// Boxes a whole `List` wire as one type-erased attribute value, for attributes whose per-item value is itself a collection.
#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn list_to_attribute_value<'i, T: 'i + Clone + Send + Sync + Default + std::fmt::Debug + PartialEq + CacheHash + 'static>(
	_: impl Ctx,
	value: T,
	_element_ty: PhantomData<AttributeValueDyn>,
) -> Item<AttributeValueDyn> {
	Item::new_from_element(AttributeValueDyn(Box::new(value)))
}

/// Wraps a whole `List` onto the wire as one rank-0 `Item<Bundle<T>>` so an entire collection can feed a connector that carries it as one opaque cell.
#[node_macro::node(transient, skip_impl, adapter(rank))]
fn bundle<'i, T: 'i + Send>(_: impl Ctx, value: List<T>) -> Item<Bundle<T>> {
	Item::new_from_element(Bundle(value))
}

/// Unwraps a `Bundle` wire back into the whole `List` it carries, restoring the collection after it passed through a connector as one opaque cell.
#[node_macro::node(transient, skip_impl, adapter(rank))]
fn unbundle<'i, T: 'i + Send>(_: impl Ctx, value: Item<Bundle<T>>) -> List<T> {
	value.into_element().0
}

/// Converts an `Item` wire's element to a different element type it can produce through the std `Into` trait,
/// letting a convertible wire feed an `Item` connector whose element type it does not match by identity.
#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn into_item<'i, T: 'i + Send + Into<E>, E: 'i + Send>(_: impl Ctx, value: Item<T>, _element_ty: PhantomData<E>) -> Item<E> {
	let (value, attributes) = value.into_parts();
	Item::from_parts(value.into(), attributes)
}

/// The `List` counterpart of `into_item`, converting every element to a different element type it can produce.
#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn into_list<'i, T: 'i + Send + Clone + Into<E>, E: 'i + Send>(_: impl Ctx, value: List<T>, _element_ty: PhantomData<E>) -> List<E> {
	value
		.into_iter()
		.map(|item| {
			let (value, attributes) = item.into_parts();
			Item::from_parts(value.into(), attributes)
		})
		.collect()
}

/// Moves a whole `Item` wire inside an element type like `Graphic` that embeds ranked values as its variants.
/// The attributes describe the element they arrived with, so they travel inside it and the fresh envelope starts empty.
#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn embed_item<'i, T: 'i + Send, E: 'i + Send + From<Item<T>>>(_: impl Ctx, value: Item<T>, _element_ty: PhantomData<E>) -> Item<E> {
	Item::new_from_element(value.into())
}

/// The `List` counterpart of `embed_item`, each item moving whole inside its own embedding element.
#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn embed_list<'i, T: 'i + Send + Clone, E: 'i + Send + From<Item<T>>>(_: impl Ctx, value: List<T>, _element_ty: PhantomData<E>) -> List<E> {
	value.into_iter().map(|item| Item::new_from_element(E::from(item))).collect()
}

/// The [`Convert`]-based counterpart of `into_item`, casting an `Item` wire's element to a connector's numeric element type.
#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn convert_item<'i, T: 'i + Send + Convert<E, ()>, E: 'i + Send>(_: impl Ctx, value: Item<T>, _element_ty: PhantomData<E>) -> Item<E> {
	let (value, attributes) = value.into_parts();

	Item::from_parts(value.convert(()), attributes)
}

/// The `List` counterpart of `convert_item`, casting every element to the connector's numeric element type.
#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn convert_list<'i, T: 'i + Send + Clone + Convert<E, ()>, E: 'i + Send + Clone>(_: impl Ctx, value: List<T>, _element_ty: PhantomData<E>) -> List<E> {
	let mut result = List::default();
	for item in value.into_iter() {
		let (value, attributes) = item.into_parts();
		result.push(Item::from_parts(value.convert(()), attributes));
	}

	result
}

#[cfg(test)]
mod test {
	use super::*;

	#[test]
	pub fn passthrough_node() {
		assert_eq!(passthrough((), &4), &4);
	}
}

/// Turns the `()` value of a disconnected generic input into the default of the element type a connector needs.
#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn unset_to_item<'i, E: 'i + Send + Default>(_: impl Ctx, _value: (), _element_ty: PhantomData<E>) -> Item<E> {
	Item::new_from_element(E::default())
}

/// The `List` counterpart of `unset_to_item`, giving an empty list.
#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn unset_to_list<'i, E: 'i + Send>(_: impl Ctx, _value: (), _element_ty: PhantomData<E>) -> List<E> {
	List::default()
}
