use core_types::graph;

graph! {
	#![syntax(1)]
	use graphic_nodes::graphic::{as_graphic@1, extend@1, into_group@1};

	/// Merges the provided content as a new item in the layer's compositing stack.
	#[category("Graphic"), icon("NodeMerge"), layer]
	fn merge@1(
		/// The stack of layers below this one, which the content is placed above.
		base,
		/// The artwork this layer adds to the stack as a single item.
		#[expose]
		content,
	) -> (
		/// The stack of layers with this layer's content placed on top.
		out,
	) {
		base >> as_graphic() >> extend(new = content >> into_group())
	}
}

graph! {
	#![syntax(1)]
	use graphic_nodes::artboard::create_artboard@1;
	use graphic_nodes::graphic::extend@1;

	/// Creates a new Artboard which can be used as a working surface.
	#[category("Graphic"), icon("NodeArtboard"), layer]
	fn artboard@1(
		/// The stack of artboards below this one, which this artboard is placed above.
		base,
		#[expose]
		content,
		#[labels("X", "Y")]
		#[integer]
		location,
		#[labels("W", "H")]
		#[integer]
		#[default(1920., 1080.)]
		dimensions,
		#[widget(Custom = "artboard_background")]
		#[default(Color::WHITE)]
		background,
		clip,
	) -> (
		/// The stack of artboards with this artboard placed on top.
		out,
	) {
		base >> extend(new = create_artboard(content, location, dimensions, background, clip))
	}
}

graph! {
	#![syntax(1)]
	use core_types::vector::{morph@1, path_is_closed@1, separate_paths@1, read_index@1};
	use graphene_core::vector::count@1;
	use math_nodes::{add@1, as_number@1, divide@1, floor@1, max@1, modulo@1, multiply@1, subtract@1, switch@1};
	use repeat_nodes::repeat_nodes::repeat@1;

	/// Creates a series of intermediate shapes that gradually transition between vector objects, optionally along a control path.
	#[category("Vector: Deform"), icon("NodeBlend")]
	fn blend@1(
		/// The vector objects to create intermediate shapes between.
		content,
		/// The number of shapes spanning from the first object to the last, repeated for each subpath of the control path.
		#[default(10)]
		count,
		/// Flip the stacking order of the shapes, so the ones nearest the first object are on top.
		reverse,
		/// What changes evenly from one shape to the next, which sets how the intermediate shapes are spaced.
		distribution,
		/// An optional control path with one anchor point per object. Curved segments shape the trajectory of the blend instead of traveling straight.
		path,
	) -> (
		/// The blended shapes, from the first object to the last.
		out,
	) {
		let shapes_per_path = count >> as_number() >> max(other_value = 1.);
		let path_count = path >> separate_paths() >> count() >> max(other_value = 1.);

		let index = read_index();
		let path_index = index >> divide(denominator = shapes_per_path) >> floor();
		let local_index = index >> modulo(modulus = shapes_per_path);

		let open_spacing = shapes_per_path >> subtract(subtrahend = 1.) >> max(other_value = 1.);
		let spacing = path >> path_is_closed(index = path_index) >> switch(if_true = shapes_per_path, if_false = open_spacing);

		let fraction = local_index >> divide(denominator = spacing) >> multiply(multiplicand = 0.9999999999);
		let progression = path_index >> add(addend = fraction);

		let total = shapes_per_path >> multiply(multiplicand = path_count);
		content >> morph(progression, distribution, path) >> repeat(count = total, reverse)
	}
}

graph! {
	#![syntax(1)]
	use core_types::vector::{as_vector@1, extract_transform@1, points_to_polyline@1};
	use graphene_core::vector::{combine_paths@1, read_vector@1};
	use graphic_nodes::graphic::{flatten_vector@1, map@1};
	use transform_nodes::transform_nodes::decompose_translation@1;

	/// Connects the origins of vector objects in order with an open polyline, such as to make a control path for the **Blend** and **Morph** nodes.
	#[category("Vector: Path"), icon("NodeOriginsToPolyline"), name("Origins to Polyline")]
	fn origins_to_polyline@1(
		/// The vector objects to connect in order by their origins.
		vector,
	) -> (
		/// An open polyline with an anchor point at the origin of each object.
		vector,
	) {
		let origin = read_vector() >> extract_transform() >> decompose_translation() >> as_vector();
		vector >> flatten_vector() >> map(mapped = origin) >> combine_paths() >> points_to_polyline(closed = false)
	}
}

graph! {
	#![syntax(1)]
	use graphene_std::platform_application_io::{bytes_to_image@1, load_resource@1};

	/// Loads an image from a given URL.
	#[category("Data: I/O"), icon("NodeLoadImage")]
	fn load_image@1(
		_,
		/// The web address or local asset path of the image to load.
		#[name("URL")]
		url,
	) -> (
		/// The loaded image.
		image,
	) {
		load_resource(url) >> bytes_to_image()
	}
}

graph! {
	#![syntax(1)]
	use graphic_nodes::graphic::{item_at_index@1, remove_at_index@1};
	use text_nodes::regex::regex_find@1 as find;

	/// Finds a portion of the string matching a regular expression pattern. With "Match Index" at its default 0, it selects the first non-overlapping occurrence, but others may be selected. Capture groups, if any, are produced as a list in the "Captures" output.
	#[category("String: Regex"), icon("NodeRegexFind")]
	fn regex_find@1(string, pattern, match_index, case_insensitive, multiline) -> (
		/// The whole portion of the string matching the pattern, or empty if there is no match.
		match,
		/// The text matched by each capture group in the pattern, in order.
		captures,
	) {
		let found = string >> find(pattern, match_index, case_insensitive, multiline);
		(found >> item_at_index(index = 0), found >> remove_at_index(index = 0))
	}
}

#[cfg(test)]
mod tests {
	use core_types::registry::{GRAPH_SOURCES, NODE_METADATA};

	#[test]
	fn every_graph_resolves() {
		let sources = GRAPH_SOURCES.lock().unwrap().clone();
		let (graphs, errors) = graph_text::resolve_sources(&sources, &NODE_METADATA.lock().unwrap());

		let messages: Vec<String> = errors.iter().map(ToString::to_string).collect();
		assert!(messages.is_empty(), "every graph should resolve:\n{}", messages.join("\n"));
		assert_eq!(graphs.len(), sources.len());
		assert!(graphs.iter().any(|graph| graph.identifier == "Merge"), "the graphs should be registered at startup");
	}
}
