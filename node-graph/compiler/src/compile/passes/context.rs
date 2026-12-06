use crate::compile::context::{ContextFeatures, ContextUse};
use crate::ir::IrNodeId;
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct SourceSetId(u32);

impl SourceSetId {
	const EMPTY: Self = Self(0);
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Analysis {
	pub(crate) features: ContextFeatures,
	pub(crate) sources: SourceSetId,
	#[cfg_attr(not(test), expect(dead_code, reason = "read by the nullification step once it is inserted"))]
	pub(crate) supplies: bool,
}

pub(crate) struct ContextAnalysis {
	analyses: Vec<Analysis>,
	source_sets: Vec<Box<[IrNodeId]>>,
	source_set_ids: FxHashMap<Box<[IrNodeId]>, SourceSetId>,
}

impl Default for ContextAnalysis {
	fn default() -> Self {
		let mut analysis = Self {
			analyses: Vec::new(),
			source_sets: Vec::new(),
			source_set_ids: FxHashMap::default(),
		};
		analysis.clear();
		analysis
	}
}

impl ContextAnalysis {
	pub(crate) fn clear(&mut self) {
		self.analyses.clear();
		self.source_sets.clear();
		self.source_set_ids.clear();
		self.intern_sources(Box::default());
	}

	pub(crate) fn analysis(&self, node: IrNodeId) -> Analysis {
		self.analyses[node.index()]
	}

	pub(crate) fn sources(&self, set: SourceSetId) -> &[IrNodeId] {
		&self.source_sets[set.0 as usize]
	}

	pub(crate) fn record_value(&mut self, node: IrNodeId) {
		self.record(node, |_| Analysis::default());
	}

	pub(crate) fn record_source(&mut self, node: IrNodeId) {
		self.record(node, |analysis| Analysis {
			sources: analysis.intern_sources(Box::new([node])),
			..Analysis::default()
		});
	}

	pub(crate) fn record_proto(&mut self, node: IrNodeId, context_use: ContextUse, inputs: &[IrNodeId]) {
		self.record(node, |analysis| {
			let (combined_features, combined_sources) = analysis.combined(inputs);
			let net_binds = context_use.binds.without(context_use.reads);
			Analysis {
				features: combined_features.without(context_use.binds).union(context_use.reads),
				sources: combined_sources,
				supplies: !combined_features.intersection(net_binds).is_empty(),
			}
		});
	}

	fn combined(&mut self, inputs: &[IrNodeId]) -> (ContextFeatures, SourceSetId) {
		inputs.iter().fold((ContextFeatures::NONE, SourceSetId::EMPTY), |(features, sources), &input| {
			let analysis = self.analysis(input);
			(features.union(analysis.features), self.union_sources(sources, analysis.sources))
		})
	}

	fn union_sources(&mut self, first: SourceSetId, second: SourceSetId) -> SourceSetId {
		if first == second || second == SourceSetId::EMPTY {
			return first;
		}
		if first == SourceSetId::EMPTY {
			return second;
		}

		let mut union: Vec<IrNodeId> = self.sources(first).iter().chain(self.sources(second)).copied().collect();
		union.sort_unstable_by_key(|source| source.index());
		union.dedup();
		self.intern_sources(union.into())
	}

	fn intern_sources(&mut self, sources: Box<[IrNodeId]>) -> SourceSetId {
		if let Some(&id) = self.source_set_ids.get(&sources) {
			return id;
		}

		let id = SourceSetId(u32::try_from(self.source_sets.len()).expect("fewer than 2^32 source sets"));
		self.source_sets.push(sources.clone());
		self.source_set_ids.insert(sources, id);
		id
	}

	fn record(&mut self, node: IrNodeId, analysis: impl FnOnce(&mut Self) -> Analysis) {
		if node.index() < self.analyses.len() {
			return;
		}

		debug_assert_eq!(node.index(), self.analyses.len(), "every IR node is analyzed when it is built");
		let analysis = analysis(self);
		self.analyses.push(analysis);
	}
}
