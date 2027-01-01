use crate::cmd::prelude::*;
use crate::{Error, workspace_dir};

pub fn setup(info_file: &str, dir: &str) -> Result<(), Error> {
	let workspace = workspace_dir();
	let info_path = workspace.join(info_file);
	let dir_path = workspace.join(dir);
	let marker_path = dir_path.join(info_path.file_name().unwrap_or_default());

	let info = std::fs::read_to_string(&info_path).map_err(|e| Error::Io(e, format!("reading '{}'", info_path.display())))?;

	if let Ok(marker) = std::fs::read_to_string(&marker_path)
		&& marker == info
	{
		return Ok(());
	}

	let archives = archives(&info).map_err(|e| Error::Io(e, format!("parsing '{}'", info_path.display())))?;

	if dir_path.exists() {
		std::fs::remove_dir_all(&dir_path).map_err(|e| Error::Io(e, format!("removing '{}'", dir_path.display())))?;
	}

	for (url, sha256) in archives {
		eprintln!("Downloading {dir} from <{url}>...");
		utils::internal("download").args([url, sha256, dir, "--extract", "--strip", "1"]).dir(&workspace).run()?;
	}

	std::fs::copy(&info_path, &marker_path).map_err(|e| Error::Io(e, format!("writing '{}'", marker_path.display())))?;

	Ok(())
}

fn archives(info: &str) -> Result<Vec<(&str, &str)>, std::io::Error> {
	let lines: Vec<&str> = info.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
	if lines.is_empty() {
		return Err(std::io::Error::other("missing URL"));
	}
	lines
		.chunks(2)
		.map(|pair| match pair {
			[url, sha256] => Ok((*url, *sha256)),
			_ => Err(std::io::Error::other("missing SHA-256")),
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::archives;

	#[test]
	fn each_url_is_followed_by_its_sha256() {
		assert_eq!(archives("a\n1\n\nb\n2\n").unwrap(), [("a", "1"), ("b", "2")]);
	}

	#[test]
	fn a_url_without_its_sha256_is_an_error() {
		assert!(archives("a\n1\nb\n").is_err());
		assert!(archives("\n").is_err());
	}
}
