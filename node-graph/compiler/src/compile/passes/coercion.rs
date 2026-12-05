use crate::compile::registry::{AdapterEdge, Registry};
use crate::ir::{IrInterner, IrType, IrTypeId};
use crate::registry::AdapterKind;
use rustc_hash::FxHashMap;
use std::sync::Arc;

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Cost {
	conversions: usize,
	rank_adapters: usize,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct InputAdapters {
	conversion: Option<AdapterEdge>,
	rank: Option<AdapterEdge>,
}

#[derive(Clone, Copy)]
pub(crate) struct Coercion {
	pub(crate) node_type: IrTypeId,
	pub(crate) adapters: InputAdapters,
}

pub(crate) type CoercionCache = FxHashMap<IrTypeId, Arc<[Coercion]>>;

impl Cost {
	pub(crate) fn total(coercions: &[Coercion]) -> Self {
		Self {
			conversions: coercions.iter().filter(|coercion| coercion.adapters.conversion.is_some()).count(),
			rank_adapters: coercions.iter().filter(|coercion| coercion.adapters.rank.is_some()).count(),
		}
	}
}

impl InputAdapters {
	pub(crate) fn in_order(self) -> impl Iterator<Item = AdapterEdge> {
		self.conversion.into_iter().chain(self.rank)
	}

	fn cost(self) -> Cost {
		Cost {
			conversions: usize::from(self.conversion.is_some()),
			rank_adapters: usize::from(self.rank.is_some()),
		}
	}
}

pub(crate) fn coercions_of(cache: &mut CoercionCache, registry: &Registry, interner: &IrInterner, provided: IrTypeId) -> Arc<[Coercion]> {
	cache.entry(provided).or_insert_with(|| reachable_coercions(registry, interner, provided)).clone()
}

fn reachable_coercions(registry: &Registry, interner: &IrInterner, provided: IrTypeId) -> Arc<[Coercion]> {
	let mut coercions = vec![Coercion {
		node_type: provided,
		adapters: InputAdapters::default(),
	}];

	if let IrType::Function { output: wire, .. } = interner.ty(provided) {
		for rank in adapter_edges(registry, wire, AdapterKind::Rank) {
			coercions.push(adapted(None, rank));
		}
		for conversion in adapter_edges(registry, wire, AdapterKind::Conversion) {
			coercions.push(adapted(None, conversion));
			for rank in adapter_edges(registry, conversion.output, AdapterKind::Rank) {
				coercions.push(adapted(Some(conversion), rank));
			}
		}
	}

	coercions.sort_by_key(|coercion| coercion.adapters.cost());
	coercions.into()
}

fn adapted(conversion: Option<AdapterEdge>, last: AdapterEdge) -> Coercion {
	let adapters = match last.kind {
		AdapterKind::Conversion => InputAdapters { conversion: Some(last), rank: None },
		AdapterKind::Rank => InputAdapters { conversion, rank: Some(last) },
	};
	Coercion { node_type: last.node_type, adapters }
}

fn adapter_edges(registry: &Registry, wire: IrTypeId, kind: AdapterKind) -> impl Iterator<Item = AdapterEdge> + '_ {
	registry.adapter_edges_from(wire).iter().filter(move |edge| edge.kind == kind).copied()
}
