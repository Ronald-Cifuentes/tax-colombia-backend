use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location(PathBuf);

impl Location {
    #[must_use]
    pub fn public(identification: &str, file: &str) -> Option<Self> {
        Self::within(&["public", identification, file])
    }

    #[must_use]
    pub fn received(identification: &str, file: &str) -> Option<Self> {
        Self::within(&["received", identification, file])
    }

    #[must_use]
    pub fn certificate(file: &str) -> Option<Self> {
        Self::within(&["certificates", file])
    }

    #[must_use]
    pub fn signed(company_id: u64, file: &str) -> Option<Self> {
        Self::within(&["xml", &company_id.to_string(), file])
    }

    #[must_use]
    pub fn packaged(company_id: u64, file: &str) -> Option<Self> {
        Self::within(&["zip", &company_id.to_string(), file])
    }

    #[must_use]
    pub fn root_file(file: &str) -> Option<Self> {
        Self::within(&[file])
    }

    #[must_use]
    pub fn public_folder(identification: &str) -> Option<Self> {
        Self::within(&["public", identification])
    }

    #[must_use]
    pub fn logs() -> Self {
        Self(PathBuf::from("logs"))
    }

    #[must_use]
    pub fn log(file: &str) -> Option<Self> {
        Self::within(&["logs", file])
    }

    fn within(segments: &[&str]) -> Option<Self> {
        segments
            .iter()
            .all(|segment| safe(segment))
            .then(|| Self(segments.iter().collect()))
    }

    #[must_use]
    pub fn file_name(&self) -> &str {
        self.0
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
    }
}

fn safe(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 255
        && !segment.starts_with('.')
        && !segment.contains(['/', '\\', '\0'])
}

#[derive(Debug, Clone)]
pub struct Storage {
    root: Arc<PathBuf>,
}

impl Storage {
    pub async fn open(root: &Path) -> io::Result<Self> {
        for area in ["public", "certificates", "xml", "zip"] {
            tokio::fs::create_dir_all(root.join(area)).await?;
        }
        Ok(Self {
            root: Arc::new(root.to_path_buf()),
        })
    }

    fn path(&self, location: &Location) -> PathBuf {
        self.root.join(&location.0)
    }

    pub async fn write(&self, location: &Location, bytes: &[u8]) -> io::Result<()> {
        let path = self.path(location);
        tokio::fs::create_dir_all(path.parent().unwrap_or(self.root.as_path())).await?;
        tokio::fs::write(path, bytes).await
    }

    pub async fn files(&self, folder: &Location, limit: usize) -> io::Result<Vec<String>> {
        let mut entries = match tokio::fs::read_dir(self.path(folder)).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut names = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            if names.len() == limit {
                break;
            }
            if entry.file_type().await?.is_file() {
                names.extend(entry.file_name().to_str().map(str::to_owned));
            }
        }
        names.sort();
        Ok(names)
    }

    pub async fn size(&self, location: &Location) -> io::Result<u64> {
        Ok(tokio::fs::metadata(self.path(location)).await?.len())
    }

    pub async fn remove(&self, location: &Location) -> io::Result<()> {
        tokio::fs::remove_file(self.path(location)).await
    }

    pub async fn read_optional(&self, location: Option<Location>) -> io::Result<Option<Vec<u8>>> {
        match location {
            Some(location) => self.read(&location).await,
            None => Ok(None),
        }
    }

    pub async fn read(&self, location: &Location) -> io::Result<Option<Vec<u8>>> {
        match tokio::fs::read(self.path(location)).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::IsADirectory
                        | io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}
