use crate::errors::{CopyError, Result};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::fs::File;
use std::io::Read;
use std::path::Path;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum HashAlgorithm {
    Blake3,
    XxHash3,
    Crc32,
    Md5,
    Sha256,
}

fn hash_file_internal(file: &File, algorithm: HashAlgorithm) -> Result<String> {
    let mut file_ref = file;
    let mut buffer = vec![0u8; 1024 * 1024];
    match algorithm {
        HashAlgorithm::Blake3 => {
            let mut hasher = blake3::Hasher::new();
            loop {
                let bytes_read = file_ref
                    .read(&mut buffer)
                    .map_err(|e| CopyError::IoWithPath {
                        path: "stream".to_string(),
                        source: e,
                    })?;
                if bytes_read == 0 {
                    break;
                }
                hasher.update_rayon(&buffer[..bytes_read]);
            }
            Ok(hasher.finalize().to_hex().to_string())
        }
        HashAlgorithm::XxHash3 => {
            let mut hasher = xxhash_rust::xxh3::Xxh3::new();
            loop {
                let bytes_read = file_ref
                    .read(&mut buffer)
                    .map_err(|e| CopyError::IoWithPath {
                        path: "stream".to_string(),
                        source: e,
                    })?;
                if bytes_read == 0 {
                    break;
                }
                hasher.update(&buffer[..bytes_read]);
            }
            Ok(format!("{:016x}", hasher.digest()))
        }
        HashAlgorithm::Crc32 => {
            let mut hasher = crc32fast::Hasher::new();
            loop {
                let bytes_read = file_ref
                    .read(&mut buffer)
                    .map_err(|e| CopyError::IoWithPath {
                        path: "stream".to_string(),
                        source: e,
                    })?;
                if bytes_read == 0 {
                    break;
                }
                hasher.update(&buffer[..bytes_read]);
            }
            Ok(format!("{:08x}", hasher.finalize()))
        }
        HashAlgorithm::Md5 => {
            let mut hasher = md5::Context::new();
            loop {
                let bytes_read = file_ref
                    .read(&mut buffer)
                    .map_err(|e| CopyError::IoWithPath {
                        path: "stream".to_string(),
                        source: e,
                    })?;
                if bytes_read == 0 {
                    break;
                }
                hasher.consume(&buffer[..bytes_read]);
            }
            Ok(format!("{:x}", hasher.finalize()))
        }
        HashAlgorithm::Sha256 => {
            let mut hasher = sha2::Sha256::new();
            loop {
                let bytes_read = file_ref
                    .read(&mut buffer)
                    .map_err(|e| CopyError::IoWithPath {
                        path: "stream".to_string(),
                        source: e,
                    })?;
                if bytes_read == 0 {
                    break;
                }
                hasher.update(&buffer[..bytes_read]);
            }
            Ok(hasher
                .finalize()
                .iter()
                .map(|b| format!("{:02x}", b))
                .collect())
        }
    }
}

pub async fn hash_file_async(path: String, algorithm: HashAlgorithm) -> Result<String> {
    tokio::task::spawn_blocking(move || {
        let path_obj = Path::new(&path);
        let file = File::open(path_obj).map_err(|e| CopyError::IoWithPath {
            path: path.clone(),
            source: e,
        })?;
        hash_file_internal(&file, algorithm)
    })
    .await
    .map_err(CopyError::Join)?
}

pub fn hash_files_batch_parallel(items: Vec<(String, HashAlgorithm)>) -> Vec<Result<String>> {
    use rayon::prelude::*;
    items
        .into_par_iter()
        .map(|(path, algo)| {
            let path_obj = Path::new(&path);
            let file = File::open(path_obj).map_err(|e| CopyError::IoWithPath {
                path: path.clone(),
                source: e,
            })?;
            hash_file_internal(&file, algo)
        })
        .collect()
}
