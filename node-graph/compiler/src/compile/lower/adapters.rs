use super::{InstanceId, Lowering};
use crate::compile::output::CompileErrorKind;
use crate::compile::passes::ProtoPlan;
use crate::compile::registry::ImplicitInput;
use crate::ids::NodeId;
use crate::ir::IrNodeId;

#[derive(Clone, Copy)]
pub(super) struct ImplicitSite {
	pub(super) instance: InstanceId,
	pub(super) node: Option<NodeId>,
}

impl Lowering<'_, '_> {
	#[inline]
	pub(super) fn build_plan(&mut self, site: ImplicitSite, plan: &ProtoPlan) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let Some(secondary_inputs) = self.adapter_secondary_inputs(site, plan)? else { return Ok(None) };
		self.passes.build_planned(plan, &secondary_inputs).map(Some)
	}

	fn adapter_secondary_inputs(&mut self, site: ImplicitSite, plan: &ProtoPlan) -> Result<Option<Vec<IrNodeId>>, CompileErrorKind> {
		if !plan.has_secondary_inputs() {
			return Ok(Some(Vec::new()));
		}

		let registry = self.passes.typing.registry;
		let lowered: Vec<Option<IrNodeId>> = plan
			.secondary_inputs(registry)
			.map(|(input_index, input)| self.implicit_input(site, Some(input_index), input))
			.collect::<Result<_, _>>()?;
		Ok(lowered.into_iter().collect())
	}

	pub(super) fn implicit_input(&mut self, site: ImplicitSite, adapted_input: Option<u32>, input: &ImplicitInput) -> Result<Option<IrNodeId>, CompileErrorKind> {
		match input {
			ImplicitInput::Scope(key) => self.scope_binding(site.instance, key),
			ImplicitInput::Value { ty, hash, payload } => Ok(Some(self.passes.build_adapter_constant(*ty, *hash, payload.clone()))),
			ImplicitInput::Reflection { reflection, ty } => {
				let path = self.document_path(site.instance, site.node);
				Ok(Some(self.passes.build_adapter_reflection(*reflection, *ty, path, adapted_input)))
			}
		}
	}
}
