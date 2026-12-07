use core_types::list::List;
use core_types::registry::{Any, NODE_METADATA};
use core_types::runtime::{AsyncRuntime, RuntimeHandle, Spawn, Task};
use core_types::transform::Footprint;
use core_types::{CacheHash, Context, OwnedContextImpl, Poll};
use graph_craft::application_io::PlatformEditorApi;
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::NodeNetwork;
use graph_craft::document::value::TaggedValue;
use graph_craft::graphene_compiler::Compiler;
use graph_craft::util::DEMO_ART;
use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, compile};
use graphene_compiler::ids::{DocumentId, NetworkLocation};
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler::sink::GraphSink;
use graphene_compiler_adapter::{RegistryAnnotation, RegistryExpansion, import_document, value_injection};
use graphene_compiler_executor::{Executor, RuntimeRegistry};
use graphene_std::{Artboard, Graphic};
use interpreted_executor::dynamic_executor::DynamicExecutor;
use interpreted_executor::node_registry::NODE_REGISTRY;
use interpreted_executor::util::wrap_network_in_scope;
use preprocessor::Preprocessor;
use rustc_hash::FxHasher;
use std::hash::Hasher;
use std::path::Path;
use std::sync::Arc;

const DOCUMENT: DocumentId = DocumentId(0);

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
	Pending,
	Final(u64),
	Partial(u64),
	Fallback(u64, String),
	Error(String),
}

impl From<Poll<Any>> for Outcome {
	fn from(poll: Poll<Any>) -> Self {
		match poll {
			Poll::Pending => Self::Pending,
			Poll::Final(value) => Self::Final(output_hash(value)),
			Poll::Partial(value) => Self::Partial(output_hash(value)),
			Poll::Fallback(fallback) => {
				let (value, error) = *fallback;
				Self::Fallback(output_hash(value), error.error().to_string())
			}
			Poll::Error(error) => Self::Error(error.error().to_string()),
		}
	}
}

fn output_hash(output: Any) -> u64 {
	let mut hasher = FxHasher::default();
	if let Some(artboards) = output.downcast_ref::<List<Artboard>>() {
		artboards.cache_hash(&mut hasher);
	} else if let Some(graphics) = output.downcast_ref::<List<Graphic>>() {
		graphics.cache_hash(&mut hasher);
	} else {
		let tagged = TaggedValue::try_from_any(output).expect("the output is graphic data or a tagged value");
		tagged.cache_hash(&mut hasher);
	}
	hasher.finish()
}

struct NoSpawner;

impl Spawn for NoSpawner {
	fn spawn(&self, _task: Task) {}
}

struct Host {
	editor_api: Arc<PlatformEditorApi>,
	runtime: RuntimeHandle,
}

impl Host {
	fn new() -> Self {
		Self {
			editor_api: Arc::default(),
			runtime: AsyncRuntime::new(Arc::new(NoSpawner)).handle(),
		}
	}

	fn values(&self) -> [(&'static str, TaggedValue); 3] {
		[
			("editor-api", TaggedValue::EditorApi(Arc::clone(&self.editor_api))),
			("runtime", TaggedValue::Runtime(self.runtime.clone())),
			("resources", TaggedValue::ResourceTable(ResourceTable::default())),
		]
	}
}

fn open_demo(name: &str) -> NodeNetwork {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demo-artwork").join(format!("{name}.graphite"));
	futures::executor::block_on(document_loader::open_document(&path))
		.unwrap_or_else(|error| panic!("{name}: {error}"))
		.network
}

fn context() -> Context<'static> {
	OwnedContextImpl::default()
		.with_footprint(Footprint::default())
		.with_real_time(0.)
		.with_animation_time(0.)
		.into_context()
}

fn old_outcome(document: NodeNetwork, host: &Host, preprocessor: &Preprocessor) -> Result<Outcome, String> {
	let mut network = wrap_network_in_scope(document, Arc::clone(&host.editor_api), host.runtime.clone());
	preprocessor.preprocess(&mut network, &|_| None).map_err(|error| error.to_string())?;
	let proto_network = Compiler {}.compile_single(network).map_err(|error| error.to_string())?.network;

	let mut executor = DynamicExecutor::default();
	let output = executor.insert(proto_network).map_err(|errors| format!("{errors:?}"))?;
	let instance = executor.tree().get(output.node()).ok_or("the output is not built")?;
	Ok(instance.eval(&context()).into())
}

fn new_outcome(document: &NodeNetwork, host: &Host, registry: &RuntimeRegistry, rules: &(RegistryExpansion, RegistryAnnotation)) -> Result<Outcome, String> {
	let mut store = Store::default();
	import_document(&mut store, &rules.0, &rules.1, document).map_err(|error| error.to_string())?;
	for (key, value) in host.values() {
		store
			.set_scope_injection(NetworkLocation::Root, key.to_string(), Some(value_injection(value)))
			.map_err(|error| error.to_string())?;
	}

	let snapshot = SingleDocument {
		id: DOCUMENT,
		snapshot: store.snapshot(&NoLinks),
	};
	let mut cache = CompileCache::new(&registry.description);
	let compiled = compile(DOCUMENT, &snapshot, &mut cache);
	if !compiled.errors.is_empty() {
		return Err(format!("{:?}", compiled.errors));
	}

	let mut executor = Executor::new(registry);
	executor.rebuild(&compiled, &snapshot).map_err(|error| format!("{error:?}"))?;
	let output = compiled.exports.first().copied().flatten().ok_or("the root export does not lower")?;
	executor.evaluate(output, &context()).map(Outcome::from).map_err(|error| format!("{error:?}"))
}

fn import_rules() -> (RegistryExpansion, RegistryAnnotation) {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	(RegistryExpansion::new(signatures, node_metadata.iter()), RegistryAnnotation::new(node_metadata.iter()))
}

#[test]
fn every_demo_evaluates_to_the_same_output_in_both_pipelines() {
	let registry = RuntimeRegistry::new();
	let rules = import_rules();
	let preprocessor = Preprocessor::new();
	let host = Host::new();

	let mut mismatches = Vec::new();
	for name in DEMO_ART {
		let document = open_demo(name);
		let old = old_outcome(document.clone(), &host, &preprocessor);
		let new = new_outcome(&document, &host, &registry, &rules);

		println!("{name}: old {old:?}, new {new:?}");
		if old != new {
			mismatches.push(name);
		}
	}

	assert_eq!(mismatches, Vec::<&str>::new());
}
