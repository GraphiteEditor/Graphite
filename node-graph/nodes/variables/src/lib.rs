use core_types::{Ctx, list::Item, uuid::VariableId};
use std::{any::Any, collections::BTreeMap, marker::PhantomData, sync::Arc};

type Dynamic = Arc<dyn Any + Send + Sync + 'static>;

#[node_macro::node(transient, inject_scope)]
fn variables(_: impl Ctx, #[scope("variables")] variables: Item<ResolvedVariables>) -> Item<ResolvedVariables> {
	variables
}

#[node_macro::node(transient, skip_impl, adapter(conversion))]
fn resolve_variable<E: Clone + 'static>(
	_: impl Ctx,
	variable_id: Item<VariableId>,
	_element_ty: PhantomData<E>,
	#[scope(variables::IDENTIFIER)] variables: Item<ResolvedVariables>,
) -> Result<Item<E>, ResolveVariableError> {
	let variable_id = variable_id.into_element();
	let variables = variables.into_element();
	variables.get::<E>(variable_id).cloned()
}

#[derive(Debug, thiserror::Error)]
pub enum ResolveVariableError {
	#[error("variable {0} is not defined")]
	MissingVariable(VariableId),
	#[error("expected variable {0} to be of type {1} but got {2}")]
	InvalidType(VariableId, &'static str, String),
}

#[derive(Clone, Default, dyn_any::DynAny)]
pub struct ResolvedVariables {
	values: Arc<BTreeMap<VariableId, Dynamic>>,
	type_names: Arc<BTreeMap<VariableId, String>>,
	nonce: u64,
}

impl ResolvedVariables {
	pub fn new(values: BTreeMap<VariableId, Dynamic>, type_names: BTreeMap<VariableId, String>, nonce: u64) -> Self {
		let (values, type_names) = (Arc::new(values), Arc::new(type_names));
		Self { values, type_names, nonce }
	}

	pub fn get_untyped<'a>(&'a self, id: VariableId) -> Result<&'a Dynamic, ResolveVariableError> {
		self.values.get(&id).ok_or(ResolveVariableError::MissingVariable(id))
	}

	pub fn get<'a, T: 'static>(&'a self, id: VariableId) -> Result<&'a Item<T>, ResolveVariableError> {
		self.get_untyped(id)?.downcast_ref().ok_or_else(|| {
			let name = self.type_names.get(&id).cloned().unwrap_or_else(|| "unknown".to_string());
			ResolveVariableError::InvalidType(id, std::any::type_name::<T>(), name)
		})
	}
}

impl PartialEq for ResolvedVariables {
	fn eq(&self, other: &Self) -> bool {
		self.nonce == other.nonce && Arc::ptr_eq(&self.values, &other.values)
	}
}

impl core::hash::Hash for ResolvedVariables {
	fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
		self.nonce.hash(state);
	}
}

impl graphene_hash::CacheHash for ResolvedVariables {
	fn cache_hash<H: core::hash::Hasher>(&self, state: &mut H) {
		self.nonce.cache_hash(state);
	}
}

impl core::fmt::Debug for ResolvedVariables {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("ResolvedVariables").field("nonce", &self.nonce).finish_non_exhaustive()
	}
}
