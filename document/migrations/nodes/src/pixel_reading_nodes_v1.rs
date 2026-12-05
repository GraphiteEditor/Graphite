//! The pixel-reading nodes stored at version 1 open as version 2 with their inputs and wires as they were, since the compiler appends the inputs version 2 gained.

use document_graph_storage::NodeInput;
use migration_core::{Declaration, decl, literal};
use migration_runner::testing::{Fixture, registered};

/// Opens a version 1 node of `declaration`, wired from another node, with `parameters` after the wire, asserting it becomes version 2 with the same inputs.
fn opens_unchanged(declaration: Declaration, parameters: Vec<NodeInput>) {
	let migration = registered(declaration);
	let mut fixture = Fixture::new(migration);
	let source = fixture.add(decl!("raster_nodes::std_nodes::ImageNode"@1), vec![literal(())]);

	let mut inputs = vec![NodeInput::Node { id: source, index: 0 }];
	inputs.extend(parameters);
	let node = fixture.add(declaration, inputs.clone());
	let migrated = fixture.migrate(migration).unwrap();

	assert_eq!(fixture.declaration_of(&migrated, node).map(|declaration| declaration.version), Some(2));
	assert_eq!(fixture.inputs(&migrated, node), inputs, "{declaration} keeps its wire and inputs");
}

#[test]
fn version_1_pixel_reading_nodes_open_with_their_inputs() {
	opens_unchanged(decl!("raster_nodes::adjustments::ImageToChannelsNode"@1), vec![]);
	opens_unchanged(decl!("raster_nodes::dehaze::DehazeNode"@1), vec![literal(50.)]);
	opens_unchanged(decl!("raster_nodes::filter::MedianFilterNode"@1), vec![literal(2.)]);
	opens_unchanged(decl!("raster_nodes::image_color_palette::ImageColorPaletteNode"@1), vec![literal(4_i64)]);
	opens_unchanged(decl!("raster_nodes::std_nodes::ExtendImageToBoundsNode"@1), vec![literal(())]);
	opens_unchanged(decl!("graphene_std::platform_application_io::ImageToBytesNode"@1), vec![]);
}

#[test]
fn version_1_channels_to_image_opens_with_its_channels_wired() {
	let declaration = decl!("raster_nodes::std_nodes::ChannelsToImageNode"@1);
	let migration = registered(declaration);
	let mut fixture = Fixture::new(migration);
	let source = fixture.add(decl!("raster_nodes::std_nodes::ImageNode"@1), vec![literal(())]);

	let channel = NodeInput::Node { id: source, index: 0 };
	let inputs = vec![literal(()), channel.clone(), channel.clone(), channel.clone(), channel];
	let node = fixture.add(declaration, inputs.clone());
	let migrated = fixture.migrate(migration).unwrap();

	assert_eq!(fixture.inputs(&migrated, node), inputs);
}

/// Vectorize at version 1 stored its runtime and source ID inputs after its parameters, which keep their places.
#[test]
fn version_1_vectorize_keeps_its_runtime_and_source_inputs_in_place() {
	let parameters = vec![
		literal(1.),
		literal(1.),
		literal(false),
		literal(false),
		literal(true),
		literal(false),
		literal(true),
		literal(false),
		literal(1000.),
		literal(false),
		NodeInput::Scope("runtime".into()),
		NodeInput::Reflection,
	];
	opens_unchanged(decl!("vectorize_nodes::VectorizeNode"@1), parameters);
}
