use farai_file_system::CopyOptions;
use farai_file_system::CreateDirectoryOptions;
use farai_file_system::ExecutorFileSystem;
use farai_file_system::ExecutorFileSystemFuture;
use farai_file_system::FileMetadata;
use farai_file_system::FileSystemReadStream;
use farai_file_system::FileSystemSandboxContext;
use farai_file_system::GetMetadataOptions;
use farai_file_system::ReadDirectoryEntry;
use farai_file_system::ReadFileOptions;
use farai_file_system::RemoveOptions;
use farai_file_system::WalkOptions;
use farai_file_system::WalkOutcome;
use farai_file_system::WriteFileOptions;
use farai_utils_path_uri::PathUri;
use std::io;
use std::sync::Arc;
use std::sync::LazyLock;

pub(crate) static LOCAL_FS: LazyLock<Arc<dyn ExecutorFileSystem>> =
    LazyLock::new(|| -> Arc<dyn ExecutorFileSystem> { Arc::new(ConfigLocalFileSystem) });

struct ConfigLocalFileSystem;

fn unsupported<T>(operation: &str) -> io::Result<T> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!("config local filesystem does not support {operation}"),
    ))
}

fn reject_sandbox(sandbox: Option<&FileSystemSandboxContext>) -> io::Result<()> {
    if sandbox.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "config local filesystem does not support sandboxed operations",
        ));
    }
    Ok(())
}

impl ExecutorFileSystem for ConfigLocalFileSystem {
    fn canonicalize<'a>(
        &'a self,
        path: &'a PathUri,
        sandbox: Option<&'a FileSystemSandboxContext>,
    ) -> ExecutorFileSystemFuture<'a, PathUri> {
        Box::pin(async move {
            reject_sandbox(sandbox)?;
            let canonical = tokio::fs::canonicalize(path.to_abs_path()?).await?;
            PathUri::from_host_native_path(canonical)
        })
    }

    fn read_file<'a>(
        &'a self,
        path: &'a PathUri,
        options: ReadFileOptions,
        sandbox: Option<&'a FileSystemSandboxContext>,
    ) -> ExecutorFileSystemFuture<'a, Vec<u8>> {
        Box::pin(async move {
            reject_sandbox(sandbox)?;
            if !options.follow_symlinks {
                return unsupported("reads without following symlinks");
            }
            tokio::fs::read(path.to_abs_path()?).await
        })
    }

    fn read_file_stream<'a>(
        &'a self,
        path: &'a PathUri,
        sandbox: Option<&'a FileSystemSandboxContext>,
    ) -> ExecutorFileSystemFuture<'a, FileSystemReadStream> {
        Box::pin(async move {
            let _ = (path, sandbox);
            unsupported("streaming reads")
        })
    }

    fn write_file<'a>(
        &'a self,
        path: &'a PathUri,
        contents: Vec<u8>,
        options: WriteFileOptions,
        sandbox: Option<&'a FileSystemSandboxContext>,
    ) -> ExecutorFileSystemFuture<'a, ()> {
        Box::pin(async move {
            reject_sandbox(sandbox)?;
            if !options.follow_symlinks {
                return unsupported("writes without following symlinks");
            }
            tokio::fs::write(path.to_abs_path()?, contents).await
        })
    }

    fn create_directory<'a>(
        &'a self,
        path: &'a PathUri,
        create_directory_options: CreateDirectoryOptions,
        sandbox: Option<&'a FileSystemSandboxContext>,
    ) -> ExecutorFileSystemFuture<'a, ()> {
        Box::pin(async move {
            reject_sandbox(sandbox)?;
            if create_directory_options.recursive {
                tokio::fs::create_dir_all(path.to_abs_path()?).await
            } else {
                tokio::fs::create_dir(path.to_abs_path()?).await
            }
        })
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a PathUri,
        options: GetMetadataOptions,
        sandbox: Option<&'a FileSystemSandboxContext>,
    ) -> ExecutorFileSystemFuture<'a, FileMetadata> {
        Box::pin(async move {
            reject_sandbox(sandbox)?;
            let metadata = if options.follow_symlinks {
                tokio::fs::metadata(path.to_abs_path()?).await?
            } else {
                tokio::fs::symlink_metadata(path.to_abs_path()?).await?
            };
            Ok(FileMetadata {
                is_directory: metadata.is_dir(),
                is_file: metadata.is_file(),
                is_symlink: metadata.file_type().is_symlink(),
                size: metadata.len(),
                created_at_ms: metadata
                    .created()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|duration| duration.as_millis() as i64)
                    .unwrap_or_default(),
                modified_at_ms: metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|duration| duration.as_millis() as i64)
                    .unwrap_or_default(),
            })
        })
    }

    fn read_directory<'a>(
        &'a self,
        path: &'a PathUri,
        sandbox: Option<&'a FileSystemSandboxContext>,
    ) -> ExecutorFileSystemFuture<'a, Vec<ReadDirectoryEntry>> {
        Box::pin(async move {
            reject_sandbox(sandbox)?;
            let mut entries = Vec::new();
            let mut read_dir = tokio::fs::read_dir(path.to_abs_path()?).await?;
            while let Some(entry) = read_dir.next_entry().await? {
                let Ok(mut file_type) = entry.file_type().await else {
                    continue;
                };
                if file_type.is_symlink() {
                    let Ok(metadata) = tokio::fs::metadata(entry.path()).await else {
                        continue;
                    };
                    file_type = metadata.file_type();
                }
                entries.push(ReadDirectoryEntry {
                    file_name: entry.file_name().to_string_lossy().into_owned(),
                    is_directory: file_type.is_dir(),
                    is_file: file_type.is_file(),
                });
            }
            Ok(entries)
        })
    }

    fn walk<'a>(
        &'a self,
        path: &'a PathUri,
        options: WalkOptions,
        sandbox: Option<&'a FileSystemSandboxContext>,
    ) -> ExecutorFileSystemFuture<'a, WalkOutcome> {
        Box::pin(async move {
            let _ = (path, options, sandbox);
            unsupported("filesystem walks")
        })
    }

    fn remove<'a>(
        &'a self,
        path: &'a PathUri,
        remove_options: RemoveOptions,
        sandbox: Option<&'a FileSystemSandboxContext>,
    ) -> ExecutorFileSystemFuture<'a, ()> {
        Box::pin(async move {
            let _ = (path, remove_options, sandbox);
            unsupported("removes")
        })
    }

    fn copy<'a>(
        &'a self,
        source_path: &'a PathUri,
        destination_path: &'a PathUri,
        copy_options: CopyOptions,
        sandbox: Option<&'a FileSystemSandboxContext>,
    ) -> ExecutorFileSystemFuture<'a, ()> {
        Box::pin(async move {
            let _ = (source_path, destination_path, copy_options, sandbox);
            unsupported("copies")
        })
    }
}
