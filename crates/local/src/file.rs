//! Files that only the person may read.
use adam_tui_core::Fault;
use std::io::Write as _;
use std::path::Path;

fn open(path: &Path) -> std::io::Result<std::fs::File> {
    let mut how = std::fs::OpenOptions::new();
    how.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
    how.open(path)
}

/// Writes the whole file or nothing: a program that is killed leaves the old one.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<(), Fault> {
    let wrong = |e: std::io::Error| Fault::Failed(format!("{} could not be written: {e}", path.display()));
    let part = path.with_extension(format!("part-{}", std::process::id()));
    let mut file = open(&part).map_err(wrong)?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(wrong)?;
    std::fs::rename(&part, path).map_err(wrong)
}

/// Makes a folder that only the person may open.
pub fn private_dir(path: &Path) -> Result<(), Fault> {
    let mut how = std::fs::DirBuilder::new();
    how.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut how, 0o700);
    how.create(path).map_err(|e| Fault::Failed(format!("{} could not be made: {e}", path.display())))
}
