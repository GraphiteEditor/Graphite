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
	steps: [Option<AdapterEdge>; 2],
}

#[derive(Clone, Copy)]
pub(crate) struct Coercion {
	pub(crate) node_type: IrTypeId,
	pub(crate) adapters: InputAdapters,
}

pub(crate) struct Coercions {
	cheapest_first: Box<[Coercion]>,
	by_node_type: FxHashMap<IrTypeId, Coercion>,
}

pub(crate) type CoercionCache = FxHashMap<IrTypeId, Arc<Coercions>>;

impl Coercions {
	pub(crate) fn cheapest_first(&self) -> &[Coercion] {
		&self.cheapest_first
	}

	pub(crate) fn to(&self, node_type: IrTypeId) -> Option<Coercion> {
		self.by_node_type.get(&node_type).copied()
	}
}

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
		self.steps.into_iter().flatten()
	}

	fn cost(self) -> Cost {
		let count = |matches: fn(&AdapterEdge) -> bool| self.in_order().filter(matches).count();
		Cost {
			lossy_conversions: count(|step| step.kind == AdapterKind::Conversion && step.lossy),
			purity_losing_conversions: count(|step| step.kind == AdapterKind::Conversion && !step.lossy),
			rank_adapters: count(|step| step.kind == AdapterKind::Rank),
		}
	}
}

pub(crate) fn coercions_of(cache: &mut CoercionCache, registry: &Registry, interner: &IrInterner, provided: IrTypeId) -> Arc<Coercions> {
	cache.entry(provided).or_insert_with(|| reachable_coercions(registry, interner, provided)).clone()
}

fn reachable_coercions(registry: &Registry, interner: &IrInterner, provided: IrTypeId) -> Arc<Coercions> {
	let mut coercions = vec![Coercion {
		node_type: provided,
		adapters: InputAdapters::default(),
	}];

	if let IrType::Function { output: wire, .. } = interner.ty(provided) {
		for (first, second) in [(AdapterKind::Conversion, AdapterKind::Rank), (AdapterKind::Rank, AdapterKind::Conversion)] {
			for first_step in adapter_edges(registry, wire, first) {
				coercions.push(adapted(first_step, None));
				for second_step in adapter_edges(registry, first_step.output, second) {
					coercions.push(adapted(first_step, Some(second_step)));
				}
			}
		}
	}

	coercions.sort_by_key(|coercion| coercion.adapters.cost());
	let mut by_node_type = FxHashMap::default();
	coercions.retain(|coercion| {
		let first_to_its_node_type = !by_node_type.contains_key(&coercion.node_type);
		if first_to_its_node_type {
			by_node_type.insert(coercion.node_type, *coercion);
		}
		first_to_its_node_type
	});

	Arc::new(Coercions {
		cheapest_first: coercions.into(),
		by_node_type,
	})
}

fn adapted(first: AdapterEdge, second: Option<AdapterEdge>) -> Coercion {
	let last = second.unwrap_or(first);
	Coercion {
		node_type: last.node_type,
		adapters: InputAdapters { steps: [Some(first), second] },
	}
}

fn adapter_edges(registry: &Registry, wire: IrTypeId, kind: AdapterKind) -> impl Iterator<Item = AdapterEdge> + '_ {
	registry.adapter_edges_from(wire).iter().filter(move |edge| edge.kind == kind).copied()
}
