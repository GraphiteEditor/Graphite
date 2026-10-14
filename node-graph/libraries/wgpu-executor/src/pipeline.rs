use dyn_any::DynAny;
use std::any::Any;
use std::sync::{Arc, OnceLock};

use crate::WgpuExecutor;

pub trait Pipeline: Any + Send + Sync + Sized {
	type Args<'a>;
	type Out: Send;

	fn create(executor: &WgpuExecutor) -> Self;

	fn run(&self, executor: &WgpuExecutor, args: &Self::Args<'_>) -> Self::Out;
}

#[derive(Default, Clone, DynAny)]
pub struct PipelineCache {
	pipeline: Arc<OnceLock<Box<dyn Any + Send + Sync>>>,
	executor: Arc<OnceLock<WgpuExecutor>>,
}

impl core_types::ResetData for PipelineCache {}

impl PipelineCache {
	pub(super) fn init<P: Pipeline>(&self, executor: &WgpuExecutor) {
		self.executor.get_or_init(|| executor.clone());
		self.pipeline.get_or_init(|| Box::new(P::create(executor)));
	}

	/// A cache running this one's pipeline on `executor`, creating the pipeline if this one has none yet.
	/// Unlike [`Self::init`], this leaves `self` unbound, so an executor can keep it without keeping itself alive.
	pub(super) fn bound_to<P: Pipeline>(&self, executor: &WgpuExecutor) -> Self {
		let bound = Self {
			pipeline: self.pipeline.clone(),
			executor: Arc::default(),
		};
		bound.init::<P>(executor);
		bound
	}

	pub fn run<P: Pipeline>(&self, args: &P::Args<'_>) -> P::Out {
		let executor = self.executor.get().expect("PipelineCache not initialized");
		let entry = self.pipeline.get().expect("PipelineCache not initialized");
		let pipeline = (**entry)
			.downcast_ref::<P>()
			.unwrap_or_else(|| panic!("PipelineCache type mismatch: run::<{}>() but init used a different pipeline type", std::any::type_name::<P>(),));
		pipeline.run(executor, args)
	}

	/// The executor the cache was initialized with, or `None` when no GPU is available.
	pub fn executor(&self) -> Option<&WgpuExecutor> {
		self.executor.get()
	}
}

impl std::fmt::Debug for PipelineCache {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("PipelineCache").field("initialized", &self.pipeline.get().is_some()).finish()
	}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PipelineError {
	#[error("The GPU pipeline was not set up")]
	NotInitialized,
	#[error("The GPU pipeline cache holds a pipeline other than `{expected}`")]
	TypeMismatch { expected: &'static str },
}
