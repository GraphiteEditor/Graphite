use super::Passes;
use super::context::ContextDependencies;
use super::typing::Selection;
use crate::compile::context::ContextUse;
use crate::compile::output::CompileErrorKind;
use crate::compile::registry::NullificationBuiltins;
use crate::ir::{IrIdentifierId, IrNodeId, IrNodeKind};
use crate::registry::ReflectedSource;
use rustc_hash::FxHashMap;

#[derive(Default)]
pub(crate) struct ModificationConstants {
	by_dependencies: FxHashMap<ContextDependencies, IrNodeId>,
}

impl ModificationConstants {
	pub(crate) fn clear(&mut self) {
		self.by_dependencies.clear();
	}
}

impl Passes<'_> {
	pub(super) fn nullify_inputs(&mut self, inputs: &mut [IrNodeId], context_use: ContextUse, of_inputs: ContextDependencies) -> Result<(), CompileErrorKind> {
		if self.typing.registry.nullification.is_none() {
			return Ok(());
		}

		let features = ContextDependencies::of_output(of_inputs, context_use).features;
		let introduces_features = !features.without(of_inputs.features).is_empty();

		for input in inputs {
			let analysis = self.context.analysis(*input);
			let differs = introduces_features || analysis.dependencies != of_inputs;
			if (analysis.supplies || differs) && self.is_proto(*input) {
				*input = self.nullified(*input, analysis.dependencies)?;
			}
		}
		Ok(())
	}

	fn nullified(&mut self, input: IrNodeId, dependencies: ContextDependencies) -> Result<IrNodeId, CompileErrorKind> {
		let registry = self.typing.registry;
		let Some(builtins) = &registry.nullification else { return Ok(input) };

		let memoized = self.build_wrapper(builtins.memoize, &[input])?;
		let modification = self.modification_constant(builtins, dependencies);
		self.build_wrapper(builtins.context_modification, &[memoized, modification])
	}

	pub(crate) fn build_output_dependencies(&mut self, context_use: ContextUse, inputs: &[IrNodeId]) -> Result<IrNodeId, CompileErrorKind> {
		let registry = self.typing.registry;
		let builtins = registry.nullification.as_ref().ok_or(CompileErrorKind::NoNullificationImplementation)?;

		let of_inputs = self.context.dependencies_of(inputs);
		Ok(self.modification_constant(builtins, ContextDependencies::of_output(of_inputs, context_use)))
	}

	fn build_wrapper(&mut self, identifier: IrIdentifierId, inputs: &[IrNodeId]) -> Result<IrNodeId, CompileErrorKind> {
		let input_types: Vec<_> = inputs.iter().map(|&input| self.construction.node_type(input)).collect();
		let call_argument = self.typing.registry.context;
		let selection = self
			.typing
			.select(self.construction.interner_mut(), identifier, call_argument, &input_types)
			.ok()
			.filter(Selection::needs_no_adapters)
			.ok_or(CompileErrorKind::NoNullificationImplementation)?;

		let node = self.construction.builder.proto(identifier, selection.implementation, selection.node_type, inputs);
		let of_inputs = self.context.dependencies_of(inputs);
		self.context.record_proto(node, selection.context_use, of_inputs);
		Ok(node)
	}

	fn modification_constant(&mut self, builtins: &NullificationBuiltins, dependencies: ContextDependencies) -> IrNodeId {
		if let Some(&node) = self.modification_constants.by_dependencies.get(&dependencies) {
			return node;
		}

		let feature_names: Vec<&str> = self.typing.registry.feature_names.names(dependencies.features).collect();
		let arena = self.construction.builder.arena();
		let sources: Vec<ReflectedSource> = self
			.context
			.sources(dependencies.sources)
			.iter()
			.filter_map(|&source| match arena.node(source).kind {
				IrNodeKind::Reflection(id) => {
					let reflected = arena.reflection(id);
					Some(ReflectedSource {
						path: &reflected.path,
						adapted_input: reflected.adapted_input,
					})
				}
				_ => None,
			})
			.collect();
		let description = (builtins.modification)(&feature_names, &sources);

		let value_type = self.construction.interner_mut().intern_description(&description.ty);
		let node = self.build_adapter_constant(value_type, description.hash, description.payload);
		self.modification_constants.by_dependencies.insert(dependencies, node);
		node
	}

	fn is_proto(&self, node: IrNodeId) -> bool {
		matches!(self.construction.builder.arena().node(node).kind, IrNodeKind::Proto { .. })
	}
}
