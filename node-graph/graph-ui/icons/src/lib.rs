// TODO(Timon): Replace with generalized icon crate

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

pub fn svg(name: &str) -> Option<&'static str> {
	let index = SOURCES.binary_search_by_key(&name, |&(name, _)| name).ok()?;
	Some(SOURCES[index].1)
}
