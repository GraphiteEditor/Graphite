use flate2::read::ZlibDecoder;
use std::io::Read;

struct Table {
	tag: [u8; 4],
	checksum: u32,
	woff_offset: usize,
	data: Vec<u8>,
}

pub(crate) fn decode(woff: &[u8]) -> Option<Vec<u8>> {
	let u16_at = |offset: usize| woff.get(offset..offset + 2).map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]));
	let u32_at = |offset: usize| woff.get(offset..offset + 4).map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));

	if woff.get(..4)? != b"wOFF" {
		return None;
	}
	let flavor = u32_at(4)?;
	let count = usize::from(u16_at(12)?);
	if count == 0 {
		return None;
	}

	let mut tables = Vec::with_capacity(count);
	for index in 0..count {
		let entry = 44 + index * 20;
		let woff_offset = u32_at(entry + 4)? as usize;
		let stored = woff.get(woff_offset..woff_offset + u32_at(entry + 8)? as usize)?;
		let length = u32_at(entry + 12)? as usize;
		let data = if stored.len() < length {
			let mut data = Vec::with_capacity(length);
			ZlibDecoder::new(stored).read_to_end(&mut data).ok()?;
			data
		} else {
			stored.to_vec()
		};
		if data.len() != length {
			return None;
		}
		tables.push(Table {
			tag: woff.get(entry..entry + 4)?.try_into().ok()?,
			checksum: u32_at(entry + 16)?,
			woff_offset,
			data,
		});
	}

	let search_range = 1 << count.ilog2();
	let mut sfnt = Vec::new();
	sfnt.extend(flavor.to_be_bytes());
	for field in [count, search_range * 16, search_range.ilog2() as usize, (count - search_range) * 16] {
		sfnt.extend((field as u16).to_be_bytes());
	}

	let mut placed: Vec<usize> = (0..count).collect();
	placed.sort_by_key(|&index| tables[index].woff_offset);
	let mut offsets = vec![0; count];
	let mut end = 12 + count * 16;
	for &index in &placed {
		offsets[index] = end;
		end += tables[index].data.len().next_multiple_of(4);
	}

	for (table, &offset) in tables.iter().zip(&offsets) {
		sfnt.extend(table.tag);
		sfnt.extend(table.checksum.to_be_bytes());
		sfnt.extend((offset as u32).to_be_bytes());
		sfnt.extend((table.data.len() as u32).to_be_bytes());
	}
	sfnt.resize(end, 0);
	for (table, &offset) in tables.iter().zip(&offsets) {
		sfnt[offset..offset + table.data.len()].copy_from_slice(&table.data);
	}
	Some(sfnt)
}

#[cfg(test)]
mod tests {
	use super::decode;
	use flate2::Compression;
	use flate2::write::ZlibEncoder;
	use std::io::Write;

	fn woff(flavor: u32, tables: &[(&[u8; 4], &[u8], bool)]) -> Vec<u8> {
		let mut directory = Vec::new();
		let mut data = Vec::new();
		let start = 44 + tables.len() * 20;
		for &(tag, table, compress) in tables {
			let stored = if compress {
				let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
				encoder.write_all(table).unwrap();
				encoder.finish().unwrap()
			} else {
				table.to_vec()
			};
			directory.extend(tag);
			directory.extend(((start + data.len()) as u32).to_be_bytes());
			directory.extend((stored.len() as u32).to_be_bytes());
			directory.extend((table.len() as u32).to_be_bytes());
			directory.extend(7_u32.to_be_bytes());
			data.extend(&stored);
			data.resize(data.len().next_multiple_of(4), 0);
		}
		let mut woff = b"wOFF".to_vec();
		woff.extend(flavor.to_be_bytes());
		woff.extend(((start + data.len()) as u32).to_be_bytes());
		woff.extend((tables.len() as u16).to_be_bytes());
		woff.resize(44, 0);
		woff.extend(directory);
		woff.extend(data);
		woff
	}

	#[test]
	fn a_woff_font_decodes_into_the_font_it_wraps() {
		let glyphs = [0_u8; 400];
		let font = decode(&woff(0x0001_0000, &[(b"glyf", &glyphs, true), (b"head", b"abcde", false)])).unwrap();

		let mut expected = vec![0, 1, 0, 0, 0, 2, 0, 32, 0, 1, 0, 0];
		expected.extend(b"glyf\0\0\0\x07\0\0\0\x2c\0\0\x01\x90");
		expected.extend(b"head\0\0\0\x07\0\0\x01\xbc\0\0\0\x05");
		expected.extend(glyphs);
		expected.extend(b"abcde\0\0\0");
		assert_eq!(font, expected);
	}

	#[test]
	fn only_a_woff_font_decodes() {
		assert_eq!(decode(b"OTTO\0\0\0\0\0\0\0\0"), None);
		assert_eq!(decode(&woff(0x0001_0000, &[])), None);
	}
}
