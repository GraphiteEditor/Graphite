use crate::compile::registry::{AdapterEdge, Registry};
use crate::ir::{IrInterner, IrType, IrTypeId};
use crate::registry::AdapterKind;
use rustc_hash::FxHashMap;
use std::sync::Arc;

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Cost {
	lossy_conversions: usize,
	purity_losing_conversions: usize,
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
		coercions.iter().map(|coercion| coercion.adapters.cost()).fold(Self::default(), |total, cost| Self {
			lossy_conversions: total.lossy_conversions + cost.lossy_conversions,
			purity_losing_conversions: total.purity_losing_conversions + cost.purity_losing_conversions,
			rank_adapters: total.rank_adapters + cost.rank_adapters,
		})
	}
}

impl InputAdapters {
	pub(crate) fn in_order(self) -> impl Iterator<Item = AdapterEdge> {
		self.conversion.into_iter().chain(self.rank)
	}

	fn cost(self) -> Cost {
		Cost {
			lossy_conversions: usize::from(self.conversion.is_some_and(|conversion| conversion.lossy)),
			purity_losing_conversions: usize::from(self.conversion.is_some_and(|conversion| !conversion.lossy)),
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
