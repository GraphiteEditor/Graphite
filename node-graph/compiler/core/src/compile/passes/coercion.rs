use crate::compile::registry::{AdapterEdge, Registry};
use crate::registry::AdapterKind;
use crate::types::TypeHandle;
use rustc_hash::FxHashMap;
use std::ops::Add;
use std::sync::Arc;

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Cost {
	context_reading_adapters: usize,
	two_way_conversions: usize,
	one_way_conversions: usize,
	rank_adapters: usize,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct InputAdapters {
	steps: [Option<AdapterEdge>; 2],
}

#[derive(Clone, Copy)]
pub(crate) struct Coercion {
	pub(crate) input_type: TypeHandle,
	pub(crate) adapters: InputAdapters,
}

pub(crate) struct Coercions {
	cheapest_first: Box<[Coercion]>,
	by_input_type: FxHashMap<TypeHandle, Coercion>,
}

pub(crate) type CoercionCache = FxHashMap<TypeHandle, Arc<Coercions>>;

impl Coercions {
	pub(crate) fn cheapest_first(&self) -> &[Coercion] {
		&self.cheapest_first
	}

	pub(crate) fn to(&self, input_type: TypeHandle) -> Option<Coercion> {
		self.by_input_type.get(&input_type).copied()
	}
}

impl Add for Cost {
	type Output = Self;

	fn add(self, other: Self) -> Self {
		Self {
			context_reading_adapters: self.context_reading_adapters + other.context_reading_adapters,
			two_way_conversions: self.two_way_conversions + other.two_way_conversions,
			one_way_conversions: self.one_way_conversions + other.one_way_conversions,
			rank_adapters: self.rank_adapters + other.rank_adapters,
		}
	}
}

impl Coercion {
	pub(crate) fn cost(&self) -> Cost {
		self.adapters.cost()
	}
}

impl InputAdapters {
	pub(crate) fn in_order(self) -> impl Iterator<Item = AdapterEdge> {
		self.steps.into_iter().flatten()
	}

	fn cost(self) -> Cost {
		let count = |matches: fn(&AdapterEdge) -> bool| self.in_order().filter(matches).count();
		Cost {
			context_reading_adapters: count(|step| !step.context_use.reads.is_empty()),
			two_way_conversions: count(|step| step.kind == AdapterKind::Conversion && step.two_way),
			one_way_conversions: count(|step| step.kind == AdapterKind::Conversion && !step.two_way),
			rank_adapters: count(|step| step.kind == AdapterKind::Rank),
		}
	}
}

pub(crate) fn coercions_of(cache: &mut CoercionCache, registry: &Registry, provided: TypeHandle) -> Arc<Coercions> {
	cache.entry(provided).or_insert_with(|| reachable_coercions(registry, provided)).clone()
}

fn reachable_coercions(registry: &Registry, provided: TypeHandle) -> Arc<Coercions> {
	let mut coercions = vec![Coercion {
		input_type: provided,
		adapters: InputAdapters::default(),
	}];

	for (first, second) in [(AdapterKind::Conversion, AdapterKind::Rank), (AdapterKind::Rank, AdapterKind::Conversion)] {
		for first_step in adapter_edges(registry, provided, first) {
			coercions.push(adapted(first_step, None));
			for second_step in adapter_edges(registry, first_step.output, second) {
				coercions.push(adapted(first_step, Some(second_step)));
			}
		}
	}

	coercions.sort_by_key(|coercion| coercion.adapters.cost());
	let mut by_input_type = FxHashMap::default();
	coercions.retain(|coercion| {
		let first_to_its_input_type = !by_input_type.contains_key(&coercion.input_type);
		if first_to_its_input_type {
			by_input_type.insert(coercion.input_type, *coercion);
		}
		first_to_its_input_type
	});

	Arc::new(Coercions {
		cheapest_first: coercions.into(),
		by_input_type,
	})
}

fn adapted(first: AdapterEdge, second: Option<AdapterEdge>) -> Coercion {
	let last = second.unwrap_or(first);
	Coercion {
		input_type: last.output,
		adapters: InputAdapters { steps: [Some(first), second] },
	}
}

fn adapter_edges(registry: &Registry, wire: TypeHandle, kind: AdapterKind) -> impl Iterator<Item = AdapterEdge> + '_ {
	registry.adapter_edges_from(wire).iter().filter(move |edge| edge.kind == kind).copied()
}
