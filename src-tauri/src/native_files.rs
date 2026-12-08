use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

pub type NativeResult<T> = Result<T, String>;

pub fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .expect("UTC timestamps fit RFC3339")
}

pub const SMALL_RECORD_BYTES: u64 = 1024 * 1024;

pub trait LockExt<T> {
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T> LockExt<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub fn private_directory(path: &Path, noun: &str) -> NativeResult<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            return if metadata.is_dir() && !metadata.file_type().is_symlink() {
                Ok(())
            } else {
                Err(format!(
                    "The {noun} folder is not a regular directory. The original data was preserved."
                ))
            };
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(message(error)),
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(message)
}

pub fn regular_directory(path: &Path, noun: &str) -> NativeResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(message)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(format!("The {noun} folder is not a regular directory."));
    }
    Ok(())
}

pub fn regular_file(path: &Path, noun: &str) -> NativeResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(message)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(format!(
            "A {noun} is not a regular file. The original was preserved."
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() > 1 {
            return Err(format!(
                "A {noun} has unexpected filesystem aliases. The original was preserved."
            ));
        }
    }
    Ok(())
}

pub fn read_bytes(path: &Path, limit: u64, noun: &str) -> NativeResult<Vec<u8>> {
    regular_file(path, noun)?;
    let file = File::open(path).map_err(message)?;
    let too_large = || format!("A {noun} exceeds its size limit. The original was preserved.");
    if file.metadata().map_err(message)?.len() > limit {
        return Err(too_large());
    }
    let mut bytes = vec![];
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(message)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(bytes)
}

pub fn read_json<T: for<'de> Deserialize<'de>>(
    path: &Path,
    limit: u64,
    noun: &str,
) -> NativeResult<T> {
    let bytes = read_bytes(path, limit, noun)?;
    serde_json::from_slice(&bytes).map_err(|_| {
        format!("A {noun} is damaged or uses an unsupported format. The original was preserved.")
    })
}

pub fn write_json(path: &Path, value: &impl Serialize, limit: u64, noun: &str) -> NativeResult<()> {
    if path.exists() {
        regular_file(path, noun)?;
    }
    let bytes = serde_json::to_string(value).map_err(message)?;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "The complete {noun} exceeds its local storage limit."
        ));
    }
    desegnos_storage::write_text(path, &bytes).map_err(message)
}

pub fn open_lock_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

pub fn lock_for_update(path: &Path, noun: &str) -> NativeResult<File> {
    let lock = open_lock_file(path).map_err(message)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(100);
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(error) => {
                return Err(format!(
                    "Another window is updating {noun}. Try again to update. {error}"
                ));
            }
        }
    }
}
